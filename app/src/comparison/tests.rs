use super::*;
use rusqlite::types::ValueRef;
#[test]
fn normalized_evidence_and_tolerances() {
    let value = |i: usize, s: &str| FIELDS[i].1.parse(i, ValueRef::Text(s.as_bytes()));
    for (i, a, b) in [
        (0, "  STARLINK-123", "Starlink_123"),
        (2, "R/B", "Rocket Body"),
        (5, "2024 Feb 9", "2024-02-09T00:00:00Z"),
        (7, "0", "0.5"),
        (9, "450", "470"),
        (12, "99", "100"),
        (16, "95", "100"),
    ] {
        assert!(FIELDS[i].1.agrees(&value(i, a), &value(i, b)));
    }
    for (i, a, b) in [
        (5, "2023 Feb 29", "2023-02-29"),
        (7, "0", "0.51"),
        (10, "300", "321"),
        (12, "98", "100"),
        (16, "94", "100"),
        (0, "", ""),
    ] {
        assert!(!FIELDS[i].1.agrees(&value(i, a), &value(i, b)));
    }
    assert_eq!(value(7, "181"), Cell::Invalid);
    assert_eq!(value(12, "0"), Cell::Invalid);
    assert_eq!(value(10, "0"), Cell::Number(0.));
}
#[test]
fn source_priority_duplicates_and_placeholders() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    assert!(compare(&mut db, false).is_err());
    db.execute_batch(include_str!("../space_track/satcat.sql"))?;
    assert!(compare(&mut db, true).is_err());
    db.execute_batch(include_str!("../public.sql"))?;
    db.execute_batch(include_str!("../discos.sql"))?;
    db.execute_batch(include_str!("../keeptrack/catalogue.sql"))?;
    db.execute_batch("CREATE TABLE object_physics(norad_id,adopted_mass_kg,hbr_mean_m,adopted_span_m,adopted_diameter_m,cross_section_median_m2,ballistic_coefficient);
    CREATE TABLE object_launch_info(norad_id,launch_date,decay_date,inclination_deg,apogee_km,perigee_km,mass_kg,dry_mass_kg,span_m,diameter_m,length_m,shape,manufacturer,bus,orbit_type,motor,owner);
    CREATE TABLE satcat(norad_id,name,intl_id,object_type,launch_site,launch_date,decay_date,inclination,period,apogee,perigee,rcs_size,owner);
    CREATE TABLE space_track_gp(norad_id,name);
    INSERT INTO ct_satcat(norad,name,center,orbit_type,perigee,apogee,kind,launch) VALUES
      (1,'TEST-1','EA','ORB',400,410,'PAY','2024-02-09'),(2,'old','EA','ORB',400,410,'DEB',NULL),
      (3,'HEO','EA','ORB',400,2000,NULL,NULL),(4,'missing','EA','ORB',NULL,NULL,NULL,NULL);
    INSERT INTO space_track_satcat(norad_id,object_type,decay,updated_at) VALUES(1,'Payload',NULL,''),(2,'Debris','2022-01-01','');
    INSERT INTO discos_objects(discos_id,norad_id,name,updated_at) VALUES('a',1,'A',''),('b',1,'B',''),('x',0,'ignored','');
    INSERT INTO object_physics(norad_id,adopted_mass_kg,hbr_mean_m,adopted_span_m) VALUES(1,5,5,10);
    INSERT INTO object_launch_info(norad_id,launch_date) VALUES(1,'2024 Feb 9');
    INSERT INTO keeptrack_object(norad_id,name,fetched_at) VALUES(1,'Test_1','');
    PRAGMA query_only=ON;")?;
    let d = compare(&mut db, true)?;
    assert_eq!(d["universe"], 4);
    assert_eq!(d["selected"], 1);
    assert_eq!(d["sources"]["discos_objects"]["ambiguous"], 1);
    assert_eq!(d["excluded_physics_placeholders"], 1);
    let f = &d["fields"];
    assert_eq!(f["name"]["coverage"]["discos_objects"]["ambiguous"], 1);
    assert_eq!(f["span_m"]["coverage"]["object_physics"]["placeholder"], 1);
    assert_eq!(f["span_m"]["coverage"]["object_physics"]["missing"], 0);
    assert_eq!(f.as_object().unwrap().len(), 26);
    assert_eq!(f["mass_kg"]["coverage"]["object_physics"]["valid"], 0);
    for field in ["name", "launch_date", "object_class"] {
        assert!(
            f[field]["pairs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["same"] == 1)
        );
    }
    assert_eq!(compare(&mut db, false)?["selected"], 3);
    Ok(())
}
#[test]
fn review_threshold_and_zero_overlap() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../public.sql"))?;
    let empty = compare(&mut db, false)?;
    assert!(empty["fields"]["name"]["pairs"][0]["fraction"].is_null());
    db.execute_batch("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<100)
      INSERT INTO ct_satcat(norad,name) SELECT i,'same' FROM n;
      INSERT INTO sl_index SELECT norad,CASE WHEN norad<=95 THEN 'same' ELSE 'other' END FROM ct_satcat;")?;
    for expected in [false, true] {
        let d = compare(&mut db, false)?;
        let pair = d["fields"]["name"]["pairs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["common"] == 100)
            .unwrap();
        assert_eq!(pair["review"], expected);
        db.execute_batch("UPDATE sl_index SET name='other' WHERE norad=1")?;
    }
    Ok(())
}
#[test]
#[ignore = "requires local public SATCAT and GP"]
fn real_overlap() -> Result<()> {
    let mut db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    let d = compare(&mut db, true)?;
    let track = if db.table_exists(None, "space_track_satcat")? {
        " AND NOT EXISTS(SELECT 1 FROM space_track_satcat t WHERE t.norad_id=s.norad AND coalesce(trim(t.decay),'')<>'')"
    } else {
        ""
    };
    let (n,common,same)=db.query_row(&format!("SELECT count(*),count(g.inclination),sum(abs(s.inclination-g.inclination)<=0.5)
    FROM ct_satcat s LEFT JOIN ct_gp g ON s.norad=g.norad AND g.inclination BETWEEN 0 AND 180 AND s.inclination BETWEEN 0 AND 180
    WHERE s.center='EA' AND s.orbit_type='ORB' AND coalesce(s.decay,'')='' AND s.perigee>=0 AND s.apogee>=s.perigee AND s.apogee>0 AND s.apogee<2000{track}").replace("ct_gp",crate::debris::relation(&db).unwrap()),[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?)))?;
    let pair = d["fields"]["inclination_deg"]["pairs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["left"] == "ct_satcat" && p["right"] == "ct_gp")
        .unwrap();
    assert_eq!(d["selected"], n);
    assert_eq!(pair["common"], common);
    assert_eq!(pair["same"], same);
    Ok(())
}
