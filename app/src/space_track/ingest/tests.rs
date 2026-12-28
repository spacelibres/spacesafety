use super::*;
use crate::space_track::tests::{export_fixture, server, tle};
use std::fs;

pub(super) fn database(split: bool) -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE objects(id TEXT PRIMARY KEY,operator_id TEXT,norad_id INTEGER);
    INSERT INTO objects VALUES('a','op',5),('b','op',9),('missing','op',90000),('none','op',NULL);
    CREATE TABLE trajectories(id TEXT PRIMARY KEY,object_id TEXT,operator_id TEXT,upload_type TEXT,state_source TEXT,file_format TEXT,start_at TEXT,end_at TEXT,point_count INTEGER,uploaded_at TEXT,created_at TEXT,seq INTEGER,has_covariance INTEGER);
    CREATE TABLE stream_seq(name TEXT PRIMARY KEY,value INTEGER);
    INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,seq) VALUES('user','a','op','candidate','tle',42)")?;
    if split {
        db.execute_batch("ATTACH DATABASE ':memory:' AS orbits")?
    }
    let schema = if split { "orbits" } else { "main" };
    db.execute_batch(&format!("CREATE TABLE {schema}.trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT NOT NULL)"))?;
    Ok(db)
}
fn count(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}
fn archive_file(root: &Path, name: &str) -> Result<std::path::PathBuf> {
    let dir = root.join(name).join("2026");
    fs::create_dir_all(&dir)?;
    Ok(dir.join(if name == "space-track-gp" {
        "gp.tle"
    } else {
        "omm.json"
    }))
}

#[test]
fn archive_check_apply_repeat_and_repair() -> Result<()> {
    let mut db = database(false)?;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let pair = tle(9);
    fs::write(
        archive_file(root, "space-track-gp")?,
        format!("{}{}{}", tle(5), tle(5), pair.split_once('\n').unwrap().1),
    )?;
    let path = archive_file(root, "spacebook-omm-json")?;
    let data = format!("[{}]", export_fixture(5));
    for input in [
        data.clone(),
        format!(r#"{{"data":{data}}}"#),
        format!(r#"{{"other":true,"value":{data}}}"#),
    ] {
        fs::write(&path, input)?;
        let r = execute(
            &mut db,
            &Options {
                check: true,
                limit: Some(1),
                online: false,
                snapshot: false,
                offline: false,
            },
            false,
            root,
            None,
        )?;
        assert_eq!(r["created"], 2);
        assert_eq!(count(&db, "SELECT count(*) FROM trajectories"), 1);
        assert_eq!(count(&db, "SELECT count(*) FROM stream_seq"), 0);
    }
    let run = |db: &mut Connection| execute(db, &Options::default(), false, root, None);
    let r = run(&mut db)?;
    assert_eq!(r["tle"], 2);
    assert_eq!(r["omm"], 1);
    assert_eq!(r["missing_tle"], 1);
    assert_eq!(count(&db, "SELECT count(*) FROM trajectory_files"), 3);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM trajectory_files WHERE file_text LIKE 'CCSDS_OMM_VERS%'"
        ),
        1
    );
    assert_eq!(
        count(&db, "SELECT seq FROM trajectories WHERE id='user'"),
        42
    );
    assert_eq!(run(&mut db)?["unchanged"], 3);
    assert_eq!(count(&db, "SELECT value FROM stream_seq"), 45);
    db.execute_batch("DELETE FROM trajectory_files WHERE trajectory_id IN(SELECT id FROM trajectories WHERE state_source='omm');UPDATE trajectories SET start_at='2030-01-01T00:00:00Z' WHERE object_id='b'")?;
    let r = run(&mut db)?;
    assert_eq!(r["updated"], 1);
    assert_eq!(r["older"], 1);
    assert_eq!(count(&db, "SELECT count(*) FROM trajectories"), 4);
    assert_eq!(count(&db, "SELECT count(*) FROM trajectory_files"), 3);
    Ok(())
}

