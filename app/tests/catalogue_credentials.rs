use serde_json::Value;
use std::{fs, process::Command};

#[cfg(windows)]
#[test]
fn track_status_never_combines_a_partial_override_with_saved_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("empty.sqlite");
    fs::write(&db, []).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spacesafety"))
        .current_dir(dir.path())
        .env_remove("SPACE_SAFETY_DATA_DIR")
        .env("SPACE_SAFETY_DB", &db)
        .env("SPACE_SAFETY_BASE_DB", &db)
        .env("SPACE_SAFETY_SPACETRACK_USER", "fixture-track-override")
        .env_remove("SPACE_SAFETY_SPACETRACK_PASS")
        .args(["sync-space-track", "--windows-vault", "--status"])
        .output()
        .unwrap();
    assert!(out.status.success());
    for bytes in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains("fixture-track-override"));
    }
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let feeds = report.as_object().unwrap();
    assert_eq!(feeds.len(), 7);
    for row in feeds.values() {
        let status = &row["credential_status"];
        assert_eq!(status["configured"], false);
        assert_eq!(status["user"], "process");
        assert_ne!(status["password"], "windows_vault");
        assert!(row["result"].is_null());
    }
    assert_eq!(fs::metadata(db).unwrap().len(), 0);
}

#[test]
fn preview_priority_redaction_and_headless_guard() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.sqlite");
    fs::write(&path, []).unwrap();
    let config = dir.path().join(".env.local");
    let content = "\u{feff}SPACE_SAFETY_SPACETRACK_USER='fixture-user'\nSPACE_SAFETY_SPACETRACK_PASS=\"fixture=pass!\"\nSPACE_SAFETY_KEEPTRACK_KEY=fixture-key\nSPACE_SAFETY_DISCOS_TOKEN=\n";
    fs::write(&config, content).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .current_dir(dir.path())
            .env_remove("SPACE_SAFETY_BASE_DB")
            .env_remove("SPACE_SAFETY_DATA_DIR")
            .env("SPACE_SAFETY_DB", &path)
            .env_remove("SPACE_SAFETY_SPACETRACK_USER")
            .env_remove("SPACE_SAFETY_SPACETRACK_PASS")
            .env("SPACE_SAFETY_KEEPTRACK_KEY", " ")
            .env("SPACE_SAFETY_DISCOS_TOKEN", "fixture-token")
            .args(["data-schedule", "--catalogue"])
            .args(args)
            .output()
            .unwrap();
        for bytes in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains("fixture"));
        }
        out
    };
    for mode in ["--status", "--dry-run"] {
        let out = run(&[mode]);
        assert!(out.status.success());
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        let status = &report["credential_status"];
        assert_eq!(status["space_track"]["configured"], true);
        assert_eq!(status["space_track"]["user"], "file");
        assert_eq!(status["keeptrack"]["key"], "empty_process_shadows_file");
        assert_eq!(status["keeptrack"]["configured"], false);
        assert_eq!(status["discos"]["token"], "process");
    }
    for mode in ["--once", "--loop", "--dry-run"] {
        let out = run(&[mode, "--prompt"]);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("interactive terminal"));
    }
    for args in [
        &["--status", "--prompt"][..],
        &["--once", "--prompt", "--prompt"],
        &["--prompt", "fixture-plaintext"],
    ] {
        assert!(!run(args).status.success());
    }
    assert_eq!(fs::read_to_string(config).unwrap(), content);
    assert_eq!(fs::metadata(path).unwrap().len(), 0);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}
