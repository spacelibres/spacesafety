//! Exercise the shipped command, with the operator database explicitly redirected.
#[path = "../src/screening_schema.rs"]
mod schema;
use rusqlite::Connection;
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn local_itc_import_requires_apply() {
    fixture(false)
}
#[test]
fn batch_is_explicit_and_reuses_imports() {
    fixture(true)
}
fn fixture(use_batch: bool) {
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
    if !use_batch {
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
        return;
    }
    let batch = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .env("SPACE_SAFETY_DB", &path)
            .env("SPACE_SAFETY_CACHE_DIR", tmp.path())
            .env("SS_B1_OFFLINE", "1")
            .env_remove("SPACE_SAFETY_BASE_DB")
            .args(["itc-batch", "--local-only"])
            .args(args)
            .output()
            .unwrap()
    };
    let report = |args: &[&str], success: bool| {
        let output = batch(args);
        assert_eq!(
            output.status.success(),
            success,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"].clone()
    };
    for args in [
        vec!["--objects", "../bad"],
        vec!["--objects", "STARLINK-1,STARLINK-1"],
        vec!["--manifest", "0"],
        vec!["--objects", name, "--manifest", "1"],
        vec!["--ocm-only"],
        vec!["--objects", name, "--apply", "--apply"],
    ] {
        assert!(!batch(&args).status.success());
    }
    let dry = report(&["--manifest", "1"], true);
    assert_eq!(dry["items"][0]["status"], "preview");
    assert_eq!(count(), 0);
    let partial = report(
        &["--objects", "STARLINK-999,STARLINK-12345", "--apply"],
        false,
    );
    assert_eq!(partial["requested"], 2);
    assert_eq!(partial["failed"], 1);
    assert_eq!(partial["items"][0]["reason"], "not_in_manifest");
    assert_eq!(partial["items"][1]["status"], "created");
    assert_eq!(count(), 1);
    let reuse = report(&["--all-local", "--apply"], true);
    assert_eq!(reuse["items"][0]["status"], "reused");
    assert_eq!(reuse["items"][0]["id"], partial["items"][1]["id"]);
    assert_eq!(count(), 1);
    assert_eq!(call(true)["status"], "reused");
}

#[test]
fn local_manifest_diagnostics_fail_closed_without_samples() {
    let tmp = tempfile::tempdir().unwrap();
    let manifest = tmp.path().join("MANIFEST.txt");
    let input = "MEME_50001_STARLINK-12345_1_Operational_1956528000_UNCLASSIFIED.txt";
    fs::write(&manifest, input).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spacesafety"))
        .env("SPACE_SAFETY_CACHE_DIR", tmp.path())
        .env_remove("SPACE_SAFETY_DB")
        .args(["probe-manifest", "--local-only"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let data: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(data["result"]["missing"], 1);
    assert_eq!(data["result"]["matched"], 0);
    assert_eq!(fs::read_to_string(manifest).unwrap(), input);
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
}
