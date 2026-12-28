//! Exercise CLI status codes and cache selection in a process with no inherited paths.
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn local_config_and_failure_cursor() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let cache = root.join("archive");
    fs::create_dir(&cache)?;
    fs::write(
        root.join(".env.local"),
        "SPACE_SAFETY_DB=existing.sqlite\nSPACE_SAFETY_CACHE_DIR=archive\n",
    )?;
    let db = root.join("existing.sqlite");
    rusqlite::Connection::open(&db)?.execute_batch("CREATE TABLE marker(id INTEGER)")?;
    let before = fs::read(&db)?;
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .current_dir(root)
            .env_remove("SPACE_SAFETY_DB")
            .env_remove("SPACE_SAFETY_CACHE_DIR")
            .env("HTTPS_PROXY", "http://127.0.0.1:1")
            .args(args)
            .output()
    };
    let empty = run(&["itc-cache"])?;
    assert!(empty.status.success(), "{:?}", empty.stderr);
    assert_eq!(
        serde_json::from_slice::<Value>(&empty.stdout)?["result"]["cached"],
        0
    );
    fs::write(
        cache.join("MANIFEST.txt"),
        "MEME_50001_STARLINK-1_1_Operational_1956528000_UNCLASSIFIED.txt",
    )?;
    fs::write(cache.join("STARLINK-1.itc"), "invalid delivery")?;
    let bad = run(&["itc-cache", "--batch", "1"])?;
    assert!(!bad.status.success());
    let data = serde_json::from_slice::<Value>(&bad.stdout)?;
    assert_eq!(data["result"]["failure"]["reason"], "invalid_itc");
    assert!(data["result"]["last_completed"].is_null());
    let object = run(&["itc-batch", "--objects", "STARLINK-1", "--local-only"])?;
    assert!(!object.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&object.stdout)?["result"]["failed"],
        1
    );
    assert!(
        !run(&["itc-cache", "--after", "STARLINK-5", "--apply"])?
            .status
            .success()
    );
    assert!(!run(&["itc-batch", "--ocm-only"])?.status.success());
    assert_eq!(fs::read(&db)?, before);
    assert_eq!(fs::read_dir(cache)?.count(), 2);
    assert!(!root.join("data").exists());
    Ok(())
}
