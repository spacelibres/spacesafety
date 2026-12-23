use super::*;
use std::fs;
const CSV: &str = r#"NORAD Id,Space-Track Name,Intl Desig,COMSPOC Adopted Mass (kg),COMSPOC HBR Mean (m),COMSPOC Cross Section Median (m^2),COMSPOC Adopted Span (m),COMSPOC Adopted Diameter (m),COMSPOC Ballistic Coefficient,GCAT Manufacturer,GCAT Bus,GCAT OrbitType,GCAT Inclination (°),GCAT DecayDate,GCAT DryMass (kg),GCAT Length (m)
44714,"TEST, ""model""",2019-074B,260,1.138564,7.225354,8.86,1.4,0.0611376,Factory,B,LEO,53.0200001,,215,7
25544,UNKNOWN,,5,5,5,10,2,20,Other,X,LEO,51.2,2028,3,4
777,BOOK,,0,2.1,3,4,5,0.02,,Y,LEO,0,,1,2"#;
fn fixture(root: &Path) -> Result<Connection> {
    for (source, file, body) in [
        (
            "space-track-satcat",
            "data.json",
            r#"[{"NORAD_CAT_ID":"44714","INTLDES":"2019-074B","OBJECT_TYPE":"PAYLOAD","SATNAME":" STARLINK-1008 ","COUNTRY":"US","LAUNCH":"2019-11-11","SITE":"AFETR","DECAY":null,"PERIOD":"95.5","INCLINATION":"53.02","APOGEE":"553","PERIGEE":"538","RCSVALUE":"0","RCS_SIZE":"MEDIUM","CURRENT":"Y","COMMENT":" monitored ","COMMENTCODE":"ok","FILE":"42","LAUNCH_YEAR":"2019","LAUNCH_NUM":"74","LAUNCH_PIECE":"B"},{"NORAD_CAT_ID":"25544","SATNAME":"ISS","OBJECT_TYPE":"DEBRIS"},{"NORAD_CAT_ID":"112","SATNAME":"TRACK"}]"#,
        ),
        (
            "discos-objects",
            "data.json",
            r#"{"data":[{"id":"d0","attributes":{"satno":null}},{"id":"d1","attributes":{"satno":44714,"cosparId":"2019-074B","name":" TEST ","objectClass":"Payload","mission":"telecom","mass":260,"shape":"box","width":1,"height":2,"depth":3,"diameter":4,"span":5,"xSectMax":6,"xSectMin":0,"xSectAvg":3,"firstEpoch":"2019-11-11","predDecayDate":"2028-11-11"}},{"id":"d2","attributes":{"satno":25544,"name":"ISS"}},{"id":"d3","attributes":{"satno":113,"name":"ESA"}}]}"#,
        ),
        ("spacebook-satcat-details-csv", "data.csv", CSV),
    ] {
        let dir = root.join(source).join("2025");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join(file), body)?;
    }
    let db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../keeptrack/catalogue.sql"))?;
    db.execute_batch(include_str!("../master/fixtures.sql"))?;
    db.execute_batch("INSERT INTO satcat(norad_id,name,owner,launch_date,apogee,updated_at) VALUES (80001,'80001 - Analyst Sat','ZZ','2020-03-02T00:00:00Z',400,''),(200,'Other','US',NULL,500,'');
INSERT INTO keeptrack_object(norad_id,cospar_id,name,country,diameter_m,launch_mass_kg,length_m,span_m,fetched_at) VALUES(44714,'A','KT','US',2.1,100,1,10,''),(25544,'B','Deb','US',2.3,100,5,10,''),(775,'C','ONLY','GB',4,13,4,7,'');")?;
    Ok(db)
}
fn name(path: &Path) -> Result<String> {
    Ok(Connection::open(path)?.query_row(
        "SELECT name__chosen FROM catalogue_wide WHERE norad_id=44714",
        [],
        |r| r.get(0),
    )?)
}

