use super::*;
const TRACK: &str = r#"[{"NORAD_CAT_ID":"44714","INTLDES":"2019-074B","OBJECT_TYPE":"PAYLOAD","SATNAME":" STARLINK-1008 ","COUNTRY":"US","LAUNCH":"2019-11-11","SITE":"AFETR","DECAY":null,"PERIOD":"95.5","INCLINATION":"53.02","APOGEE":"553","PERIGEE":"538","RCSVALUE":"0","RCS_SIZE":"MEDIUM","CURRENT":"Y","COMMENT":" monitored ","COMMENTCODE":"ok","FILE":"42","LAUNCH_YEAR":"2019","LAUNCH_NUM":"74","LAUNCH_PIECE":"B"},{"NORAD_CAT_ID":"25544","SATNAME":"ISS"}]"#;
const ESA: &str = r#"{"data":[{"id":"d0","attributes":{"satno":null}},{"id":"d1","attributes":{"satno":44714,"cosparId":"2019-074B","name":" TEST ","objectClass":"Payload","mission":"telecom","mass":260,"shape":"box","width":1,"height":2,"depth":3,"diameter":4,"span":5,"xSectMax":6,"xSectMin":0,"xSectAvg":3,"firstEpoch":"2019-11-11","predDecayDate":"2028-11-11"}},{"id":"d2","attributes":{"satno":25544,"name":"ISS"}}]}"#;
const BOOK: &str = r#"[{"noradId":44714,"discosMsg":{"comspocDerivedMessage":{"adoptedMass":260,"adoptedSpan":8.86,"adoptedDiameter":1.4,"ballisticCoefficient":0.0611376,"hbrMeanMeters":1.138564,"hbrMedianMeters":1.516543,"hbrLoMeters":0.21851,"hbrHiMeters":2.0586174,"hbrEncap":4.493317,"crossSectionMedian":7.225354,"solarRadiationPressure":0.0361268,"shapeNumber":3}},"jMcDowellMsg":{"jcat":"S44714","launchTag":"tag","piece":"B","type":"P","payloadName":"TEST","launchDate":"2019","separationDate":"2020","decayDate":"2028","owner":"OWNER","state":"US","manufacturer":"M","bus":"B","mass":280,"dryMass":212,"length":7,"diameter":2,"span":8,"shape":"box","perigee":350,"apogee":600,"inclination":52.2,"orbitType":"LEO","motor":"motor","altNames":"alt"}},{"noradId":25544,"discosMsg":{"comspocDerivedMessage":{"adoptedMass":450000,"hbrMeanMeters":36.48893}}},{"noradId":99999,"discosMsg":null,"jMcDowellMsg":{"payloadName":"launch only"}},{"noradId":0}]"#;
fn fixture(dir: &Path, source: Source, body: &str) -> Result<PathBuf> {
    let p = dir.join(source.id()).join("2025-01-01");
    fs::create_dir_all(&p)?;
    let file = p.join("010000-123456789abc.json");
    fs::write(&file, body)?;
    Ok(file)
}
fn count(db: &Connection, table: &str) -> i64 {
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}
#[test]
fn legacy_satcat_replay_preserves_source_identifiers() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(Source::Satcat.schema())?;
    for (c, _) in crate::field_audit::input::TRACK_EXTRA {
        db.execute_batch(&format!("ALTER TABLE space_track_satcat DROP COLUMN {c}"))?;
    }
    let mut rows: Value = serde_json::from_str(TRACK)?;
    rows[0]["OBJECT_NAME"] = json!("independent");
    rows[0]["OBJECT_NUMBER"] = json!("044714");
    rows[0]["OBJECT_ID"] = json!("2019-074B");
    let file = fixture(d.path(), Source::Satcat, &rows.to_string())?;
    let (ms, _) = stage(&db, Source::Satcat, &file)?;
    publish(&db, Source::Satcat, ms, true)?;
    let tx = db.transaction()?;
    publish(&tx, Source::Satcat, ms, false)?;
    assert!(tx.query_row("SELECT sat_name='STARLINK-1008' AND object_name='independent' AND object_number='044714' AND object_id='2019-074B' FROM space_track_satcat WHERE norad_id=44714",[], |r|r.get::<_,bool>(0))?);
    tx.rollback()?;
    assert!(
        db.prepare("SELECT object_name FROM space_track_satcat")
            .is_err()
    );
    Ok(())
}
#[test]
fn compare_physics_and_replay() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut db = Connection::open_in_memory()?;
    for (s, body) in [
        (Source::Satcat, TRACK),
        (Source::Discos, ESA),
        (Source::Details, BOOK),
    ] {
        let path = fixture(d.path(), s, body)?;
        fs::write(path.with_file_name("000000-older.json"), "invalid")?;
    }
    let opts = Options::parse(&[])?;
    let r = execute(&mut db, &opts, d.path())?;
    let p = &r["sources"][Source::Details.id()];
    for (k, n) in [
        ("physics", 2),
        ("launchInfo", 2),
        ("withMass", 2),
        ("withHbr", 2),
        ("missingDerived", 1),
        ("skippedNoNorad", 1),
        ("withBallistic", 1),
    ] {
        assert_eq!(p[k], n)
    }
    let esa = &r["sources"][Source::Discos.id()];
    assert_eq!(esa["skippedNoNorad"], 0);
    assert_eq!(esa["unlinked"], 1);
    assert_eq!(esa["numbered"], 2);
    assert_eq!(esa["imported"], 3);
    assert_eq!(
        count(
            &db,
            "discos_objects WHERE discos_id='d0' AND norad_id IS NULL"
        ),
        1
    );
    assert_eq!(r["sources"][Source::Satcat.id()]["withOrbit"], 1);
    assert_eq!(execute(&mut db, &opts, d.path())?, r);
    for s in Source::ALL {
        for t in s.tables() {
            assert_eq!(
                count(&db, t),
                if matches!(*t, "sb_details" | "discos_objects") {
                    3
                } else {
                    2
                }
            )
        }
    }
    let fields=db.query_row("SELECT adopted_mass_kg,hbr_mean_m,hbr_median_m,hbr_lo_m,hbr_hi_m,hbr_encap_m,ballistic_coefficient,cross_section_median_m2 FROM object_physics WHERE norad_id=44714",[],|r|(0..8).map(|i|r.get::<_,f64>(i)).collect::<rusqlite::Result<Vec<_>>>())?;
    assert_eq!(
        fields,
        [
            260., 1.138564, 1.516543, 0.21851, 2.0586174, 4.493317, 0.0611376, 7.225354
        ]
    );
    let radii = db
        .prepare("SELECT norad_id,hbr_mean_m FROM object_physics WHERE hbr_mean_m IS NOT NULL")?
        .query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, f64>(1)?)))?
        .collect::<rusqlite::Result<std::collections::BTreeMap<_, _>>>()?;
    assert_eq!(radii.get(&44714), Some(&1.138564));
    assert!(!radii.contains_key(&99999));
    assert_eq!(
        count(
            &db,
            "object_launch_info WHERE norad_id=99999 AND payload_name='launch only'"
        ),
        1
    );
    assert_eq!(
        count(
            &db,
            "space_track_satcat WHERE rcs_value=0 AND country='US' AND launch_piece='B'"
        ),
        1
    );
    assert_eq!(
        count(
            &db,
            "discos_objects WHERE x_sect_min=0 AND mission='telecom'"
        ),
        1
    );
    let merged = spacesafety_catalogue::query::lookup(&db, None, 44714)?;
    let area = &merged["fields"]["cross_section_min_m2"];
    assert_eq!(area["value"], "0");
    assert_eq!(area["unit"], "m²");
    assert_eq!(area["evidence"][0]["path"], "attributes.xSectMin");
    assert_eq!(merged["fields"]["cross_section_avg_m2"]["value"], "3");
    fixture(d.path(), Source::Details, &BOOK.replace("44714", "44715"))?;
    execute(&mut db, &opts, d.path())?;
    assert_eq!(count(&db, "object_physics WHERE norad_id=44714"), 0);
    assert_eq!(count(&db, "object_physics WHERE norad_id=44715"), 1);
    Ok(())
}
#[test]
fn incomplete_discos_pages_cannot_replace_a_snapshot() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = Connection::open_in_memory()?;
    let o = Options::parse(&[])?;
    let path = fixture(dir.path(), Source::Discos, ESA)?;
    execute(&mut db, &o, dir.path())?;
    let mut page: Value = serde_json::from_str(ESA)?;
    page["links"] = json!({"next":"private"});
    fs::write(&path, page.to_string())?;
    assert!(execute(&mut db, &o, dir.path()).is_err());
    page["links"]["next"] = Value::Null;
    page["data"][1]["type"] = json!("launch");
    fs::write(&path, page.to_string())?;
    assert!(execute(&mut db, &o, dir.path()).is_err());
    for bad in [
        ESA.replace("44714", "null"),
        ESA.replace("d0", "d1"),
        ESA.replace("d0", ""),
        ESA.replace("\"satno\":null", "\"ocm\":{},\"satno\":null"),
    ] {
        fs::write(&path, bad)?;
        assert!(execute(&mut db, &o, dir.path()).is_err());
    }
    assert_eq!(count(&db, "discos_objects"), 3);
    assert_eq!(count(&db, "discos_objects WHERE norad_id IS NOT NULL"), 2);
    Ok(())
}

