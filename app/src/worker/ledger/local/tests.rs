use super::*;
use std::{fs, path::PathBuf, process::Command, thread};

pub(super) fn fixture() -> (Connection, PathBuf) {
    let path = std::env::temp_dir().join(format!(
        "ss-local-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::File::create_new(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    super::super::tests::setup(&db);
    db.execute_batch(
        "CREATE TABLE itc_origins(trajectory_id TEXT,norad_id INTEGER);
        CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT);
        UPDATE trajectories SET state_source='operator_ephemeris',file_format='utc',point_count=6,
          start_at='2025-01-01T00:00:00Z',end_at='2025-01-01T00:05:00Z';",
    )
    .unwrap();
    let a = crate::feeds::tests::fixture("utc");
    let b: String = (0..6)
        .map(|n| {
            format!(
                "2025/01/01 00:0{n}:00.000 6900.01 {} 0 0 0.1 7\n",
                6 * n - 15
            )
        })
        .collect();
    db.execute(
        "INSERT INTO trajectory_files VALUES('a',?1),('b',?2)",
        params![a, b],
    )
    .unwrap();
    (db, path)
}
fn preview(db: &mut Connection) -> String {
    let (tx, r) = process(db, None).unwrap();
    assert_eq!(r["status"], "preview");
    assert_eq!(r["cdms"], 1);
    tx.commit().unwrap();
    r["confirmation"].as_str().unwrap().to_string()
}
pub(super) fn state(db: &Connection) -> (String, i64, i64, i64) {
    db.query_row(
        "SELECT status,attempts,(SELECT count(*) FROM events),(SELECT count(*) FROM cdms)
        FROM screening_jobs WHERE id='j1'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .unwrap()
}

#[test]
fn rejects_stale_or_private_and_rolls_back_partial_results() {
    let (mut db, path) = fixture();
    let key = preview(&mut db);
    for (change, undo) in [
        (
            "UPDATE objects SET hard_body_radius=3 WHERE id='o1'",
            "UPDATE objects SET hard_body_radius=1 WHERE id='o1'",
        ),
        (
            "UPDATE trajectories SET upload_type='hypothetical' WHERE id='b'",
            "UPDATE trajectories SET upload_type='definitive' WHERE id='b'",
        ),
        (
            "UPDATE screening_jobs SET attempts=1",
            "UPDATE screening_jobs SET attempts=0",
        ),
        (
            "UPDATE trajectories SET operator_id='bad' WHERE id='a'",
            "UPDATE trajectories SET operator_id='p'",
        ),
        ("CREATE TABLE replay_meta(x)", "DROP TABLE replay_meta"),
        (
            "CREATE TRIGGER reject BEFORE INSERT ON cdms BEGIN SELECT raise(ABORT,'test'); END",
            "DROP TRIGGER reject",
        ),
        (
            "UPDATE trajectory_files SET file_text='' WHERE trajectory_id='a'",
            "DELETE FROM trajectory_files WHERE trajectory_id='a'",
        ),
    ] {
        db.execute_batch(change).unwrap();
        assert!(process(&mut db, Some(&key)).is_err(), "{change}");
        db.execute_batch(undo).unwrap();
        assert_eq!(state(&db), ("pending".into(), 0, 0, 0));
    }
    db.execute(
        "INSERT INTO trajectory_files VALUES('a',?1)",
        [crate::feeds::tests::fixture("utc")],
    )
    .unwrap();
    db.execute_batch("UPDATE trajectories SET upload_type='hypothetical' WHERE id='a'")
        .unwrap();
    assert!(process(&mut db, Some(&key)).is_err());
    let key = preview(&mut db);
    process(&mut db, Some(&key)).unwrap().0.commit().unwrap();
    assert_eq!(state(&db), ("completed".into(), 1, 0, 1));
    db.execute_batch("UPDATE cdms SET seq=50; UPDATE stream_seq SET value=1 WHERE name='cdms'")
        .unwrap();
    super::super::tests::more(&db, 2);
    let key = preview(&mut db);
    process(&mut db, Some(&key)).unwrap().0.commit().unwrap();
    assert_eq!(
        db.query_row("SELECT max(seq) FROM cdms", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        51
    );
    drop(db);
    fs::remove_file(path).unwrap();
}

#[test]
fn interrupted_writer() {
    const CHILD: &str = "SS_TEST_HANDOFF_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let mut db = Connection::open(path).unwrap();
        let key = preview(&mut db);
        let (tx, _) = process(&mut db, Some(&key)).unwrap();
        assert_eq!(state(&tx), ("completed".into(), 1, 1, 1));
        println!("transaction ready");
        thread::sleep(Duration::from_secs(15));
        panic!("parent failed to interrupt uncommitted writer");
    }
    use std::io::{BufRead, BufReader};
    let (mut db, path) = fixture();
    db.busy_timeout(Duration::ZERO).unwrap();
    let key = preview(&mut db);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .env(CHILD, &path)
        .args([
            "--exact",
            "worker::ledger::local::tests::interrupted_writer",
            "--nocapture",
        ])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    assert!(
        BufReader::new(child.stdout.take().unwrap())
            .lines()
            .any(|l| l.unwrap().contains("transaction ready"))
    );
    let legacy = "UPDATE screening_jobs SET status='dispatched',worker_id='legacy',attempts=attempts+1 WHERE id='j1' AND status='pending'";
    assert_eq!(state(&db), ("pending".into(), 0, 0, 0));
    assert!(process(&mut db, Some(&key)).is_err());
    assert_eq!(
        db.execute(legacy, []).unwrap_err().sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy)
    );
    child.kill().unwrap();
    child.wait().unwrap();
    drop(db);
    let mut db = Connection::open(&path).unwrap();
    assert_eq!(state(&db), ("pending".into(), 0, 0, 0));
    assert_eq!(db.execute(legacy, []).unwrap(), 1);
    assert_eq!(process(&mut db, None).unwrap().1["status"], "busy");
    assert!(process(&mut db, Some(&key)).is_err());
    db.execute_batch("UPDATE screening_jobs SET status='pending',worker_id=NULL")
        .unwrap();
    assert!(process(&mut db, Some(&key)).is_err());
    let fresh = preview(&mut db);
    process(&mut db, Some(&fresh)).unwrap().0.commit().unwrap();
    assert!(process(&mut db, Some(&fresh)).is_err());
    assert_eq!(state(&db), ("completed".into(), 2, 1, 1));
    drop(db);
    fs::remove_file(path).unwrap();
}
#[test]
#[ignore = "requires local ITC observations"]
fn observed_handoff() {
    let mut db = store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    db.execute_batch("PRAGMA temp_store=MEMORY;
        CREATE TEMP TABLE screening_jobs AS
        SELECT 'sample' AS id,a.trajectory_id AS trajectory_id,b.trajectory_id AS against_trajectory_id,
        0 AS attempts,1 AS seq,'pending' AS status,'sample' AS created_at,
        NULL AS worker_id,NULL AS dispatched_at,NULL AS completed_at
        FROM itc_origins a JOIN itc_origins b ON a.norad_id<b.norad_id
        JOIN trajectories x ON x.id=a.trajectory_id JOIN trajectories y ON y.id=b.trajectory_id
        WHERE x.file_format='itc' AND y.file_format='itc' AND x.start_at<y.end_at AND y.start_at<x.end_at
        ORDER BY a.epoch DESC,b.epoch DESC,a.norad_id,b.norad_id LIMIT 1;").unwrap();
    let start = Instant::now();
    let (tx, report) = process(&mut db, None).unwrap();
    assert_eq!(report["status"], "preview");
    println!(
        "two observed ITC inputs, in-memory job: {} messages, {} ms",
        report["cdms"],
        start.elapsed().as_millis()
    );
    assert_eq!(
        tx.query_row("SELECT attempts FROM temp.screening_jobs", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
