use super::*;

fn check_counts(g: &Value) {
    let n = g["objects"].as_u64().unwrap();
    for f in g["fields"].as_object().unwrap().values() {
        assert_eq!(
            n,
            f["available"].as_u64().unwrap() + f["missing"].as_u64().unwrap()
        );
        for site in f["sites"].as_object().unwrap().values() {
            let parts = [
                "available",
                "filled_by_others",
                "unverified",
                "missing_after_merge",
            ];
            assert_eq!(
                n,
                parts.iter().map(|k| site[k].as_u64().unwrap()).sum::<u64>()
            );
        }
    }
}
#[test]
fn merged_and_missing() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE ct_satcat(norad,center,orbit_type,decay,perigee,apogee);
    INSERT INTO ct_satcat VALUES (1,'EA','ORB',NULL,0,1999),(2,'EA','ORB',NULL,510,2000),
    (3,'EA','ORB','2001',90,150),(5,'EA','ORB',NULL,0,NULL),(6,'EA','ORB',NULL,340,350);
    CREATE TABLE space_track_satcat(norad_id,sat_name,country,inclination_deg,intl_des);
    INSERT INTO space_track_satcat VALUES(1,'one',NULL,0,'1999-001A'),(2,'two',NULL,NULL,NULL),(3,'three',NULL,NULL,NULL);
    CREATE TABLE keeptrack_object(norad_id,name,country,cospar_id);
    INSERT INTO keeptrack_object VALUES(1,'ONE','CZ',NULL),(2,'x','ZZ',NULL),(2,'y','ZZ',NULL),(NULL,'hidden',NULL,NULL),(0,'bad',NULL,NULL),(5,'five',NULL,NULL);
    CREATE TABLE discos_objects(norad_id,mass,name);
    INSERT INTO discos_objects VALUES(1,125,NULL),(4,-5,'four');
    CREATE TABLE sb_reference(norad_id,comspoc_id,name);
    INSERT INTO sb_reference VALUES(1,'s','one');
    CREATE TABLE sb_details(norad_id,spacebook_id,name);
    INSERT INTO sb_details VALUES(1,'s','one');
    CREATE TABLE sb_status(spacebook_id,has_covariance_plot);
    INSERT INTO sb_status VALUES('s',0),('orphan',1);
    PRAGMA query_only=ON;")?;
    let a = audit(&db)?;
    assert_eq!(a, audit(&db)?);
    assert!(!a.to_string().contains("hidden"));
    let all = &a["all"];
    let l = &a["leo"];
    check_counts(all);
    check_counts(l);
    assert_eq!(all["objects"], 5);
    assert_eq!(l["objects"], 1);
    assert_eq!(
        a["membership"],
        json!({"included":1,"outside_leo":1,"decay_reported":1,"no_satcat":1,"missing_heights":1})
    );
    assert_eq!(a["satcat_only"]["included"], 1);
    assert_eq!(a["tables"]["keeptrack_object"]["unlinked_rows"], 2);
    assert_eq!(a["tables"]["sb_status"]["unlinked_rows"], 1);
    assert_eq!(all["providers"]["keeptrack"]["quarantined"], 1);
    assert_eq!(
        all["fields"]["country"]["sites"]["space-track"]["filled_by_others"],
        1
    );
    assert_eq!(
        all["fields"]["country"]["sites"]["space-track"]["missing_after_merge"],
        2
    );
    assert_eq!(l["fields"]["name"]["cross_source_difference"], 1);
    assert_eq!(
        l["fields"]["name"]["sites"]["discos"]["filled_by_others"],
        1
    );
    assert_eq!(l["fields"]["name"]["sites"]["spacebook"]["available"], 1);
    assert_eq!(l["fields"]["inclination_deg"]["available"], 1);
    assert_eq!(l["fields"]["has_covariance_plot"]["available"], 1);
    assert_eq!(all["fields"]["mass_kg"]["sites"]["discos"]["excluded"], 1);
    assert_eq!(l["fields"]["mass_kg"]["sites"]["discos"]["exclusive"], 1);
    Ok(())
}
#[test]
fn sparse_and_inconsistent() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE discos_objects(norad_id,name);
    CREATE TABLE sb_status(spacebook_id);
    CREATE TABLE space_track_satcat(norad_id,intl_des);
    INSERT INTO space_track_satcat VALUES(1,'2001-010A');
    CREATE TABLE keeptrack_object(norad_id,cospar_id,name);
    INSERT INTO keeptrack_object VALUES(1,'2001-010B','invalid');",
    )?;
    let a = audit(&db)?;
    assert_eq!(a["satcat_present"], false);
    assert_eq!(a["tables"]["discos_objects"]["state"], "empty");
    assert_eq!(a["tables"]["sb_status"]["state"], "missing_reference");
    assert_eq!(a["tables"]["sb_details"]["state"], "missing_table");
    assert_eq!(a["all"]["fields"]["name"]["available"], 0);
    assert_eq!(
        a["all"]["fields"]["name"]["sites"]["space-track"]["unverified"],
        1
    );
    assert_eq!(a["all"]["providers"]["keeptrack"]["quarantined"], 1);
    assert_eq!(
        a["all"]["providers"]["discos"]["field_counts"]["filled_by_others"],
        0
    );
    Ok(())
}

#[test]
#[ignore = "requires local catalogue projections"]
fn independent_totals() -> Result<()> {
    let db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    let tx = db.unchecked_transaction()?;
    let a = audit(&tx)?;
    let union="WITH ids(id) AS (SELECT norad_id FROM space_track_satcat UNION SELECT norad_id FROM discos_objects
    UNION SELECT norad_id FROM keeptrack_object UNION SELECT norad FROM sb_catalogue UNION SELECT norad_id FROM sb_details
    UNION SELECT norad_id FROM object_physics UNION SELECT norad_id FROM object_launch_info UNION SELECT norad_id FROM satcat UNION SELECT norad_id FROM sb_reference)
    SELECT count(*) FROM ids LEFT JOIN ct_satcat s ON s.norad=id WHERE typeof(id)='integer' AND id BETWEEN 1 AND 999999999";
    for (key, filter) in [
        ("all", ""),
        (
            "leo",
            " AND trim(s.center)='EA' AND trim(s.orbit_type)='ORB' AND coalesce(trim(s.decay),'')='' AND s.perigee>=0 AND s.apogee>=s.perigee AND s.apogee>0 AND s.apogee<2000",
        ),
    ] {
        let n: i64 = tx.query_row(&format!("{union}{filter}"), [], |r| r.get(0))?;
        assert!(n > 0);
        assert_eq!(a[key]["objects"], n);
        check_counts(&a[key]);
    }
    Ok(())
}
