//! Exercise database selection and dry-run defaults without real credentials.
#[path = "../src/screening_schema.rs"]
mod schema;
use rusqlite::Connection;
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn operator_database_and_write_gates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("operator.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch("CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT NOT NULL);
        CREATE TABLE itc_origins(trajectory_id TEXT PRIMARY KEY,norad_id INTEGER NOT NULL);
        INSERT INTO objects VALUES('a','owner','demo',1,1,0,1,'2025-01-01','2025-01-01');
        INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,seq,has_covariance)
        VALUES('t','a','owner','definitive','operator_ephemeris','utc','2025-01-01T00:00:00Z','2025-01-01T00:05:00Z',6,'2025-01-01T00:00:00Z','2025-01-01T00:00:00Z',1,1);").unwrap();
    let mut raw = String::from("UTC EME2000\n");
    for minute in 0..6 {
        raw.push_str(&format!("2025/01/01 00:0{minute}:00.000 6900 0 0 0 0 7\n"))
    }
    db.execute("INSERT INTO trajectory_files VALUES('t',?)", [raw])
        .unwrap();
    fs::write(
        dir.path().join(".env.local"),
        "SPACE_SAFETY_DB=operator.sqlite\n",
    )
    .unwrap();
    let call = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .current_dir(dir.path())
            .env_remove("SPACE_SAFETY_DB")
            .env("SPACE_SAFETY_BASE_DB", "unrelated.sqlite")
            .args(args)
            .output()
            .unwrap()
    };
    let flag = || {
        db.query_row(
            "SELECT has_covariance FROM trajectories WHERE id='t'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    for name in ["norad-backfill", "migrate-trajectories"] {
        let o = call(&[name]);
        assert!(o.status.success(), "{:?}", o.stderr);
        assert_eq!(
            serde_json::from_slice::<Value>(&o.stdout).unwrap()["result"]["apply"],
            false
        );
        assert!(!call(&[name, "--dry-run", "--apply"]).status.success());
        assert_eq!(flag(), 1);
    }
    assert!(
        !call(&["migrate-trajectories", "--deduplicate", "--deduplicate"])
            .status
            .success()
    );
    assert!(call(&["migrate-trajectories", "--apply"]).status.success());
    assert_eq!(flag(), 0);
    assert!(!dir.path().join("unrelated.sqlite").exists());
}
