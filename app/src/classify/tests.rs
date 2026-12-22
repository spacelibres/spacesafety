use super::*;
fn fixture() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../public.sql"))?;
    db.execute_batch(include_str!("../space_track/satcat.sql"))?;
    db.execute_batch(include_str!("../discos.sql"))?;
    db.execute_batch(include_str!("../keeptrack/catalogue.sql"))?;
    db.execute_batch("CREATE TABLE object_launch_info(norad_id INTEGER PRIMARY KEY,payload_name,orbit_type,bus);
    CREATE TABLE satcat(norad_id INTEGER PRIMARY KEY,name,owner,perigee,apogee);
    INSERT INTO satcat VALUES(4,'Analyst Sat 4',NULL,300,400),(99,'not a supplement',NULL,NULL,NULL);
    INSERT INTO ct_satcat(norad,name,kind,perigee,apogee,center,orbit_type,decay) VALUES
    (1,'ONEWEB-1','PAY',500,520,'EA','ORB',NULL),(2,'A','DEB',400,NULL,'EA','ORB',NULL),
    (6,'C','R/B',400,500,'MO','ORB',NULL),(7,'D','DEB',110,120,'EA','ORB','2026-01-01');
    INSERT INTO space_track_satcat(norad_id,sat_name,object_type,apogee_km,updated_at) VALUES(1,'ONEWEB-1','PAYLOAD',500,''),(2,'A',NULL,700,'');
    INSERT INTO discos_objects(discos_id,norad_id,object_class,updated_at) VALUES('a',1,'Payload fragmentation debris',''),('b',2,'Payload',''),('c',2,'Rocket Body','');
    INSERT INTO keeptrack_object(norad_id,cospar_id,purpose,bus,fetched_at) VALUES(1,'x','Radar imaging','a',''),(0,'y','test','b','');
    INSERT INTO object_launch_info VALUES(3,'Z','GTO','b');
    INSERT INTO sl_index VALUES(1,'A'),(5,'STARLINK-5');")?;
    Ok(db)
}
#[test]
fn preview_and_publish() -> Result<()> {
    let mut db = fixture()?;
    db.execute_batch("PRAGMA query_only=ON")?;
    let report = classify(&mut db, false)?;
    assert_eq!(report["rows"], 7);
    assert_eq!(report["in_orbit_leo"], 1);
    assert_eq!(report["in_orbit_leo_classes"], json!({"DEBRIS":1}));
    assert_eq!(report["regimes"], json!({"HEO":1,"LEO":3,"UNKNOWN":3}));
    assert!(!db.table_exists(None, "object_classification")?);
    db.execute_batch("PRAGMA query_only=OFF")?;
    for _ in 0..2 {
        assert_eq!(classify(&mut db, true)?["rows"], 7);
        assert_eq!(db.query_row("SELECT count(*) FROM object_classification WHERE norad_id=1 AND operator='Eutelsat OneWeb' AND class_source='discos' AND class_detail='PAYLOAD FRAGMENT' AND purpose_group='earth-observation' AND bus='a'",[],|r|r.get::<_,i64>(0))?,1);
        assert_eq!(
            db.query_row(
                "SELECT object_class FROM object_classification WHERE norad_id=2",
                [],
                |r| r.get::<_, String>(0)
            )?,
            "DEBRIS"
        );
    }
    Ok(())
}
#[test]
fn atomic_replacement() -> Result<()> {
    let mut db = fixture()?;
    classify(&mut db, true)?;
    db.execute_batch("DELETE FROM sl_index")?;
    assert!(classify(&mut db, true).is_err());
    db.execute_batch("INSERT INTO sl_index VALUES(5,'new');CREATE TRIGGER fail BEFORE INSERT ON object_classification WHEN NEW.norad_id=3 BEGIN SELECT RAISE(ABORT,'stop');END;")?;
    assert!(classify(&mut db, true).is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM object_classification", [], |r| r
            .get::<_, i64>(0))?,
        7
    );
    Ok(())
}
#[test]
fn empty_is_not_a_snapshot() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../public.sql"))?;
    assert!(classify(&mut db, true).is_err());
    assert!(!db.table_exists(None, "object_classification")?);
    Ok(())
}
#[test]
#[ignore = "requires live public snapshots"]
fn local_counts() -> Result<()> {
    // Compare a public-only classification against public_index even on a mixed installation.
    let path = diagnostics::Settings::load()?.database();
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../public.sql"))?;
    db.execute(
        "ATTACH DATABASE ?1 AS observed",
        [format!("file:{}?mode=ro", path.display())],
    )?;
    db.execute_batch(
        "BEGIN;
        INSERT INTO ct_satcat SELECT * FROM observed.ct_satcat;
        INSERT INTO ct_gp(norad,name,epoch) SELECT norad,name,epoch FROM observed.ct_gp;
        INSERT INTO sl_index SELECT norad,name FROM observed.sl_index;
        COMMIT; DETACH DATABASE observed;",
    )?;
    let report = classify(&mut db, false)?;
    let (total,leo)=db.query_row("SELECT (SELECT count(*) FROM public_index),count(*) FROM ct_satcat WHERE center='EA' AND orbit_type='ORB' AND coalesce(decay,'')='' AND perigee>=0 AND apogee>=perigee AND apogee>0 AND apogee<2000",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?;
    assert_eq!(report["rows"], total);
    assert_eq!(report["in_orbit_leo"], leo);
    let mut counts=db.prepare("SELECT kind,count(*) FROM ct_satcat WHERE center='EA' AND orbit_type='ORB' AND coalesce(decay,'')='' AND perigee>=0 AND apogee>=perigee AND apogee>0 AND apogee<2000 GROUP BY kind")?;
    let mut expected = Counts::new();
    let mut rows = counts.query([])?;
    while let Some(r) = rows.next()? {
        let key = match r.get::<_, Option<String>>(0)?.as_deref() {
            Some("PAY") => "PAYLOAD",
            Some("R/B") => "ROCKET BODY",
            Some("DEB") => "DEBRIS",
            _ => "UNKNOWN",
        };
        *expected.entry(key.into()).or_default() += usize::try_from(r.get::<_, i64>(1)?)?;
    }
    assert_eq!(report["in_orbit_leo_classes"], json!(expected));
    eprintln!("{report}");
    Ok(())
}

#[test]
fn wide_scope_matches_ids_and_rolls_back_equal_count_substitution() -> Result<()> {
    let mut db = fixture()?;
    let wide = Connection::open_in_memory()?;
    wide.execute_batch("CREATE TABLE catalogue_wide(norad_id INTEGER PRIMARY KEY,name__spacebook,bus__spacebook,orbit_type__spacebook);INSERT INTO catalogue_wide VALUES(1,NULL,NULL,NULL),(999,'TEST','WIDE BUS','LEO')")?;
    assert_eq!(classify_inner(&mut db, false, Some(&wide))?["rows"], 2);
    assert!(!db.table_exists(None, "object_classification")?);
    assert_eq!(classify_inner(&mut db, true, Some(&wide))?["rows"], 2);
    assert_eq!(
        db.query_row(
            "SELECT bus FROM object_classification WHERE norad_id=999",
            [],
            |r| r.get::<_, String>(0)
        )?,
        "WIDE BUS"
    );
    db.execute_batch("CREATE TRIGGER wrong_id AFTER INSERT ON object_classification WHEN NEW.norad_id=999 BEGIN UPDATE object_classification SET norad_id=888 WHERE norad_id=999; END;")?;
    assert!(classify_inner(&mut db, true, Some(&wide)).is_err());
    assert_eq!(
        db.query_row("SELECT max(norad_id) FROM object_classification", [], |r| r
            .get::<_, i64>(0))?,
        999
    );
    Ok(())
}
