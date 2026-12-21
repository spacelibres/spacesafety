#![cfg(feature = "worker")]
#[path = "../src/screening_schema.rs"]
mod schema;
use rusqlite::Connection;
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn only_one_process_can_commit_the_confirmed_head() {
    let file = std::env::temp_dir().join(format!(
        "ss-handoff-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::File::create_new(&file).unwrap();
    let db = Connection::open(&file).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL;
        CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT);
        CREATE TABLE itc_origins(trajectory_id TEXT,norad_id INTEGER);
        INSERT INTO operators(id,name,created_at,updated_at) VALUES('op','test','t','t');
        INSERT INTO objects(id,operator_id,object_name,hard_body_radius,maneuverability,created_at,updated_at)
        VALUES('x','op','X',1,0,'t','t'),('y','op','Y',1,1,'t','t');
        INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,
            start_at,end_at,point_count,uploaded_at,created_at,seq)
        SELECT id,id,'op','definitive','operator_ephemeris','utc','2025-01-01T00:00:00Z','2025-01-01T00:05:00Z',6,'t','t',rowid FROM objects;
        INSERT INTO screening_jobs(id,trajectory_id,against_trajectory_id,created_at,seq)
        VALUES('one','x','y','t',1),('two','y','x','t',2);").unwrap();
    let track = |x| {
        (0..6)
            .map(|n| format!("2025/01/01 00:0{n}:00.000 {x} 0 0 0 0 7\n"))
            .collect::<String>()
    };
    db.execute(
        "INSERT INTO trajectory_files VALUES('x',?1),('y',?2)",
        [track(6900), track(7000)],
    )
    .unwrap();
    let cmd = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_spacesafety"));
        c.env("SPACE_SAFETY_DB", &file).arg("screen-next");
        c
    };
    let preview = cmd().output().unwrap();
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let v: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let key = v["result"]["confirmation"].as_str().unwrap();
    assert_eq!(v["result"]["job_id"], "one");
    let apply = || {
        cmd()
            .args(["--apply", key])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let children = [apply(), apply()];
    assert_eq!(
        children
            .into_iter()
            .map(|mut c| c.wait().unwrap())
            .filter(|s| s.success())
            .count(),
        1
    );
    let state = |id: &str| {
        db.query_row(
            "SELECT status,attempts FROM screening_jobs WHERE id=?1",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .unwrap()
    };
    assert_eq!(state("one"), ("completed".to_string(), 1));
    assert_eq!(state("two"), ("pending".to_string(), 0));
    drop(db);
    fs::remove_file(file).unwrap();
}
