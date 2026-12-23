use super::*;

#[test]
fn gaps_and_geometry_stay_separate() -> Result<()> {
    let db = Connection::open_in_memory()?;
    assert_eq!(audit_hbr(&db)?["all"]["objects"], 0);
    db.execute_batch("CREATE TABLE ct_satcat(norad,center,orbit_type,decay,perigee,apogee);
    INSERT INTO ct_satcat VALUES (1,'EA','ORB',NULL,450,480),(2,'EA','ORB',NULL,450,480),(3,'EA','ORB','2020-01-01',300,321);
    CREATE TABLE object_physics(norad_id,adopted_mass_kg,hbr_mean_m,hbr_median_m,adopted_diameter_m);
    INSERT INTO object_physics VALUES(1,6,5,5,2),(2,5,5,5,4),(3,1,0,3,NULL),(4,3,2,NULL,NULL),(4,3,2,NULL,NULL),(5,3,NULL,0.5,NULL);
    CREATE TABLE space_track_satcat(norad_id,sat_name,object_type,decay);
    INSERT INTO space_track_satcat VALUES(1,'A','PAYLOAD',NULL),(2,'B','PAYLOAD',NULL),(6,'C','DEBRIS','2017-05-01');
    CREATE TABLE keeptrack_object(norad_id,diameter_m,manufacturer);
    INSERT INTO keeptrack_object VALUES(2,0.3,'maker');
    CREATE TABLE object_classification(norad_id INTEGER PRIMARY KEY,constellation);
    INSERT INTO object_classification VALUES(2,'fleet');
    PRAGMA query_only=ON;")?;
    let a = audit_hbr(&db)?;
    assert_eq!(a["all"]["objects"], 6);
    assert_eq!(a["all"]["available"], 1);
    assert_eq!(
        a["all"]["missing_reasons"],
        json!({"no_value":2,"placeholder":1,"quarantined":1,"invalid_measurement":1})
    );
    assert_eq!(a["leo"]["by_class"]["PAYLOAD"], json!([2, 1]));
    assert_eq!(a["leo"]["gaps_with_geometry"], 1);
    assert_eq!(a["decay_reported"]["missing"], 2);
    assert_eq!(a["no_decay_report"]["missing"], 3);
    assert_eq!(a["all"]["gaps_without_geometry"], 4);
    let c = &a["space_track_candidates"];
    assert_eq!(c["objects"], 1);
    assert_eq!(c["missing_by_constellation"]["fleet"], 1);
    assert_eq!(c["missing_by_maker"]["maker"], 1);
    assert_eq!(
        c["clues_by_provider"],
        json!({"keeptrack":{"diameter_m":1}})
    );
    assert_eq!(c["samples"][0]["norad_id"], 2);
    assert_eq!(a, audit_hbr(&db)?);
    Ok(())
}

#[test]
fn bounded_samples_without_classification() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE space_track_satcat(norad_id INTEGER PRIMARY KEY,sat_name);
    WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<31)
    INSERT INTO space_track_satcat SELECT i,'test' FROM n;",
    )?;
    let a = audit_hbr(&db)?;
    assert_eq!(a["classification_present"], false);
    assert_eq!(a["satcat_present"], false);
    assert_eq!(a["leo"]["objects"], 0);
    assert_eq!(a["space_track_candidates"]["missing"], 31);
    assert_eq!(a["all"]["samples"].as_array().unwrap().len(), 20);
    Ok(())
}