#[test]
fn split_failure_and_malformed_input_leave_no_partial_rows() -> Result<()> {
    let mut db = database(true)?;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let path = archive_file(root, "space-track-gp")?;
    let run = |db: &mut Connection| execute(db, &Options::default(), true, root, None);
    for bad in [
        format!("{}1 truncated", tle(5)),
        tle(5).replace("TEST", "TRAJ_START"),
        tle(5).replace("58002", "58003"),
    ] {
        fs::write(&path, bad)?;
        assert!(run(&mut db).is_err());
    }
    fs::write(&path, format!("{}{}", tle(9), tle(5)))?;
    let omm = archive_file(root, "spacebook-omm-json")?;
    fs::write(
        &omm,
        format!(
            "[{}]",
            export_fixture(5).replace("TEST LAB", "CCSDS_OCM_VERS")
        ),
    )?;
    assert!(run(&mut db).is_err());
    fs::write(
        &omm,
        format!("[{}]", export_fixture(5).replace("34.2682", "36.2682")),
    )?;
    db.execute_batch("CREATE TRIGGER orbits.fail BEFORE INSERT ON trajectory_files WHEN NEW.file_text LIKE '0 TEST 9%' BEGIN SELECT RAISE(ABORT,'failure'); END;")?;
    assert!(run(&mut db).is_err());
    assert_eq!(count(&db, "SELECT count(*) FROM trajectories"), 1);
    assert_eq!(
        count(&db, "SELECT count(*) FROM orbits.trajectory_files"),
        0
    );
    assert_eq!(count(&db, "SELECT count(*) FROM stream_seq"), 0);
    db.execute_batch("DROP TRIGGER orbits.fail")?;
    let r = run(&mut db)?;
    assert_eq!(r["created"], 2);
    assert_eq!(r["omm"], 0);
    Ok(())
}

#[test]
fn one_online_refresh_then_local_snapshot() -> Result<()> {
    let mut db = database(false)?;
    let dir = tempfile::tempdir()?;
    let (mut session, t) = server(vec![
        (200, "{}"),
        (
            200,
            "gp/decay_date/null-val/epoch/%3Enow-10/format/json|8000",
        ),
    ]);
    session.client = crate::transport::Client::with_timeout(std::time::Duration::from_secs(60));
    let snapshot = Options {
        snapshot: true,
        ..Default::default()
    };
    assert!(execute(&mut db, &snapshot, false, dir.path(), None).is_err());
    let opts = Options::parse(&["--online".into()])?;
    let run = |db: &mut Connection| execute(db, &opts, false, dir.path(), Some(&session));
    let r = run(&mut db)?;
    t.join().unwrap();
    assert_eq!(r["tle"], 2);
    assert_eq!(r["omm"], 2);
    assert!(run(&mut db).is_err());
    let archive = archive_file(dir.path(), "space-track-gp")?;
    fs::write(&archive, "invalid")?;
    assert_eq!(
        execute(&mut db, &snapshot, false, dir.path(), None)?["source"],
        "snapshot"
    );
    fs::remove_file(archive)?;
    let r = execute(&mut db, &Options::default(), false, dir.path(), None)?;
    assert_eq!(r["source"], "snapshot");
    assert_eq!(r["unchanged"], 2);
    assert_eq!(count(&db, "SELECT count(*) FROM trajectory_files"), 4);
    fs::remove_dir_all(session.budget.dir)?;
    Ok(())
}
#[test]
fn invalid_flags() {
    for args in [
        ["--check", "--online"],
        ["--limit", "0"],
        ["--limit", "-1"],
        ["--online", "--online"],
    ] {
        assert!(Options::parse(&args.map(String::from)).is_err());
    }
}

#[test]
fn ambiguous_or_foreign_catalogues_fail_closed() -> Result<()> {
    let mut db = database(false)?;
    let dir = tempfile::tempdir()?;
    fs::write(archive_file(dir.path(), "space-track-gp")?, tle(5))?;
    let run = |db: &mut Connection| execute(db, &Options::default(), false, dir.path(), None);
    db.execute_batch("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,seq) VALUES('old','a','foreign','catalog','tle',43)")?;
    assert!(run(&mut db).is_err());
    db.execute_batch("UPDATE trajectories SET operator_id='op' WHERE id='old';INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,seq) VALUES('other','a','op','catalog','tle',44)")?;
    assert!(run(&mut db).is_err());
    assert_eq!(count(&db, "SELECT count(*) FROM trajectory_files"), 0);
    assert_eq!(count(&db, "SELECT count(*) FROM stream_seq"), 0);
    Ok(())
}
