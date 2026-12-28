use super::*;
use crate::feeds::{load, tests::fixture};

fn database() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("PRAGMA temp_store=MEMORY;
        CREATE TABLE objects(id TEXT PRIMARY KEY,operator_id TEXT,object_name TEXT,norad_id INTEGER,alive INTEGER,hard_body_radius REAL,maneuverability INTEGER,created_at TEXT);
        CREATE TABLE trajectories(id TEXT PRIMARY KEY,object_id TEXT,operator_id TEXT,upload_type TEXT,state_source TEXT,file_format TEXT,start_at TEXT,end_at TEXT,point_count INTEGER,uploaded_at TEXT,has_covariance INTEGER,companion_id TEXT,auto_relinquish_pc_threshold REAL,screened_status TEXT,screened_at TEXT);
        CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT);
        CREATE TABLE itc_origins(trajectory_id TEXT PRIMARY KEY,norad_id INTEGER);
        CREATE TABLE screening_jobs(trajectory_id TEXT,against_trajectory_id TEXT,status TEXT);
        CREATE TABLE events(object1_id TEXT,object2_id TEXT);
        CREATE TABLE cdms(object1_id TEXT,object2_id TEXT,trajectory1_id TEXT,trajectory2_id TEXT);
        CREATE TABLE catalog(object_id TEXT,state_source TEXT,trajectory_id TEXT,PRIMARY KEY(object_id,state_source));
        INSERT INTO objects VALUES ('a','op','ABC',10,1,2.5,1,'2025-01-01T00:00:00Z'),('b','op','ABC',10,1,2.5,1,'2025-01-02T00:00:00Z');")?;
    for (id, object, kind, t) in [
        ("o", "a", "ocm", 0),
        ("i", "a", "itc", 1),
        ("j", "b", "itc", 2),
    ] {
        db.execute("INSERT INTO trajectories VALUES(?1,?2,'op','definitive','operator_ephemeris',?3,'2025-01-01T00:00:00Z','2025-01-01T00:05:00Z',6,?4,0,NULL,NULL,'not_screened',NULL)",
            params![id,object,kind,format!("2025-01-01T00:00:0{t}Z")])?;
        db.execute(
            "INSERT INTO trajectory_files VALUES(?,?)",
            params![id, fixture(kind)],
        )?;
    }
    db.execute_batch("CREATE TRIGGER keep_ocm BEFORE DELETE ON trajectory_files WHEN OLD.trajectory_id='o' BEGIN SELECT RAISE(ABORT,'protected'); END;
        CREATE TRIGGER no_new_body BEFORE INSERT ON trajectory_files BEGIN SELECT RAISE(ABORT,'no copy'); END;
        CREATE TRIGGER no_rewrite BEFORE UPDATE ON trajectory_files BEGIN SELECT RAISE(ABORT,'no rewrite'); END;")?;
    Ok(db)
}
#[test]
fn split_preview_idempotence_and_covariance() -> Result<()> {
    let mut db = database()?;
    let before = db.total_changes();
    db.execute_batch("PRAGMA query_only=ON")?;
    let preview = execute(&mut db, false, true)?;
    assert_eq!(before, db.total_changes());
    assert_eq!(preview["pairs"], json!([["o", "i"]]));
    assert_eq!(preview["remove"], json!(["j"]));
    assert_eq!(preview["merge_into"], json!({"b":"a"}));
    assert_eq!(preview["flags"], json!([["i", true]]));
    assert!(!preview.to_string().contains("CCSDS"));
    db.execute_batch("PRAGMA query_only=OFF")?;
    let applied = execute(&mut db, true, true)?;
    assert_eq!(applied["pairs"], preview["pairs"]);
    assert_eq!(load(&db, "i", "a")?.borrowed, 6);
    assert_eq!(load(&db, "o", "a")?.borrowed, 6);
    let again = execute(&mut db, true, true)?;
    for field in ["flags", "pairs", "remove"] {
        assert_eq!(again[field], json!([]))
    }
    assert_eq!(again["merge_into"], json!({}));
    assert_eq!(
        db.query_row(
            "SELECT file_text FROM trajectory_files WHERE trajectory_id='o'",
            [],
            |r| r.get::<_, String>(0)
        )?,
        fixture("ocm")
    );
    Ok(())
}
#[test]
fn preserve_identity_links_and_references() -> Result<()> {
    for sql in [
        "UPDATE objects SET norad_id=11 WHERE id='b'",
        "UPDATE objects SET operator_id='other' WHERE id='b'",
        "UPDATE objects SET hard_body_radius=1 WHERE id='b'",
        "INSERT INTO events VALUES('b','z')",
        "INSERT INTO cdms VALUES('a','b','i','j')",
        "INSERT INTO screening_jobs VALUES('i','j','completed')",
        "UPDATE trajectories SET file_format='ocm' WHERE id='j'",
        "INSERT INTO catalog VALUES('a','operator_ephemeris','i'),('b','operator_ephemeris','j')",
    ] {
        let mut db = database()?;
        db.execute_batch(sql)?;
        let v = execute(&mut db, true, true)?;
        assert_eq!(v["merge_into"], json!({}), "{sql}");
        assert_eq!(v["remove"], json!([]), "{sql}");
    }
    for sql in [
        "UPDATE trajectories SET companion_id='elsewhere' WHERE id='o'",
        "UPDATE trajectories SET companion_id='i' WHERE id='j'",
        "UPDATE trajectories SET state_source='other' WHERE id='o'",
        "UPDATE trajectories SET operator_id='other' WHERE id='i'",
        "UPDATE trajectories SET end_at=NULL WHERE id='i'",
        "INSERT INTO itc_origins VALUES('i',42)",
    ] {
        let mut db = database()?;
        db.execute_batch(sql)?;
        assert_eq!(execute(&mut db, true, false)?["pairs"], json!([]), "{sql}");
    }
    Ok(())
}
#[test]
fn rollback_and_inline_protection() -> Result<()> {
    let mut db = database()?;
    let before = execute(&mut db, false, true)?;
    db.execute_batch("CREATE TRIGGER fail_link BEFORE UPDATE OF companion_id ON trajectories WHEN NEW.id='i' BEGIN SELECT RAISE(ABORT,'test'); END")?;
    assert!(execute(&mut db, true, true).is_err());
    assert_eq!(before, execute(&mut db, false, true)?);
    db.execute_batch("ALTER TABLE trajectories ADD COLUMN file_text TEXT")?;
    assert!(execute(&mut db, true, false).is_err());
    Ok(())
}

#[test]
fn reject_disjoint_arcs_and_running_workers() -> Result<()> {
    let mut db = database()?;
    db.execute_batch("UPDATE trajectories SET start_at='2025-01-02T00:00:00Z',end_at='2025-01-02T00:05:00Z' WHERE id='i';
        INSERT INTO screening_jobs VALUES('i','j','dispatched')")?;
    db.execute(
        "UPDATE trajectory_files SET file_text=? WHERE trajectory_id='i'",
        [fixture("itc").replace("2025001", "2025002")],
    )
    .expect_err("body guard");
    db.execute_batch("DROP TRIGGER no_rewrite")?;
    db.execute(
        "UPDATE trajectory_files SET file_text=? WHERE trajectory_id='i'",
        [fixture("itc").replace("2025001", "2025002")],
    )?;
    let report = execute(&mut db, false, false)?;
    assert_eq!(report["pairs"], json!([]));
    assert_eq!(report["skipped"], json!({"incompatible_pair":1}));
    assert!(execute(&mut db, true, false).is_err());
    assert_eq!(execute(&mut db, false, false)?, report);
    Ok(())
}
