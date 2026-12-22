//! Exercise the shipped command, with the operator database explicitly redirected.
#[path = "../src/screening_schema.rs"]
mod schema;
use rusqlite::Connection;
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn local_itc_import_requires_apply() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("base.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch("CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT NOT NULL);
      CREATE TABLE itc_origins(trajectory_id TEXT PRIMARY KEY,norad_id INTEGER NOT NULL,manifest_file TEXT NOT NULL,epoch TEXT NOT NULL,received_at TEXT NOT NULL);").unwrap();
    let name = "STARLINK-12345";
    fs::write(
        tmp.path().join("MANIFEST.txt"),
        "MEME_50001_STARLINK-12345_1_Operational_1956528000_UNCLASSIFIED.txt",
    )
    .unwrap();
    let mut text = String::from(
        "created:2032-01-01 00:00:00 UTC\nephemeris_start:2032-01-01 00:00:00 UTC ephemeris_stop:2032-01-01 00:01:00 UTC step_size:60\nephemeris_source:blend\nUVW\n",
    );
    for m in 0..2 {
        text.push_str(&format!("2032001000{m}00.000 6900 0 0 0 7.5 0\n"));
        text.push_str(&"0 0 0 0 0 0 0\n".repeat(3));
    }
    fs::write(tmp.path().join(format!("{name}.itc")), text).unwrap();
    let call = |write: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spacesafety"));
        cmd.env("SPACE_SAFETY_DB", &path)
            .env_remove("SPACE_SAFETY_BASE_DB")
            .arg("itc-import")
            .arg(tmp.path())
            .arg(name);
        if write {
            cmd.arg("--apply");
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone()
    };
    let count = || {
        db.query_row("SELECT count(*) FROM trajectory_files", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    assert_eq!(call(false)["status"], "preview");
    assert_eq!(count(), 0);
    let created = call(true);
    assert_eq!(created["status"], "created");
    assert_eq!(created["points"], 2);
    assert!(created["id"].is_string());
    for write in [false, true] {
        let again = call(write);
        assert_eq!(again["status"], "reused");
        assert_eq!(again["id"], created["id"]);
    }
    assert_eq!(count(), 1);
}
