use super::*;
const SAMPLE: [(Feed, &str); 8] = [
    (
        Feed::Cdm,
        r#"[{"CDM_ID":"101","CREATED":"2025-01-01 00:00:00","TCA":"2025-01-02 01:05:00","PC":"0.02","MIN_RNG":"420","EMERGENCY_REPORTABLE":"Y","SAT_1_ID":"42","SAT_2_ID":"43","SAT_1_NAME":"PRIMARY","SAT_2_NAME":"SECOND","SAT1_OBJECT_TYPE":"PAYLOAD","SAT1_RCS":"MEDIUM","SAT_1_EXCL_VOL":"0.2","SAT2_OBJECT_TYPE":"DEBRIS","SAT2_RCS":"SMALL","SAT_2_EXCL_VOL":"0.1"},{"CDM_ID":"102","CREATED":"2025-01-01 00:00:00","TCA":"2025-01-02 01:05:00","PC":"null","MIN_RNG":"420","EMERGENCY_REPORTABLE":"Y","SAT_1_ID":"42","SAT_2_ID":"44","SAT_1_NAME":"PRIMARY","SAT_2_NAME":"SECOND","SAT1_OBJECT_TYPE":"PAYLOAD","SAT1_RCS":"MEDIUM","SAT_1_EXCL_VOL":"0.2","SAT2_OBJECT_TYPE":"DEBRIS","SAT2_RCS":"SMALL","SAT_2_EXCL_VOL":"0.1"}]"#,
    ),
    (
        Feed::Tip,
        r#"[{"NORAD_CAT_ID":"42","MSG_EPOCH":"2025-01-01 00:00:00","DECAY_EPOCH":"2025-01-02 01:05:00","WINDOW":"5","REV":"3","DIRECTION":"ascending","LAT":"-10","LON":"81","INCL":"53","HIGH_INTEREST":"Y","ID":"x"}]"#,
    ),
    (
        Feed::Decay,
        r#"[{"NORAD_CAT_ID":"43","MSG_EPOCH":"2025-01-01 00:00:00","DECAY_EPOCH":"2025-01-02 01:05:00","OBJECT_NAME":"DECAY","INTLDES":"A","COUNTRY":"US","SOURCE":"s","MSG_TYPE":"Historical","RCS_SIZE":"B"}]"#,
    ),
    (
        Feed::Frag,
        r#"{"data":[{"id":"a","type":"fragmentation","attributes":{"epoch":"2021-01-02","comment":"one","eventType":"Explosion","latitude":4.5,"longitude":3.1,"altitude":390},"relationships":{"objects":{"links":{"related":"/api/fragmentations/a/objects"}}}},{"id":"b","attributes":{"epoch":"2021-02-02","comment":"unknown"}}]}"#,
    ),
    (
        Feed::Boxscore,
        r#"[{"COUNTRY":"USA","SPADOC_CD":"US","ORBITAL_PAYLOAD_COUNT":"5","ORBITAL_ROCKET_BODY_COUNT":"2","ORBITAL_DEBRIS_COUNT":"1","ORBITAL_TOTAL_COUNT":"8","DECAYED_PAYLOAD_COUNT":"2","DECAYED_ROCKET_BODY_COUNT":"1","DECAYED_DEBRIS_COUNT":"1","DECAYED_TOTAL_COUNT":"4","COUNTRY_TOTAL":"12"}]"#,
    ),
    (
        Feed::Site,
        r#"[{"SITE_CODE":"TEST","LAUNCH_SITE":"sample"}]"#,
    ),
    (
        Feed::Eop,
        r#"BEGIN OBSERVED
2025 01 01 60676 0.1 0.2 0.3 -0.4 0.5 0.6 0.7 0.8 37
END OBSERVED
"#,
    ),
    (
        Feed::Weather,
        r#"BEGIN OBSERVED
2025 01 01 1512 12 10 10 20 20 10 10 20 20 120 4 4 7 7 4 4 7 7 6 0.2 2 31 123.4 0 111.1 112.2 113.3 114.4 115.5
END OBSERVED
"#,
    ),
];
fn write(root: &Path, feed: Feed, body: &str) -> Result<PathBuf> {
    let dir = root.join(feed.id()).join("2025-01-01");
    fs::create_dir_all(&dir)?;
    let path = dir.join(if feed.kvn() {
        "010000-test.kvn"
    } else {
        "010000-test.json"
    });
    fs::write(&path, body)?;
    Ok(path)
}
fn fixture(root: &Path) -> Result<Options> {
    for (f, body) in SAMPLE {
        write(root, f, body)?;
    }
    Ok(Options {
        root: Some(root.to_owned()),
        ..Default::default()
    })
}
fn db() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE space_track_satcat(norad_id INTEGER PRIMARY KEY);INSERT INTO space_track_satcat VALUES(42),(43);
    CREATE TABLE ct_satcat(norad INTEGER PRIMARY KEY);INSERT INTO ct_satcat VALUES(43)")?;
    Ok(db)
}
fn count(db: &Connection, expr: &str) -> i64 {
    db.query_row(&format!("SELECT count(*) FROM {expr}"), [], |r| r.get(0))
        .unwrap()
}
#[test]
fn feeds_and_both_objects() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let wide = dir.path().join("wide.sqlite");
    Connection::open(&wide)?.execute_batch("CREATE TABLE catalogue_wide(norad_id INTEGER PRIMARY KEY);INSERT INTO catalogue_wide VALUES(42),(43),(44)")?;
    let mut db = db()?;
    let mut opts = fixture(dir.path())?;
    opts.check = true;
    let r = execute(&mut db, &opts, Some(&wide))?;
    assert!(!db.table_exists(Some("main"), "space_track_cdm_public")?);
    let c = &r["feeds"]["cdm"]["summary"];
    assert_eq!(
        c["catalogues"]["spacetrack"],
        json!({"sat1":2,"sat2":1,"both":1})
    );
    assert_eq!(c["catalogues"]["wide"]["both"], 2);
    assert_eq!(c["catalogues"]["celestrak"]["sat1"], 0);
    assert_eq!(c["quality"]["missing_pc"], 1);
    opts.check = false;
    let r = execute(&mut db, &opts, Some(&wide))?;
    assert_eq!(execute(&mut db, &opts, Some(&wide))?, r);
    for (f, _) in SAMPLE {
        assert_eq!(
            count(&db, f.table()),
            if matches!(f, Feed::Cdm | Feed::Frag) {
                2
            } else {
                1
            }
        )
    }
    assert_eq!(
        count(
            &db,
            "space_track_cdm_public WHERE pc IS NULL AND min_range_km=0.42 AND created='2025-01-01T00:00:00.000Z'"
        ),
        1
    );
    assert_eq!(
        count(
            &db,
            "discos_fragmentation WHERE latitude_deg IS NULL AND longitude_deg IS NULL"
        ),
        1
    );
    assert_eq!(
        count(&db, "space_track_tip WHERE high_interest=1 AND lon_deg=81"),
        1
    );
    assert_eq!(
        count(&db, "earth_orientation WHERE mjd=60676 AND lod_s=-0.4"),
        1
    );
    assert_eq!(
        count(
            &db,
            "space_weather WHERE kp_json='[10,10,20,20,10,10,20,20]' AND day='2025-01-01' AND f107_obs=123.4"
        ),
        1
    );
    assert!(!db.table_exists(None, "environment_snapshot")?);
    assert!(!db.table_exists(None, "data_sources")?);
    let mut audit = Options::parse(&["--audit".into()])?;
    audit.root = Some(dir.path().join("no-archives"));
    let r = execute(&mut db, &audit, Some(&wide))?;
    assert_eq!(r["audit"]["passed"], true);
    db.execute_batch(
        "DELETE FROM space_track_decay;UPDATE space_track_cdm_public SET pc=0 WHERE pc IS NULL",
    )?;
    let r = execute(&mut db, &audit, Some(&wide))?;
    assert_eq!(r["audit"]["failed"], json!(["cdm_probability", "decay"]));
    Ok(())
}
#[test]
fn timestamps_flags_and_readonly_files() -> Result<()> {
    for bad in [
        ["--only", "ocm"],
        ["--date", "2025-02-29"],
        ["--check", "--report"],
        ["--check", "--audit"],
        ["--only", "other"],
    ] {
        assert!(Options::parse(&bad.map(str::to_string)).is_err())
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("test.sqlite");
    Connection::open(&path)?.execute_batch("CREATE TABLE marker(x)")?;
    let before = fs::read(&path)?;
    let mut db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut o = fixture(dir.path())?;
    o.check = true;
    let p = write(dir.path(), Feed::Cdm, "invalid")?;
    fs::write(
        p.with_file_name("020000-new.json"),
        SAMPLE[0].1.replace("0.02", "0"),
    )?;
    let r = execute(&mut db, &o, None)?;
    assert_eq!(r["feeds"]["cdm"]["summary"]["quality"]["zero_pc"], 1);
    o.date = Some("2025-01-02".into());
    assert_eq!(
        execute(&mut db, &o, None)?["feeds"]["tip"]["status"],
        "missing"
    );
    assert_eq!(before, fs::read(path)?);
    Ok(())
}
#[test]
fn malformed_and_failed_publication_roll_back() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let o = fixture(root)?;
    let mut db = db()?;
    for (f, bad) in [
        (Feed::Cdm, SAMPLE[0].1.replace("0.02", "1.1")),
        (Feed::Eop, SAMPLE[6].1.replace("60676", "60000")),
        (Feed::Weather, SAMPLE[7].1.replace("115.5", "")),
        (Feed::Weather, SAMPLE[7].1.replace("END OBSERVED", "")),
        (
            Feed::Frag,
            r#"{"data":[],"links":{"next":"forbidden"}}"#.to_owned(),
        ),
    ] {
        write(root, f, &bad)?;
        assert!(execute(&mut db, &o, None).is_err());
        assert!(!db.table_exists(Some("main"), "space_track_cdm_public")?);
        fixture(root)?;
    }
    execute(&mut db, &o, None)?;
    db.execute_batch(
        "CREATE TRIGGER stop BEFORE UPDATE ON space_weather BEGIN SELECT RAISE(ABORT,'stop'); END",
    )?;
    write(root, Feed::Cdm, &SAMPLE[0].1.replace("0.02", "0.03"))?;
    write(root, Feed::Weather, &SAMPLE[7].1.replace("123.4", "128.4"))?;
    assert!(execute(&mut db, &o, None).is_err());
    assert_eq!(count(&db, "space_track_cdm_public WHERE pc=0.02"), 1);
    Ok(())
}
#[test]
fn preserve_precedence_and_observations() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let o = fixture(root)?;
    let mut db = db()?;
    execute(&mut db, &o, None)?;
    db.execute_batch("UPDATE event_archive_clock SET captured_ms=captured_ms+1 WHERE source='space-track-cdm-public';
        CREATE TABLE environment_snapshot(source TEXT);INSERT INTO environment_snapshot VALUES('CelesTrak SW CSV')")?;
    write(root, Feed::Cdm, &SAMPLE[0].1.replace("0.02", "0.09"))?;
    write(
        root,
        Feed::Decay,
        &SAMPLE[2]
            .1
            .replace("Historical", "Prediction")
            .replace("DECAY\"", "changed\""),
    )?;
    write(
        root,
        Feed::Weather,
        &(SAMPLE[7].1.replace("123.4", "99") + "BEGIN PREDICTED\ninvalid\nEND PREDICTED\n"),
    )?;
    let r = execute(&mut db, &o, None)?;
    assert_eq!(r["feeds"]["cdm"]["policy"], "fill_gaps");
    assert_eq!(count(&db, "space_track_cdm_public WHERE pc=0.02"), 1);
    assert_eq!(
        count(&db, "space_track_decay WHERE msg_type='Historical'"),
        1
    );
    assert_eq!(count(&db, "space_weather WHERE f107_obs=123.4"), 1);
    Ok(())
}

#[test]
fn explicit_new_db_and_late_failure() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("new.sqlite");
    let mut args = [
        "--db",
        file.to_str().unwrap(),
        "--archive-root",
        dir.path().to_str().unwrap(),
        "--only",
        "decay",
    ]
    .map(str::to_owned)
    .to_vec();
    assert_eq!(run(&args)?["feeds"]["decay"]["status"], "missing");
    assert!(!file.exists());
    write(dir.path(), Feed::Decay, "[]")?;
    assert!(run(&args).is_err());
    assert!(!file.exists());
    write(dir.path(), Feed::Decay, SAMPLE[2].1)?;
    args.push("--check".to_owned());
    run(&args)?;
    assert!(!file.exists());
    args.pop();
    run(&args)?;
    assert_eq!(count(&Connection::open(file)?, "space_track_decay"), 1);
    Ok(())
}
