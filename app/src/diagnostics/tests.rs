use super::*;
fn utc() -> i64 {
    crate::utc::timestamp("2026-12-22T12:00:00Z").unwrap().1
}
#[test]
fn confirmations_and_changes_have_different_clocks() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../ledger.sql"))?;
    db.execute_batch(include_str!("../public.sql"))?;
    db.execute_batch("INSERT INTO data_sources(id,label,kind,format,enabled,created_at,updated_at) VALUES('inactive','','','',0,'',''),('never','','','',1,'','');
        INSERT INTO source_fetches(id,source_id,started_at,finished_at,status,error,seq) VALUES
        ('timeout','public-socrates','2026-12-22 11:00:00','2026-12-22 11:06:00','failed','timeout: global',8),
        ('a','public-gp','2026-12-20 09:00:00','2026-12-20 09:01:00','ok',NULL,1),
        ('b','public-gp','2026-12-22 11:00:00','2026-12-22 11:01:00','unchanged',NULL,2),
        ('c','public-gp','2026-12-22 11:00:00','2026-12-22 11:01:00','ok','do not expose',3),
        ('d','public-solar','2026-12-22 11:50:00',NULL,'running',NULL,4),
        ('e','space-track-cdm-public','2026-12-22 08:00:00','2026-12-22 08:55:00','ok',NULL,5),
        ('f','future','2026-12-23 12:00:00','2026-12-23 12:00:01','ok',NULL,6),
        ('g','public-manifest','2026-12-22 11:59:00','2026-12-22 11:59:01','failed',NULL,7);
        INSERT INTO public_sync(feed,checked,received) VALUES('satcat',1,1);")?;
    let report = health::endpoints(&db, utc())?;
    let endpoints = report["endpoints"].as_array().unwrap();
    let get = |id: &str| endpoints.iter().find(|e| e["id"] == id).unwrap();
    assert_eq!(get("public-gp")["lastUpdate"], "2026-12-20T09:01:00.000Z");
    assert_eq!(
        get("public-gp")["lastConfirmed"],
        "2026-12-22T11:01:00.000Z"
    );
    assert_eq!(get("public-gp")["issues"], json!(["error"]));
    assert_eq!(get("public-socrates")["failureReason"], "timeout_global");
    assert!(get("public-gp")["failureReason"].is_null());
    assert!(!report.to_string().contains("do not expose"));
    assert_eq!(get("inactive")["issues"], json!([]));
    assert_eq!(get("never")["issues"], json!(["no_attempt", "unconfirmed"]));
    assert_eq!(
        get("public-solar")["issues"],
        json!(["long_running", "unconfirmed"])
    );
    assert_eq!(get("space-track-cdm-public")["issues"], json!(["stale"]));
    assert_eq!(get("future")["issues"], json!(["future_time"]));
    assert_eq!(get("public-satcat")["status"], "snapshot_only");
    assert_eq!(
        get("public-manifest")["issues"],
        json!(["failed", "unconfirmed"])
    );
    Ok(())
}

#[test]
fn inventory_counts_distinct_days_and_real_tuples() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE space_weather(day TEXT);
        INSERT INTO space_weather VALUES ('2026-12-18'),('2026-12-18'),('2026-12-21'),(NULL),('');
        CREATE TABLE earth_orientation(mjd INTEGER);INSERT INTO earth_orientation VALUES(40587),(40588);
        CREATE TABLE keeptrack_launch_stat(kind,key1,key2,fetched_at);
        INSERT INTO keeptrack_launch_stat VALUES('a|b','c',NULL,'2026-12-22'),('a','b|c',NULL,'2026-12-22');
        CREATE TABLE ct_satcat(norad INTEGER PRIMARY KEY);INSERT INTO ct_satcat VALUES(5);
        CREATE TABLE space_track_tip(norad_id,msg_epoch,decay_epoch);
        INSERT INTO space_track_tip VALUES(5,'1','2026-12-23'),(5,'1','2026-12-22'),(7,'2','2026-12-23');
        CREATE TABLE launch_site(site_code,name);
        INSERT INTO launch_site VALUES('A1','Example');
        CREATE TABLE space_track_boxscore(country);")?;
    let v = inventory::report(&db, utc(), None)?;
    let rows = v["domains"].as_array().unwrap();
    assert_eq!(rows.len(), 11);
    let aux = v["emptyStates"].as_array().unwrap();
    assert_eq!(aux.len(), 11);
    assert_eq!(
        aux.iter().find(|r| r["table"] == "launch_site").unwrap()["rows"],
        1
    );
    let get = |id: &str| rows.iter().find(|e| e["id"] == id).unwrap();
    let sw = get("space-weather");
    assert_eq!(sw["gaps"], 2);
    assert_eq!(sw["firstGapRanges"], json!([["2026-12-19", "2026-12-20"]]));
    assert_eq!(sw["nullTimes"], 2);
    assert_eq!(sw["duplicateKeys"], 1);
    assert_eq!(get("eop")["timeFirst"], "1970-01-01");
    assert_eq!(get("eop")["gaps"], 0);
    assert_eq!(get("keeptrack-launch-stat")["keys"], 2);
    assert_eq!(get("tip")["duplicateKeys"], 0);
    assert_eq!(get("tip")["keys"], 3);
    assert_eq!(get("tip")["joinCoverage"], "1/2");
    assert_eq!(get("tip")["freshnessDays"], -1);
    assert_eq!(get("boxscore")["rows"], 0);
    assert!(get("decay")["rows"].is_null());
    assert!(inventory::report(&db, utc(), Some("x; DROP TABLE ct_satcat")).is_err());
    assert_eq!(
        inventory::report(&db, utc(), Some("earth_orientation"))?["failed"],
        false
    );
    Ok(())
}

#[test]
fn readonly_and_quota_utc_rollover() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "ss-health-{}",
        store::uuid(&Connection::open_in_memory()?)?
    ));
    let path = dir.join("space-track-budget.sqlite");
    assert!(open(&path).is_err());
    assert_eq!(
        budget::summary(&dir, "2026-12-22T12", 60, 1500)?["recorded"],
        false
    );
    assert!(!dir.exists());
    fs::create_dir(&dir)?;
    fs::write(
        dir.join("space-track-budget.json"),
        r#"{"hour":"2026-12-22T12","day":"2026-12-22","hourCount":4,"dayCount":8}"#,
    )?;
    assert_eq!(
        budget::summary(&dir, "2026-12-22T12", 60, 1500)?["hourCount"],
        4
    );
    Connection::open(&path)?.execute_batch(
        "CREATE TABLE budget(id INTEGER PRIMARY KEY,hour,day,hourCount,dayCount);
        INSERT INTO budget VALUES(1,'2026-12-22T12','2026-12-22',60,122);",
    )?;
    let original = fs::read(&path)?;
    assert!(open(&path)?.execute("DELETE FROM budget", []).is_err());
    assert_eq!(
        budget::summary(&dir, "2026-12-22T12", 60, 1500)?["exhausted"],
        true
    );
    let next = budget::summary(&dir, "2026-12-22T13", 60, 1500)?;
    assert_eq!(next["hourCount"], 0);
    assert_eq!(next["dayCount"], 122);
    assert_eq!(
        budget::summary(&dir, "2026-12-23T00", 60, 1500)?["dayCount"],
        0
    );
    assert_eq!(fs::read(&path)?, original);
    Connection::open(&path)?.execute("UPDATE budget SET dayCount=-1", [])?;
    assert!(budget::summary(&dir, "2026-12-22T13", 60, 1500).is_err());
    fs::remove_dir_all(dir)?;
    Ok(())
}
