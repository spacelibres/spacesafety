//! A fresh public ledger must suppress duplicate fetches even after a transport failure.
use std::{fs, net::TcpListener, process::Command};

#[test]
fn proxy_failure_is_bounded_and_does_not_replace_manifest() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let base = dir.path().join("base.sqlite");
    let cache = dir.path().join("cache");
    fs::create_dir(&cache)?;
    let file = cache.join("MANIFEST.txt");
    let original = "MEME_50001_STARLINK-1_1_Operational_1956528000_UNCLASSIFIED.txt";
    fs::write(&file, original)?;
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .current_dir(dir.path())
            .env("SPACE_SAFETY_BASE_DB", &base)
            .env("SPACE_SAFETY_CACHE_DIR", &cache)
            .env("HTTPS_PROXY", "http://127.0.0.1:1")
            .arg("fetch-ephemeris")
            .args(args)
            .output()
    };
    for args in [
        vec!["--manifest", "--objects", "STARLINK-1"],
        vec!["--manifest", "--count", "1"],
        vec!["--ocm-only"],
        vec!["--manifest", "--nodes", "bad@node:80"],
    ] {
        let out = run(&args)?;
        assert!(!out.status.success());
        assert!(!base.exists());
        assert!(!String::from_utf8_lossy(&out.stderr).contains("bad@node"));
    }
    let node = TcpListener::bind("127.0.0.1:0")?.local_addr()?.to_string();
    for _ in 0..2 {
        let out = run(&["--nodes", &node, "--manifest", "--concurrency", "16"])?;
        assert!(!out.status.success());
        assert!(!String::from_utf8_lossy(&out.stderr).contains(&node));
        assert_eq!(fs::read_to_string(&file)?, original);
        assert_eq!(fs::read_dir(&cache)?.count(), 1);
    }
    let db = rusqlite::Connection::open(&base)?;
    let (n, error): (i64, String) = db.query_row(
        "SELECT count(*),min(error) FROM source_fetches WHERE status='failed'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(n, 1);
    assert_eq!(error, "manifest_proxy_failed");
    Ok(())
}