#[test]
fn five_sources_filters_stats_and_preview() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut db = fixture(root)?;
    let path = root.join("wide.sqlite");
    let stats = root.join("wide-stats.json");
    let run = |db: &mut Connection, check| build(db, root, &path, Input::Archive, check);
    let preview = run(&mut db, true)?;
    assert!(!path.exists() && !stats.exists());
    let r = run(&mut db, false)?;
    assert_eq!(r["objects"], 7);
    assert_eq!(r["columns"], 157);
    assert_eq!(
        r["sources"],
        json!({"spacetrack":3,"spacebook":3,"discos":3,"keeptrack":3,"sbsup":1})
    );
    assert_eq!(r["fields"]["inclination_deg"], json!({"both":1,"diff":0}));
    assert_eq!(r["fields"], preview["fields"]);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&stats)?)?["fields"],
        r["fields"]
    );
    let out = Connection::open(&path)?;
    for cond in [
        "norad_id=44714 AND mass_kg__chosen='discos' AND diameter_m__chosen='keeptrack' AND mass_kg__keeptrack=100 AND name__spacebook='TEST, \"model\"'",
        "norad_id=25544 AND mass_kg__spacebook IS NULL AND hard_body_radius_m__spacebook IS NULL AND span_m__keeptrack IS NULL AND diameter_m__keeptrack=2.3 AND bus__spacebook='X'",
        "norad_id=80001 AND launch_date__sbsup='2020-03-02' AND name__chosen='sbsup'",
        "norad_id=775 AND name__chosen='keeptrack'",
        "norad_id=777 AND mass_kg__chosen IS NULL AND inclination_deg__spacebook IS NULL",
    ] {
        assert!(
            out.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM catalogue_wide WHERE {cond})"),
                [],
                |r| r.get::<_, bool>(0)
            )?,
            "{cond}"
        )
    }
    let before = fs::read(&path)?;
    run(&mut db, true)?;
    assert_eq!(before, fs::read(&path)?);
    Ok(())
}

