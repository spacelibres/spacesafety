use rusqlite::Connection;
use serde_json::Value;
use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn credential_boundaries_and_disabled_group() {
    let dir = std::env::temp_dir().join(format!(
        "discos-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("example.sqlite");
    let run = |args: &[&str], esa: bool, kt: bool| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_spacesafety"));
        c.current_dir(&dir)
            .env("SPACE_SAFETY_DB", &file)
            .env_remove("SPACE_SAFETY_BASE_DB")
            .env_remove("SPACE_SAFETY_DATA_DIR")
            .env_remove("SPACE_SAFETY_KEEPTRACK_KEY")
            .env_remove("SPACE_SAFETY_SPACETRACK_USER")
            .env_remove("SPACE_SAFETY_DISCOS_TOKEN");
        if esa {
            c.env("SPACE_SAFETY_DISCOS_TOKEN", "test-only-token");
        }
        if kt {
            c.env("SPACE_SAFETY_KEEPTRACK_KEY", "test-only-key");
        }
        let out = c.args(args).output().unwrap();
        for bytes in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains("test-only"))
        }
        out
    };
    assert!(!run(&["sync-discos"], false, true).status.success());
    assert!(
        !run(
            &["sync-discos", "--only", "https://other.invalid/"],
            true,
            false
        )
        .status
        .success()
    );
    assert!(
        !run(&["sync-discos", "--max-pages", "0"], true, false)
            .status
            .success()
    );
    assert!(!file.exists());
    let db = Connection::open(&file).unwrap();
    db.execute_batch(include_str!("../src/ledger.sql")).unwrap();
    db.execute_batch("INSERT INTO data_sources(id,label,kind,format,enabled,created_at,updated_at) VALUES('discos-objects','','','',0,'','')").unwrap();
    let before = fs::read(&file).unwrap();
    for (esa, kt, n) in [
        (false, false, 8),
        (true, false, 14),
        (false, true, 14),
        (true, true, 20),
    ] {
        let out = run(&["data-schedule", "--once", "--dry-run"], esa, kt);
        assert!(out.status.success());
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        let sources = v["sources"].as_array().unwrap();
        assert_eq!(sources.len(), n);
        assert_eq!(
            sources
                .iter()
                .filter(|s| s["id"].as_str().unwrap().starts_with("discos-"))
                .count(),
            if esa { 6 } else { 0 }
        );
    }
    assert_eq!(fs::read(&file).unwrap(), before);
    let out = run(
        &["sync-discos", "--only", "objects", "--max-pages", "1"],
        true,
        false,
    );
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["discos-objects"]["status"], "disabled");
    assert!(!db.table_exists(None, "discos_objects").unwrap());
    drop(db);
    fs::remove_dir_all(dir).unwrap();
}
