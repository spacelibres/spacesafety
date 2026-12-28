#![cfg(feature = "worker")]
#[path = "../src/screening_schema.rs"]
mod schema;
use rusqlite::{Connection, params};
use serde_json::Value;
use std::process::Command;

#[test]
fn cli_preview_approval_and_retry() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("business.sqlite");
    let db = Connection::open(&path)?;
    db.execute_batch(schema::SCHEMA)?;
    db.execute_batch(
        "CREATE TABLE itc_origins(trajectory_id TEXT PRIMARY KEY,norad_id INTEGER);
        CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT);
        INSERT INTO operators(id,name,created_at,updated_at) VALUES('op','example','t','t');",
    )?;
    for (id, speed) in [("a", 0), ("b", 1), ("c", 2)] {
        db.execute(
            "INSERT INTO objects VALUES(?1,'op',?1,NULL,2,1,1,'t','t')",
            [id],
        )?;
        db.execute("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,seq)
            VALUES(?1,?1,'op','definitive','operator_ephemeris','utc','2025-01-01T00:00:00Z','2025-01-01T00:05:00Z',6,'2025-01-01T00:00:00Z','2025-01-01T00:00:00Z',?2)",params![id,speed+1])?;
        let body: String = (0..6)
            .map(|i| {
                format!(
                    "2025/01/01 00:0{i}:00.000 {} {} 0 0 {} 7\n",
                    6900. + speed as f64 * 0.01,
                    (6 * i - 15) * speed,
                    speed as f64 * 0.1
                )
            })
            .collect();
        db.execute(
            "INSERT INTO trajectory_files VALUES(?,?)",
            params![id, body],
        )?;
        db.execute(
            "INSERT INTO catalog VALUES(?1,'operator_ephemeris',?1,'t')",
            [id],
        )?;
    }
    let command = |name: &str, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .current_dir(tmp.path())
            .env("SPACE_SAFETY_DB", &path)
            .arg(name)
            .args(args)
            .output()
    };
    let run = |args: &[&str]| command("screen-catalog", args);
    let before = run(&["--chunk", "40", "--dry-run"])?;
    assert!(before.status.success(), "{:?}", before.stderr);
    let report = serde_json::from_slice::<Value>(&before.stdout)?;
    let r = &report["result"];
    assert_eq!(r["pairs"], 3);
    assert_eq!(r["coverage"], "full");
    assert_eq!(r["cdms_written"], 0);
    assert_eq!(r["chunk"], 8);
    let original = std::fs::read(&path)?;
    let mut snapshot = Value::Null;
    for args in [
        vec!["3", "--block", "1", "--window", "0"],
        vec!["--shuffle", "3", "--block", "2"],
    ] {
        let out = command("probe-screen", &args)?;
        assert!(out.status.success(), "{:?}", out.stderr);
        let p = serde_json::from_slice::<Value>(&out.stdout)?;
        let v = &p["result"];
        assert_eq!(v["read_only"], true);
        assert_eq!(v["pairs"], 3);
        let size = v["block"].as_u64().unwrap().to_string();
        let scan = run(&["--block", &size, "--dry-run"])?;
        assert!(scan.status.success());
        let report = serde_json::from_slice::<Value>(&scan.stdout)?;
        assert_eq!(v["loads"], report["result"]["block_track_loads"]);
        assert_eq!(v["loads"], if size == "1" { 4 } else { 3 });
        assert_eq!(v["event_count"], r["events"].as_array().unwrap().len());
        assert_eq!(v["overlap_segments_screened"], 15);
        assert_eq!(
            v["loaded_states"].as_u64(),
            v["loads"].as_u64().map(|n| 6 * n)
        );
        assert_eq!(
            v["pair_timing"]["bands"]
                .as_array()
                .unwrap()
                .iter()
                .map(|b| b["pairs"].as_u64().unwrap())
                .sum::<u64>(),
            3
        );
        if snapshot.is_null() {
            snapshot = v["snapshot"].clone();
        }
        assert!(snapshot.is_string());
        assert_eq!(v["snapshot"], snapshot);
    }
    for args in [
        vec!["1"],
        vec!["1025"],
        vec!["2", "3"],
        vec!["--shuffle", "--shuffle"],
        vec!["--apply", &"0".repeat(64)],
    ] {
        assert!(!command("probe-screen", &args)?.status.success());
    }
    assert_eq!(original, std::fs::read(&path)?);
    assert!(!db.table_exists(None, "ss_catalog_screen")?);
    let parallel = command("screen-parallel", &["--block", "300", "--threads", "3"])?;
    assert!(parallel.status.success());
    let p = serde_json::from_slice::<Value>(&parallel.stdout)?;
    assert_eq!(p["result"]["events"], r["events"]);
    assert_eq!(p["result"]["window_ms"], 120000);
    let token = r["confirmation"].as_str().unwrap();
    assert!(!run(&["--limit", "2", "--apply", token])?.status.success());
    for count in [3, 0] {
        let out = run(&["--chunk", "2", "--threads", "2", "--apply", token])?;
        assert!(out.status.success(), "{:?}", out.stderr);
        let report = serde_json::from_slice::<Value>(&out.stdout)?;
        assert_eq!(report["result"]["events"], r["events"]);
        assert_eq!(report["result"]["cdms_written"], count);
    }
    let count = db.query_row(
        "SELECT count(*) FROM cdms c JOIN events e ON e.id=c.event_id
        WHERE c.object1_id=e.object1_id AND c.object2_id=e.object2_id
        AND c.probability_of_collision IS NULL AND c.is_active=1",
        [],
        |r| r.get::<_, i64>(0),
    )?;
    assert_eq!(count, 3);
    let out = command("screen-sharded", &["--size", "2", "--dry-run"])?;
    assert!(out.status.success());
    let preview = serde_json::from_slice::<Value>(&out.stdout)?;
    let key = preview["result"]["confirmation"].as_str().unwrap();
    assert!(!db.table_exists(None, "ss_catalog_shard")?);
    for already in [0, 3] {
        let out = command(
            "screen-sharded",
            &["--size", "2", "--resume", "--apply", key],
        )?;
        assert!(out.status.success(), "{:?}", out.stderr);
        let res = serde_json::from_slice::<Value>(&out.stdout)?;
        assert_eq!(res["result"]["resumed_pairs"], already);
        assert_eq!(res["result"]["cdms_written"], 0);
        assert_eq!(res["result"]["events"], 3);
    }
    assert_eq!(
        db.query_row("SELECT count(*) FROM screening_jobs", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    // An uneven final shard and block. Keep the three known crossings, then
    // add 254 disjoint analytic paths, each separated by 100 km in X.
    db.execute_batch("BEGIN")?;
    for n in 3..257 {
        let id = format!("far-{n:03}");
        db.execute(
            "INSERT INTO objects VALUES(?1,'op',?1,NULL,2,1,1,'t','t')",
            [&id],
        )?;
        db.execute("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,seq)
            SELECT ?1,?1,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,?2 FROM trajectories WHERE id='a'",params![id,n+1])?;
        db.execute("INSERT INTO trajectory_files SELECT ?1,replace(file_text,'6900 ',?2) FROM trajectory_files WHERE trajectory_id='a'",params![id,format!("{} ",6900+100*n)])?;
        db.execute(
            "INSERT INTO catalog VALUES(?1,'operator_ephemeris',?1,'t')",
            [&id],
        )?;
    }
    db.execute_batch("COMMIT")?;
    for (ms, pruned) in [("0", 0), ("60000", 32893)] {
        let out = command(
            "screen-sharded",
            &[
                "--size",
                "33",
                "--chunk",
                "8",
                "--threads",
                "1",
                "--window",
                ms,
            ],
        )?;
        assert!(out.status.success(), "{:?}", out.stderr);
        let report = serde_json::from_slice::<Value>(&out.stdout)?;
        let r = &report["result"];
        assert_eq!(r["eligible"], 257);
        assert_eq!(r["pairs"], 32896);
        assert_eq!(r["events"], 3);
        assert_eq!(r["newly_pruned"], pruned);
        assert!(r["peak_loaded_tracks"].as_u64().unwrap() <= 16);
        assert!(r["peak_loaded_states"].as_u64().unwrap() <= 96);
    }
    Ok(())
}
