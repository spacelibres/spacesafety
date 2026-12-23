use super::*;
const NOW: i64 = 1_600_000_000_000;
fn fixture() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    for schema in [
        crate::screening_schema::SCHEMA,
        include_str!("fixtures.sql"),
        include_str!("../sources_load/details.sql"),
        include_str!("../discos.sql"),
        include_str!("../space_track/satcat.sql"),
        include_str!("case.sql"),
    ] {
        db.execute_batch(schema)?;
    }
    Ok(db)
}
fn n(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}
fn text(db: &Connection, sql: &str) -> String {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}
fn build(db: &mut Connection) -> Result<Value> {
    execute(db, &Options::default(), NOW)
}

#[test]
fn minimum_area_survives_rebuild() -> Result<()> {
    let mut db = fixture()?;
    db.execute_batch(
        "UPDATE discos_objects SET x_sect_min=CASE norad_id WHEN 5 THEN 0 ELSE -1 END;",
    )?;
    for _ in 0..2 {
        build(&mut db)?;
        assert_eq!(
            n(
                &db,
                "SELECT count(*) FROM master_object WHERE norad_id=5 AND cross_section_min_m2=0 AND cross_section_avg_m2=2.5 AND json_extract(value_sources,'$.cross_section_min_m2')='discos'"
            ),
            1
        );
        assert_eq!(
            n(
                &db,
                "SELECT count(*) FROM master_object WHERE norad_id=7 AND cross_section_min_m2 IS NULL"
            ),
            1
        );
    }
    Ok(())
}

#[test]
fn layers_report_and_repeat() -> Result<()> {
    let mut db = fixture()?;
    let r = execute(
        &mut db,
        &Options {
            check: true,
            ..Default::default()
        },
        NOW,
    )?;
    assert!(!db.table_exists(None, "master_object")?);
    assert_eq!(r["objects"], 3);
    assert_eq!(r["derived"], 16);
    assert_eq!(r["with_mass"], 2);
    assert_eq!(r["with_area"], 1);
    assert_eq!(r["claims"], 38);
    assert_eq!(r["elements"], 1);
    assert_eq!(r["conflicts"], 2);
    let actual = build(&mut db)?;
    assert_eq!(actual, build(&mut db)?);
    let report = execute(
        &mut db,
        &Options {
            report: true,
            ..Default::default()
        },
        NOW,
    )?;
    assert_eq!(report["derived"], 16);
    assert_eq!(
        n(
            &db,
            "SELECT CAST(mass_kg AS INTEGER) FROM master_object WHERE norad_id=5 AND mass_kg=110 AND cross_section_avg_m2=2.5 AND alias_names='ALT' AND name='SAT NAME' AND satcat_type='PAYLOAD' AND maneuverable=1 AND cospar_id='2000-001A'"
        ),
        110
    );
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM master_object WHERE norad_id=6 AND mass_kg IS NULL AND cross_section_avg_m2 IS NULL AND catalog_inclination_deg=0 AND source_count=1 AND alias_names IS NULL"
        ),
        1
    );
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM master_object WHERE norad_id=7 AND name='ROCKET' AND maneuverable=0"
        ),
        1
    );
    let v: Value = serde_json::from_str(&text(
        &db,
        "SELECT value_sources FROM master_object WHERE norad_id=5",
    ))?;
    assert_eq!(v["mass_kg"], "spacebook-physics");
    assert_eq!(v["cospar_id"], "discos");
    assert_eq!(v["decay_date"], "spacebook-satcat");
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM object_field_claim WHERE field='mass_kg' AND value_num=0 AND source_id='discos'"
        ),
        1
    );
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM master_conflict WHERE resolution='undecidable'"
        ),
        2
    );
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM master_conflict WHERE field='inclination' AND chosen_value IS NULL AND json_extract(claims_json,'$.satcat')=51.6"
        ),
        1
    );
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM derived_state WHERE field='period_min' AND value_num=96 AND unit='min'"
        ),
        1
    );
    assert!(
        db.execute(
            "INSERT INTO derived_state SELECT * FROM derived_state WHERE field='period_min'",
            []
        )
        .is_err()
    );
    let skipped = execute(
        &mut db,
        &Options {
            skip: true,
            ..Default::default()
        },
        NOW,
    )?;
    assert_eq!(skipped["derived"], 11);
    assert_eq!(skipped["with_orbit_summary"], 0);
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM derived_state WHERE kind='orbit-summary'"
        ),
        0
    );
    Ok(())
}
#[test]
fn class_alias_priority_and_tolerances() -> Result<()> {
    let mut db = fixture()?;
    db.execute_batch("DELETE FROM space_track_satcat;DELETE FROM object_physics;DELETE FROM object_launch_info;
        UPDATE discos_objects SET object_class='Payload',name='sat name',pred_decay_date='2020-02-08' WHERE norad_id=5;
        UPDATE satcat SET object_type='DEBRIS' WHERE norad_id=5;
        UPDATE object_sources SET inclination=52.1;
        INSERT INTO objects SELECT 'b',operator_id,'b',999999,hard_body_radius,maneuverability,alive,created_at,updated_at FROM objects WHERE id='five';")?;
    assert_eq!(build(&mut db)?["conflicts"], 0);
    assert_eq!(
        text(&db, "SELECT name FROM master_object WHERE norad_id=999999"),
        "NORAD-999999"
    );
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM master_object WHERE norad_id=5 AND alias_names IS NULL AND object_class='Payload' AND satcat_type='DEBRIS' AND maneuverable=1 AND source_count=3 AND sources='satcat,discos,elements'"
        ),
        1
    );
    db.execute_batch("UPDATE discos_objects SET object_class='Rocket Body',pred_decay_date='9999-12-31' WHERE norad_id=5;
        UPDATE object_sources SET inclination=52.1001")?;
    assert_eq!(build(&mut db)?["conflicts"], 2);
    assert_eq!(
        n(
            &db,
            "SELECT maneuverable FROM master_object WHERE norad_id=5"
        ),
        0
    );
    db.execute_batch("UPDATE object_sources SET epoch='2020-01-02T00:00:00Z'")?;
    let r = build(&mut db)?;
    assert_eq!(r["conflicts"], 1);
    assert_eq!(r["with_orbit_summary"], 0);
    Ok(())
}

