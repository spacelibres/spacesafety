//! Real CLI with all network endpoints disabled and an isolated catalogue.
use rusqlite::Connection;
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn daily_refresh_recovers_without_redownloading() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let path = dir.join("base.sqlite");
    let wide = dir.join("wide.sqlite");
    let db = Connection::open(&path)?;
    db.execute_batch(include_str!("../src/ledger.sql"))?;
    let run = |args: &[&str], ok: bool| -> Value {
        let reply = Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .current_dir(dir)
            .env_remove("SPACE_SAFETY_BASE_DB")
            .env_remove("SPACE_SAFETY_DATA_DIR")
            .env_remove("SPACE_SAFETY_KEEPTRACK_KEY")
            .env_remove("SPACE_SAFETY_SPACETRACK_USER")
            .env_remove("SPACE_SAFETY_DISCOS_TOKEN")
            .env("SPACE_SAFETY_DB", &path)
            .env("SPACE_SAFETY_WIDE_DB", &wide)
            .env("SPACE_SAFETY_QUOTA_DIR", dir)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            reply.status.success(),
            ok,
            "{:?} {} {}",
            args,
            String::from_utf8_lossy(&reply.stdout),
            String::from_utf8_lossy(&reply.stderr)
        );
        serde_json::from_slice(&reply.stdout).unwrap()
    };
    let plan = run(&["data-schedule", "--archive", "--status"], true);
    let mut ids = vec![];
    for row in plan["archive"]["rows"].as_array().unwrap() {
        ids.push(row["sync_id"].as_str().unwrap())
    }
    for row in plan["additional"].as_object().unwrap().values() {
        ids.push(row["id"].as_str().unwrap())
    }
    assert_eq!(ids.len(), 32);
    for id in ids {
        db.execute("INSERT INTO data_sources(id,label,kind,format,created_at,updated_at,enabled) VALUES(?,'test','test','json','','',0)",[id])?;
    }
    let bytes = fs::read(&path)?;
    let plan = run(&["daily-refresh", "--force", "--dry-run"], true);
    assert!(
        plan["archive"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["state"] == "disabled")
    );
    assert!(
        plan["additional"]
            .as_object()
            .unwrap()
            .values()
            .all(|v| v["state"] == "disabled")
    );
    assert_eq!(bytes, fs::read(&path)?);
    assert!(!wide.exists() && !dir.join("data").exists());
    let write = |source: &str, name: &str, content: &str| -> std::io::Result<()> {
        let folder = dir.join("data/archive").join(source).join("2025-01-02");
        fs::create_dir_all(&folder)?;
        fs::write(folder.join(name), content)
    };
    write(
        "space-track-satcat",
        "a.json",
        r#"[{"NORAD_CAT_ID":"25544","SATNAME":"ISS","OBJECT_TYPE":"PAYLOAD"}]"#,
    )?;
    write(
        "discos-objects",
        "a.json",
        r#"{"data":[{"id":"obj","attributes":{"satno":42,"name":"OBJ","objectClass":"Payload"}}]}"#,
    )?;
    write(
        "discos-fragmentations",
        "a.json",
        r#"{"data":[{"id":"f","type":"fragmentation","attributes":{"epoch":"1979-12-15","eventType":"Collision"}}]}"#,
    )?;
    let failed = run(&["daily-refresh", "--force"], false);
    assert_eq!(failed["pipeline"]["steps"]["wide"], "failed", "{failed}");
    assert_eq!(failed["pipeline"]["steps"]["classify"], "blocked");
    assert_eq!(failed["after"]["discos_fragmentation"], 1, "{failed}");
    assert!(!wide.exists());
    write(
        "spacebook-satcat-details-csv",
        "a.csv",
        "NORAD Id,Space-Track Name,GCAT Bus\n777,BOOK,TEST\n",
    )?;
    let good = run(&["daily-refresh"], true);
    assert_eq!(good["after"]["object_classification"], 3, "{good}");
    assert_eq!(good["after"]["catalogue_wide"], 3);
    assert!(good["pipeline"]["steps"]["load"].is_null());
    let skipped = run(&["data-schedule", "--archive", "--once"], true);
    assert_eq!(skipped["pipeline"]["steps"], serde_json::json!({}));
    assert_eq!(
        db.query_row("SELECT count(*) FROM source_fetches", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    db.execute(
        "UPDATE object_classification SET norad_id=99 WHERE norad_id=42",
        [],
    )?;
    let bad = run(&["daily-refresh"], false);
    assert_eq!(bad["aligned"], false);
    Ok(())
}
