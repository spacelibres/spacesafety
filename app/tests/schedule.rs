use rusqlite::Connection;
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn schedule_cli_preview_split_db_and_noop_cycles() {
    let dir = std::env::temp_dir().join(format!(
        "ss-schedule-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("spacesafety-base.sqlite");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .current_dir(&dir)
            .env_remove("SPACE_SAFETY_KEEPTRACK_KEY")
            .env_remove("SPACE_SAFETY_SPACETRACK_USER")
            .env_remove("SPACE_SAFETY_DISCOS_TOKEN")
            .env_remove("SPACE_SAFETY_BASE_DB")
            .env("SPACE_SAFETY_DB", "other.sqlite")
            .env("SPACE_SAFETY_DATA_DIR", &dir)
            .env("SPACE_SAFETY_SCHEDULE_INTERVAL_MINUTES", "0")
            .arg("data-schedule")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(!run(&["--status"]).status.success());
    assert!(!run(&["--once"]).status.success());
    assert!(!file.exists());
    let db = Connection::open(&file).unwrap();
    db.execute_batch("CREATE TABLE sentinel(x);").unwrap();
    let initial = fs::read(&file).unwrap();
    let preview = run(&["--once", "--dry-run"]);
    assert!(preview.status.success());
    let report: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let sources = report["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 8);
    assert!(
        sources
            .iter()
            .all(|s| s["state"] == "due" && s.get("result").is_none())
    );
    assert_eq!(initial, fs::read(&file).unwrap());
    db.execute_batch(include_str!("../src/ledger.sql")).unwrap();
    assert!(report.get("pipeline").is_none());
    let preview = run(&["--pipeline", "--once", "--dry-run", "--rebuild-master"]);
    assert!(preview.status.success());
    let report: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let sources = report["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 10);
    assert_eq!(sources[8]["id"], "public-spacebook-satcat");
    assert_eq!(sources[9]["id"], "public-spacebook-omm");
    assert_eq!(report["pipeline"]["master"], "if_updated");
    assert!(!run(&["--rebuild-master", "--status"]).status.success());
    assert!(
        !run(&["--pipeline", "--pipeline", "--once"])
            .status
            .success()
    );
    for row in sources {
        db.execute("INSERT INTO data_sources(id,label,kind,format,enabled,created_at,updated_at) VALUES(?,'','','',0,'','')",[row["id"].as_str().unwrap()]).unwrap();
    }
    let before = fs::read(&file).unwrap();
    let idle = run(&["--once", "--pipeline"]);
    assert!(idle.status.success());
    let report: Value = serde_json::from_slice(&idle.stdout).unwrap();
    assert_eq!(report["pipeline"]["classify"], "skipped");
    assert_eq!(report["pipeline"]["master"], "opt_in_required");
    assert_eq!(before, fs::read(&file).unwrap());
    for args in [&["--once"], &["--once"], &["--status"]] {
        let out = run(args);
        let data: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(out.status.success());
        assert!(
            data["sources"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s["state"] == "disabled" && s["next_allowed_utc"].is_null())
        );
    }
    assert!(!run(&["--loop"]).status.success());
    assert!(!run(&["--once", "--status"]).status.success());
    assert_eq!(before, fs::read(&file).unwrap());
    db.execute_batch("UPDATE data_sources SET enabled=1,last_error='private error',last_attempt_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id='celestrak-sw-csv'").unwrap();
    let failed = run(&["--once"]);
    assert_eq!(failed.status.code(), Some(1));
    let data: Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(data["failed"], true);
    assert!(!data.to_string().contains("private error"));
    assert_eq!(data["sources"][6]["state"], "retry_later");
    assert!(!dir.join("other.sqlite").exists());
    drop(db);
    fs::remove_dir_all(dir).unwrap();
}