#[test]
fn legacy_and_explicit_preferences_survive_gaps() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut db = fixture(root)?;
    let path = root.join("wide.sqlite");
    let run = |db: &mut Connection| build(db, root, &path, Input::Archive, false);
    run(&mut db)?;
    let out = Connection::open(&path)?;
    // The legacy writer never installed preference triggers or metadata tables.
    for key in FIELDS {
        out.execute_batch(&format!("DROP TRIGGER wide_pick_{key}"))?;
    }
    out.execute_batch("DROP TABLE wide_override; DROP TABLE wide_build_info; UPDATE catalogue_wide SET name__chosen='spacebook' WHERE norad_id=44714")?;
    drop(out);
    assert_eq!(run(&mut db)?["restored"], 1);
    assert_eq!(name(&path)?, "spacebook");
    let csv = root.join("spacebook-satcat-details-csv/2025/data.csv");
    fs::write(&csv, CSV.replace("\"TEST, \"\"model\"\"\"", ""))?;
    run(&mut db)?;
    assert_eq!(name(&path)?, "spacetrack");
    fs::write(&csv, CSV)?;
    run(&mut db)?;
    assert_eq!(name(&path)?, "spacebook");
    let out = Connection::open(&path)?;
    out.execute_batch("UPDATE catalogue_wide SET name__chosen=NULL WHERE norad_id=44714")?;
    assert_eq!(run(&mut db)?["restored"], 0);
    assert_eq!(name(&path)?, "spacetrack");
    out.execute_batch("UPDATE catalogue_wide SET name__chosen='spacetrack' WHERE norad_id=44714")?;
    assert_eq!(run(&mut db)?["restored"], 1);
    Ok(())
}
#[test]
fn failed_rebuild_keeps_data_and_stats() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut db = fixture(root)?;
    let path = root.join("wide.sqlite");
    build(&mut db, root, &path, Input::Archive, false)?;
    let before = fs::read(root.join("wide-stats.json"))?;
    assert!(build(&mut db, root, &path, Input::Local, false).is_err());
    let out = Connection::open(&path)?;
    out.execute_batch("CREATE TRIGGER fail BEFORE INSERT ON catalogue_wide BEGIN SELECT RAISE(ABORT,'stop'); END;")?;
    assert!(build(&mut db, root, &path, Input::Archive, false).is_err());
    assert_eq!(name(&path)?, "spacetrack");
    out.execute_batch("DROP TRIGGER fail")?;
    db.execute_batch("DELETE FROM keeptrack_object WHERE norad_id=775")?;
    assert!(build(&mut db, root, &path, Input::Archive, false).is_err());
    db.execute_batch("DELETE FROM keeptrack_object")?;
    assert!(build(&mut db, root, &path, Input::Archive, false).is_err());
    fs::write(
        root.join("spacebook-satcat-details-csv/2025/data.csv"),
        "NORAD Id,NORAD Id\n1,2",
    )?;
    assert!(build(&mut db, root, &path, Input::Archive, false).is_err());
    assert_eq!(name(&path)?, "spacetrack");
    assert_eq!(before, fs::read(root.join("wide-stats.json"))?);
    Ok(())
}
#[test]
fn local_unions_details_without_archives() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(crate::spacebook::SCHEMA)?;
    db.execute_batch(include_str!("../sources_load/details.sql"))?;
    db.execute_batch("INSERT INTO sb_catalogue VALUES(5,'A','2026');INSERT INTO object_physics(norad_id,adopted_mass_kg,updated_at) VALUES(5,12,'');INSERT INTO object_launch_info(norad_id,bus,updated_at) VALUES(5,'B',''),(7,'C','')")?;
    let path = root.join("local.sqlite");
    assert!(build(&mut db, root, &path, Input::Archive, false).is_err());
    assert!(!path.exists());
    assert_eq!(
        build(&mut db, root, &path, Input::Local, false)?["objects"],
        2
    );
    let out = Connection::open(path)?;
    assert_eq!(out.query_row("SELECT count(*) FROM catalogue_wide WHERE cospar_id__spacebook='A' AND mass_kg__spacebook=12 AND decay_date__spacebook='2026' AND bus__spacebook='B'",[],|r|r.get::<_,i64>(0))?,1);
    Ok(())
}

#[test]
fn projected_requires_satcat_and_preserves_source_boundaries() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let mut db = fixture(root)?;
    let path = root.join("projected.sqlite");
    db.execute_batch(include_str!("../space_track/satcat.sql"))?;
    assert!(build(&mut db, root, &path, Input::Projected, false).is_err());
    assert!(!path.exists());
    db.execute_batch(
        "INSERT INTO space_track_satcat(norad_id,sat_name,updated_at) VALUES(112,'Projected','')",
    )?;
    let report = build(&mut db, root, &path, Input::Projected, false)?;
    assert_eq!(report["sources"]["spacetrack"], 1);
    assert_eq!(report["missing_sources"], json!(["discos"]));
    assert_eq!(report["input"], "projected");
    for mode in [Input::Archive, Input::Local] {
        assert!(build(&mut db, root, &path, mode, false).is_err());
    }
    let out = Connection::open(&path)?;
    out.execute_batch("UPDATE catalogue_wide SET name__chosen='keeptrack' WHERE norad_id=44714")?;
    assert_eq!(
        build(&mut db, root, &path, Input::Projected, false)?["restored"],
        1
    );
    assert_eq!(name(&path)?, "keeptrack");
    db.execute_batch("DELETE FROM keeptrack_object")?;
    assert!(build(&mut db, root, &path, Input::Projected, false).is_err());
    assert_eq!(name(&path)?, "keeptrack");
    Ok(())
}