#[test]
fn snapshot_cutoff_and_distinct_sources() -> Result<()> {
    let mut db = fixture()?;
    db.execute_batch("CREATE TABLE ct_gp(norad INTEGER PRIMARY KEY,name,epoch,inclination,eccentricity,motion);
        CREATE TABLE space_track_omm(norad_id INTEGER PRIMARY KEY,epoch,inclination,eccentricity,motion);
        INSERT INTO space_track_omm VALUES(8,'2020-09-13T12:26:40.000000001Z',44,0.1,15);
        INSERT INTO ct_gp VALUES(8,'TEST','2020-09-13T12:26:40Z',0,0,14);
        INSERT INTO space_track_satcat(norad_id,sat_name,object_type,updated_at) VALUES(9,'ONLY','PAYLOAD','t');")?;
    db.execute_batch(include_str!("../public.sql"))?;
    db.execute_batch("INSERT INTO ct_satcat(norad,name,kind) VALUES(11,'PUBLIC','R/B')")?;
    let r = build(&mut db)?;
    assert_eq!(r["objects"], 6);
    assert_eq!(
        text(&db, "SELECT name FROM master_object WHERE norad_id=8"),
        "TEST"
    );
    assert_eq!(r["gp_summaries"]["celestrak-gp"], 1);
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM master_element_set WHERE norad_id=8"
        ),
        0
    );
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM master_object WHERE (norad_id=9 AND name='ONLY' AND object_class='Payload') OR (norad_id=11 AND name='PUBLIC' AND object_class='Rocket Body')"
        ),
        2
    );
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM derived_state WHERE kind='gp-summary' AND source_id='celestrak-gp'"
        ),
        6
    );
    db.execute_batch("UPDATE space_track_omm SET epoch='2020-09-13T12:26:40Z'")?;
    assert_eq!(build(&mut db)?["gp_summaries"]["space-track-gp"], 1);
    execute(
        &mut db,
        &Options {
            skip: true,
            ..Default::default()
        },
        NOW,
    )?;
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM derived_state WHERE kind='gp-summary'"
        ),
        0
    );
    Ok(())
}

