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
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .current_dir(tmp.path())
            .env("SPACE_SAFETY_DB", &path)
            .arg("screen-catalog")
            .args(args)
            .output()
    };
    let before = run(&["--chunk", "40", "--dry-run"])?;
    assert!(before.status.success(), "{:?}", before.stderr);
    let report = serde_json::from_slice::<Value>(&before.stdout)?;
    let r = &report["result"];
    assert_eq!(r["pairs"], 3);
    assert_eq!(r["coverage"], "full");
    assert_eq!(r["cdms_written"], 0);
    assert_eq!(r["chunk"], 8);
    assert!(!db.table_exists(None, "ss_catalog_screen")?);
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
    assert_eq!(
        db.query_row("SELECT count(*) FROM screening_jobs", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}
