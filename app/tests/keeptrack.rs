use rusqlite::Connection;
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn auth_is_optional_for_public_schedule_and_required_before_writes() {
    let dir = std::env::temp_dir().join(format!(
        "ss-auth-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("auth.sqlite");
    let run = |args: &[&str], configured: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_spacesafety"));
        command
            .current_dir(&dir)
            .env_remove("SPACE_SAFETY_BASE_DB")
            .env("SPACE_SAFETY_DB", &file)
            .env_remove("SPACE_SAFETY_DATA_DIR")
            .env_remove("SPACE_SAFETY_KEEPTRACK_KEY")
            .env_remove("SPACE_SAFETY_SPACETRACK_USER")
            .env_remove("SPACE_SAFETY_DISCOS_TOKEN")
            .args(args);
        if configured {
            command.env("SPACE_SAFETY_KEEPTRACK_KEY", "fixture-key");
        }
        let out = command.output().unwrap();
        for bytes in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains("fixture-key"))
        }
        out
    };
    assert!(!run(&["sync-keeptrack-feeds"], false).status.success());
    assert!(
        !run(&["sync-keeptrack-feeds", "--only", "unknown"], true)
            .status
            .success()
    );
    assert!(!run(&["sync-keeptrack"], false).status.success());
    assert!(
        !run(&["sync-keeptrack", "--norad", "0"], true)
            .status
            .success()
    );
    assert!(
        !run(&["sync-keeptrack", "--input", "sample.json"], true)
            .status
            .success()
    );
    fs::write(dir.join("sample.json"),br#"[{"tle1":"1 00001U 57001A  ","source":"example"},{"tle1":"1 A0000U 26001ABC","name":"sample"},{"tle1":"1 00000U 26001XYZ","name":"pending"}]"#).unwrap();
    let out = run(
        &[
            "sync-keeptrack",
            "--legacy-day",
            "--dry-run",
            "--input",
            "sample.json",
        ],
        false,
    );
    assert!(out.status.success());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["catalogue"]["numbered"], 2);
    assert_eq!(
        report["catalogue"]["field_audit"]["known"]["tle1"]["seen"],
        3
    );
    assert_eq!(report["catalogue"]["provisional"], 1);
    assert_eq!(report["meets_initial_minimum"], false);
    assert!(!file.exists());
    let db = Connection::open(&file).unwrap();
    db.execute_batch(include_str!("../src/ledger.sql")).unwrap();
    let before = fs::read(&file).unwrap();
    for configured in [false, true] {
        let output = run(&["data-schedule", "--status"], configured);
        assert!(output.status.success());
        let data: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            data["sources"].as_array().unwrap().len(),
            if configured { 14 } else { 8 }
        );
    }
    assert_eq!(before, fs::read(&file).unwrap());
    db.execute_batch("INSERT INTO data_sources(id,label,kind,format,enabled,created_at,updated_at) VALUES ('keeptrack-metrics','','','',0,'','')").unwrap();
    let out = run(
        &[
            "sync-keeptrack-feeds",
            "--db",
            "auth.sqlite",
            "--only",
            "metrics",
        ],
        true,
    );
    assert!(out.status.success());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report.as_object().unwrap().len(), 1);
    assert_eq!(report["metrics"]["status"], "disabled");
    assert!(!db.table_exists(None, "keeptrack_metrics").unwrap());
    assert!(!dir.join("data").exists());
    db.execute_batch("INSERT INTO data_sources(id,label,kind,format,refresh_minutes,last_success_at,created_at,updated_at) VALUES ('keeptrack-catalogue','','','',1440,strftime('%Y-%m-%dT%H:%M:%fZ','now'),'','')").unwrap();
    let skip = run(&["sync-keeptrack", "--legacy-day"], true);
    assert!(skip.status.success());
    let state: Value = serde_json::from_slice(&skip.stdout).unwrap();
    assert_eq!(state["status"], "not_due");
    let marker = fs::read_dir(dir.join("data/archive/keeptrack-sats"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(marker.is_dir());
    assert_eq!(fs::read_dir(marker).unwrap().count(), 0);
    drop(db);
    fs::remove_dir_all(dir).unwrap();
}
