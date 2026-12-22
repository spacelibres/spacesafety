//! Both commands must remain usable without the web service or a writable catalogue.
use rusqlite::Connection;
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn local_reports_keep_input_unchanged() {
    let dir = std::env::temp_dir().join(format!(
        "ss-reports-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("source.sqlite");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .current_dir(&dir)
            .env_remove("SPACE_SAFETY_DB")
            .env_remove("SPACE_SAFETY_BASE_DB")
            .env_remove("SPACE_SAFETY_DATA_DIR")
            .env("SPACE_SAFETY_ST_BUDGET_DIR", dir.join("quota"))
            .args(args)
            .output()
            .unwrap()
    };
    fs::write(dir.join(".env.local"), "SPACE_SAFETY_DB='source.sqlite'\n").unwrap();
    assert!(!run(&["data-health"]).status.success());
    assert!(!file.exists());
    Connection::open(&file).unwrap().execute_batch("CREATE TABLE earth_orientation(mjd INTEGER);INSERT INTO earth_orientation VALUES(40587),(40588);").unwrap();
    let initial = fs::read(&file).unwrap();
    let good = run(&["data-inventory", "--domain", "eop", "--json"]);
    assert!(
        good.status.success(),
        "{}",
        String::from_utf8_lossy(&good.stderr)
    );
    let row: Value = serde_json::from_slice(&good.stdout).unwrap();
    assert_eq!(row["domains"][0]["rows"], 2);
    assert_eq!(row["failed"], false);
    let missing = run(&["data-inventory", "--json"]);
    assert_eq!(missing.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&missing.stdout).unwrap()["failed"],
        true
    );
    assert!(!run(&["data-inventory", "--domain"]).status.success());
    let health = run(&["data-health", "--verbose", "--json"]);
    assert!(health.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&health.stdout).unwrap()["problems"],
        8
    );
    assert!(run(&["data-health", "--verbose"]).status.success());
    assert!(!dir.join("quota").exists());
    assert_eq!(fs::read(file).unwrap(), initial);
    fs::remove_dir_all(dir).unwrap();
}
