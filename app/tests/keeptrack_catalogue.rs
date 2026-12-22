//! Offline replay of a synthetic catalogue. Never read a local database or credential.
use serde_json::Value;
use std::{
    fs,
    io::Write,
    process::Command,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[test]
#[ignore = "full-size synthetic catalogue for resource measurements"]
fn bulk_preview() {
    let dir = std::env::temp_dir().join(format!(
        "ss-kt-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("sample.json");
    let mut w = std::io::BufWriter::new(fs::File::create_new(&file).unwrap());
    w.write_all(b"[").unwrap();
    for n in 1..=50539 {
        if n > 1 {
            w.write_all(b",").unwrap();
        }
        write!(w,r#"{{"tle1":"1 {n:05}U 26067CY  26355.00000000  .00000000  00000-0  00000-0 0  0000","tle2":"2 {n:05}  51.6400 123.0000 0001000 001.0000 123.0000 15.50000000000000","launchDate":"2026-04-12","sources":"['https://example.invalid/']","type":1,"country":"TEST","source":"fixture","name":"TEST-{n}","manufacturer":"Example","bus":"none","launchMass":"101.0","span":"0","shape":"cube","owner":"Example","dryMass":99,"length":2.0,"diameter":"1.0","configuration":"synthetic","launchSite":"example"}}"#).unwrap();
    }
    w.write_all(b"]").unwrap();
    w.flush().unwrap();
    drop(w);
    let start = Instant::now();
    let result = Command::new(env!("CARGO_BIN_EXE_spacesafety"))
        .current_dir(&dir)
        .env_remove("SPACE_SAFETY_KEEPTRACK_KEY")
        .env_remove("SPACE_SAFETY_BASE_DB")
        .env_remove("SPACE_SAFETY_DATA_DIR")
        .env("SPACE_SAFETY_DB", dir.join("unexpected.sqlite"))
        .args(["sync-keeptrack", "--dry-run", "--input", "sample.json"])
        .output()
        .unwrap();
    println!(
        "fixture bytes {} preview {:?}",
        file.metadata().unwrap().len(),
        start.elapsed()
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let v: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(v["catalogue"]["numbered"], 50539);
    assert_eq!(v["catalogue"]["coverage"]["manufacturer"]["n"], 50539);
    assert_eq!(v["catalogue"]["coverage"]["span_m"]["n"], 0);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    fs::remove_file(file).unwrap();
    fs::remove_dir(dir).unwrap();
}