#[test]
fn source_selection_and_rollback() -> Result<()> {
    let mut db = fixture()?;
    db.execute_batch("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,seq)
        SELECT 'itc','five','op','definitive','operator_ephemeris','itc',start_at,end_at,7,uploaded_at,created_at,2 FROM trajectories WHERE id='five-tle'")?;
    assert_eq!(build(&mut db)?["by_source"]["starlink-itc"], 1);
    db.execute_batch("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,seq)
        SELECT 'history','five','op','definitive','operator_ephemeris','ocm',start_at,end_at,7,uploaded_at,created_at,3 FROM trajectories WHERE id='five-tle'")?;
    let first = build(&mut db)?;
    assert_eq!(first["by_source"]["starlink-ocm"], 1);
    assert_eq!(
        text(&db, "SELECT alternatives FROM master_element_set"),
        "starlink-itc,space-track"
    );
    assert!(!db.table_exists(None, "trajectory_files")?);
    db.execute_batch("UPDATE trajectories SET upload_type='hypothetical' WHERE id='history';UPDATE satcat SET name='CHANGED';
        CREATE TRIGGER abort_derived BEFORE INSERT ON derived_state BEGIN SELECT RAISE(ABORT,'fail');END")?;
    assert!(build(&mut db).is_err());
    assert_eq!(
        text(&db, "SELECT name FROM master_object WHERE norad_id=5"),
        "SAT NAME"
    );
    assert_eq!(
        text(&db, "SELECT trajectory_id FROM master_element_set"),
        "history"
    );
    assert_eq!(
        n(&db, "SELECT count(*) FROM object_field_claim"),
        first["claims"].as_i64().unwrap()
    );
    assert_eq!(n(&db, "SELECT count(*) FROM master_conflict"), 1);
    assert_eq!(n(&db, "SELECT count(*) FROM derived_state"), 11);
    db.execute_batch(
        "DROP TRIGGER abort_derived;UPDATE trajectories SET operator_id='bad' WHERE id='itc'",
    )?;
    assert!(build(&mut db).is_err());
    db.execute_batch("UPDATE trajectories SET operator_id='op',file_format='oem' WHERE id='itc'")?;
    assert_eq!(build(&mut db)?["by_source"]["space-track"], 1);
    db.execute_batch("DELETE FROM objects;DELETE FROM satcat;DELETE FROM object_physics;DELETE FROM object_launch_info;DELETE FROM discos_objects;DELETE FROM space_track_satcat")?;
    assert!(build(&mut db).is_err());
    assert_eq!(n(&db, "SELECT count(*) FROM master_object"), 3);
    Ok(())
}

#[test]
fn options_and_source_collision() -> Result<()> {
    for args in [
        ["--check", "--report"],
        ["--check", "--check"],
        ["--report", "--wrong"],
    ] {
        assert!(Options::parse(&args.map(String::from)).is_err());
    }
    let mut db = fixture()?;
    db.execute_batch("UPDATE satcat SET name='ONEWEB-0012' WHERE norad_id=5;
      UPDATE discos_objects SET name='OneWeb 0012',mass=260,x_sect_avg=13.5615,object_class='Payload',pred_decay_date='2020-02-02' WHERE norad_id=5;
      UPDATE object_sources SET inclination=51.6036;
      INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,seq)
      SELECT 'new','five','op','catalog','space-track','tle','2020-01-02T00:00:00Z','2020-01-02T00:00:00Z',1,uploaded_at,created_at,2 FROM trajectories")?;
    let r = build(&mut db)?;
    assert_eq!(r["conflicts"], 0);
    assert_eq!(
        text(&db, "SELECT trajectory_id FROM master_element_set"),
        "new"
    );
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM master_object WHERE name='ONEWEB-0012' AND alias_names='OneWeb 0012' AND mass_kg=260 AND cross_section_avg_m2=13.5615"
        ),
        1
    );
    Ok(())
}

#[test]
fn input_fingerprints_distinguish_epoch_and_computation_time() -> Result<()> {
    let mut db = fixture()?;
    build(&mut db)?;
    let period = "SELECT input_hash FROM derived_state WHERE field='period_min'";
    let age = "SELECT input_hash FROM derived_state WHERE field='epoch_age_hours'";
    let hash = text(&db, period);
    let clock = text(&db, age);
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM derived_state WHERE input_hash IS NULL OR length(input_hash)<>64"
        ),
        0
    );
    execute(&mut db, &Options::default(), NOW + 1000)?;
    assert_eq!(text(&db, period), hash);
    assert_ne!(text(&db, age), clock);
    db.execute_batch("UPDATE object_sources SET mean_motion=14")?;
    build(&mut db)?;
    assert_ne!(text(&db, period), hash);
    Ok(())
}