#[test]
fn preview_readonly_path_and_missing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("db");
    Connection::open(&file)?.execute_batch("CREATE TABLE sentinel(x)")?;
    let before = fs::read(&file)?;
    let mut db = Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let r = execute(&mut db, &Options::parse(&["--check".into()])?, dir.path())?;
    assert_eq!(r["sources"][Source::Details.id()]["status"], "missing");
    let path = fixture(dir.path(), Source::Satcat, TRACK)?;
    let opts = Options::parse(
        &[
            "--only",
            "space-track-satcat",
            "--path",
            path.to_str().unwrap(),
            "--check",
        ]
        .map(str::to_owned),
    )?;
    let r = execute(&mut db, &opts, Path::new("unavailable"))?;
    assert_eq!(r["sources"][Source::Satcat.id()]["imported"], 2);
    assert_eq!(fs::read(file)?, before);
    for flags in [
        ["--only", "ocm"],
        ["--path", "test.json"],
        ["--only", "discos-objects,discos-objects"],
        ["--check", "--check"],
    ] {
        assert!(Options::parse(&flags.map(str::to_owned)).is_err());
    }
    Ok(())
}
#[test]
fn reject_bad_capture_and_rollback_both_sources() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let d = dir.path();
    let mut db = Connection::open_in_memory()?;
    fixture(d, Source::Discos, ESA)?;
    let path = fixture(d, Source::Satcat, TRACK)?;
    let opts = Options::parse(&[])?;
    execute(&mut db, &opts, d)?;
    fixture(d, Source::Discos, &ESA.replace("telecom", "changed"))?;
    for bad in [
        "[]".into(),
        BOOK.into(),
        format!("{TRACK}[]"),
        TRACK.replace("53.02", "private"),
        TRACK.replace("25544", "44714"),
        TRACK.replace("ISS", &"x".repeat(2 * 1024 * 1024)),
        r#"[{"NORAD_CAT_ID":1,"SATNAME":"x"}]"#.into(),
    ] {
        fs::write(&path, bad)?;
        assert!(
            !execute(&mut db, &opts, d)
                .unwrap_err()
                .to_string()
                .contains("private")
        );
        assert_eq!(count(&db, "discos_objects WHERE mission='telecom'"), 1);
        assert_eq!(count(&db, "space_track_satcat"), 2);
    }
    fs::write(&path, TRACK)?;
    db.execute_batch("UPDATE space_track_satcat SET updated_at='2030-01-01T00:00:00Z'")?;
    assert!(
        execute(&mut db, &opts, d)
            .unwrap_err()
            .to_string()
            .contains("newer")
    );
    assert_eq!(count(&db, "discos_objects WHERE mission='telecom'"), 1);
    db.execute_batch("UPDATE space_track_satcat SET updated_at='2024-01-01'; CREATE TRIGGER fail BEFORE INSERT ON space_track_satcat BEGIN SELECT RAISE(ABORT,'stop'); END")?;
    assert!(execute(&mut db, &opts, d).is_err());
    assert_eq!(count(&db, "discos_objects WHERE mission='telecom'"), 1);
    assert_eq!(count(&db, "space_track_satcat"), 2);
    Ok(())
}
#[test]
#[ignore = "requires local database"]
fn local_physics() -> Result<()> {
    let db = crate::diagnostics::open(&Settings::load()?.database())?;
    if !db.table_exists(Some("main"), "object_physics")? {
        return Ok(());
    }
    let n = count(&db, "object_physics WHERE hbr_mean_m IS NOT NULL");
    if n == 0 {
        eprintln!("No HBR observations available");
        return Ok(());
    }
    assert!(n > 60000);
    let ratio: f64 = db.query_row(
        "SELECT max(hbr_mean_m)/max(0.000001,min(hbr_mean_m)) FROM object_physics",
        [],
        |r| r.get(0),
    )?;
    assert!(ratio > 1000.);
    if db.table_exists(Some("main"), "objects")? {
        let stale = count(
            &db,
            "objects o JOIN object_physics p ON p.norad_id=o.norad_id WHERE o.object_name LIKE 'STARLINK-%' AND ABS(o.hard_body_radius-8.83)<1e-6 AND ABS(p.hbr_mean_m-8.83)>0.5",
        );
        eprintln!("{stale} stored objects may still use span as radius");
    }
    Ok(())
}
