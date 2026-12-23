use super::*;
#[test]
fn historical_views_stay_distinct() -> Result<()> {
    let db = Connection::open_in_memory()?;
    assert!(wide(&db).is_err());
    let columns = FIELDS
        .iter()
        .flat_map(|k| WIDE.map(|s| format!("{k}__{s}")))
        .collect::<Vec<_>>();
    db.execute_batch(&format!("CREATE TABLE catalogue_wide(norad_id INTEGER PRIMARY KEY,{});
        INSERT INTO catalogue_wide(norad_id,name__sbsup,name__keeptrack,diameter_m__keeptrack,diameter_m__discos,decay_date__spacetrack) VALUES
        (1,'analyst',NULL,NULL,NULL,NULL),(2,'analyst','K',0,NULL,NULL),(3,NULL,'',NULL,NULL,NULL),
        (4,NULL,'shared',2,3,NULL),(5,NULL,'old',2,NULL,'2000');
        PRAGMA query_only=ON;",columns.join(",")))?;
    let r = wide(&db)?;
    assert_eq!(r, wide(&db)?);
    assert_eq!(r["source_count"], json!([1, 2, 2, 0, 0]));
    assert_eq!(r["exclusive"]["keeptrack"], 2);
    assert_eq!(r["sources"]["sbsup"], 2);
    assert_eq!(r["analysts_with_primary"], 1);
    let k = &r["keeptrack_only"];
    assert_eq!(k["with_analyst_name"], 1);
    assert_eq!(k["without_analyst_name"], 1);
    assert_eq!(k["fields"]["name"], 2);
    let c = &r["contribution"];
    assert_eq!(c["fields"].as_object().unwrap().len(), 24);
    assert_eq!(c["space_track_decay_null"], 4);
    assert_eq!(c["fields"]["name"]["unique"], 2);
    assert_eq!(c["fields"]["diameter_m"]["unique"], 1);
    assert_eq!(c["fields"]["diameter_m"]["shared"], 1);
    assert_eq!(c["fields"]["diameter_m"]["unique_percent"], 25.);
    db.execute_batch("PRAGMA query_only=OFF; DELETE FROM catalogue_wide;
        WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<1000)
        INSERT INTO catalogue_wide(norad_id,name__keeptrack,mass_kg__keeptrack) SELECT i,'x',CASE WHEN i=1 THEN 1 END FROM ids;")?;
    let r = wide(&db)?;
    for (v, n) in [
        (&r["samples"]["keeptrack"], 5),
        (&r["keeptrack_only"]["samples"], 12),
        (&r["keeptrack_only"]["unexplained_samples"], 20),
    ] {
        assert_eq!(v.as_array().unwrap().len(), n)
    }
    assert_eq!(r["contribution"]["above_threshold"], 1);
    Ok(())
}
#[test]
fn missing_numbers_do_not_suppress_exclusives() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE space_track_satcat(norad_id);
        CREATE TABLE satcat(norad_id);
        CREATE TABLE discos_objects(norad_id);
        CREATE TABLE keeptrack_object(norad_id,name,launch_date,owner,tle_epoch);
        INSERT INTO discos_objects VALUES(NULL),(99);
        INSERT INTO keeptrack_object VALUES (99,'known',NULL,NULL,NULL),(0,NULL,NULL,NULL,NULL),
        (42,'UNKNOWN',NULL,NULL,NULL),(42,'named',NULL,NULL,'epoch'),(10000,NULL,NULL,NULL,NULL),(10001,NULL,NULL,'owner',NULL);
        PRAGMA query_only=ON;")?;
    let r = legacy(&db)?;
    assert_eq!(r["objects"], 3);
    assert_eq!(r["rows"], 4);
    assert_eq!(r["categories"]["placeholder"], 1);
    assert_eq!(r["categories"]["launch_or_owner"], 1);
    assert_eq!(r["ranges"]["10000"], 2);
    assert_eq!(r["with_tle_epoch"], 1);
    Ok(())
}
