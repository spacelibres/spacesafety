use super::*;

#[test]
fn zero_minimum_in_leo_and_all() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE discos_objects(norad_id INTEGER,x_sect_min REAL);
      INSERT INTO discos_objects VALUES(42,0),(43,-1),(44,NULL);
      CREATE TABLE space_track_satcat(norad_id INTEGER,sat_name);
      INSERT INTO space_track_satcat VALUES(42,'fixture');
      CREATE TABLE ct_satcat(norad INTEGER,center,orbit_type,decay,perigee,apogee);
      INSERT INTO ct_satcat VALUES(42,'EA','ORB',NULL,400,420);
      PRAGMA query_only=ON;",
    )?;
    let report = audit(&db)?;
    for (scope, missing) in [("leo", 0), ("all", 2)] {
        let field = &report[scope]["fields"]["cross_section_min_m2"];
        assert_eq!(field["available"], 1);
        assert_eq!(field["missing"], missing);
        assert_eq!(field["sites"]["discos"]["exclusive"], 1);
        check_counts(&report[scope]);
    }
    Ok(())
}

fn check_counts(g: &Value) {
    contributions::tests::verify(g);
    for k in ["source_sets", "accepted_sets"] {
        let sets = g[k].as_array().unwrap();
        assert_eq!(sets.len(), 16);
        assert_eq!(
            sets.iter().map(|n| n.as_u64().unwrap()).sum::<u64>(),
            g["objects"].as_u64().unwrap()
        );
        for (i, site) in g["membership_order"].as_array().unwrap().iter().enumerate() {
            let p = &g["providers"][site.as_str().unwrap()];
            let expected = p["objects"].as_u64().unwrap()
                - if k == "accepted_sets" {
                    p["quarantined"].as_u64().unwrap()
                } else {
                    0
                };
            assert_eq!(
                sets.iter()
                    .enumerate()
                    .filter(|(j, _)| j & (1 << i) != 0)
                    .map(|(_, v)| v.as_u64().unwrap())
                    .sum::<u64>(),
                expected
            );
        }
    }
    let n = g["objects"].as_u64().unwrap();
    assert_eq!(g["orbit_summary"]["mixed"], 0);
    assert_eq!(
        g["orbit_summary"]
            .as_object()
            .unwrap()
            .values()
            .map(|x| x.as_u64().unwrap())
            .sum::<u64>(),
        n
    );
    for f in g["fields"].as_object().unwrap().values() {
        assert_eq!(
            n,
            f["available"].as_u64().unwrap() + f["missing"].as_u64().unwrap()
        );
        let counts = f["difference_counts"].as_object().unwrap();
        let total = counts.values().map(|x| x.as_u64().unwrap()).sum::<u64>();
        assert_eq!(f["differing"], total);
        let review = total
            - f["difference_counts"]["same_day"].as_u64().unwrap_or(0)
            - f["difference_counts"]["same_number"].as_u64().unwrap_or(0);
        assert_eq!(f["review"], review);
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
    for leo in [false, true] {
        let report = pairs::report(&db, leo)?;
        check_counts(&report);
        assert_eq!(report["universe"], 5);
        assert_eq!(report["objects"], if leo { 1 } else { 5 });
        let pair = |key: &str, a: &str, b: &str| {
            report["fields"][key]["pairs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["left"] == a && p["right"] == b)
                .unwrap()
        };
        assert_eq!(pair("name", "space-track", "spacebook")["identical"], 1);
        assert_eq!(pair("name", "keeptrack", "space-track")["needs_review"], 1);
        assert_eq!(pair("name", "discos", "spacebook")["common"], 0);
        assert_eq!(pair("country", "keeptrack", "space-track")["common"], 0);
        for field in report["fields"].as_object().unwrap().values() {
            for p in field["pairs"].as_array().into_iter().flatten() {
                let n = p["common"].as_u64().unwrap();
                assert_eq!(
                    n,
                    p["same"].as_u64().unwrap() + p["needs_review"].as_u64().unwrap()
                );
                assert_eq!(p["fraction"].is_null(), n == 0);
                for side in ["left", "right"] {
                    assert!(
                        field["sites"][p[side].as_str().unwrap()]["available"]
                            .as_u64()
                            .unwrap()
                            >= n
                    );
                }
            }
        }
    }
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
    assert_eq!(a["all"]["source_sets"][9], 1);
    assert_eq!(a["all"]["accepted_sets"][1], 1);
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
#[test]
fn historical_links_require_unique_references() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE keeptrack_object(norad_id,cospar_id,purpose);
    INSERT INTO keeptrack_object VALUES(0,'2025-123A','science');
    CREATE TABLE space_track_satcat(norad_id,intl_des);
    INSERT INTO space_track_satcat VALUES(100001,'2025-123A');
    CREATE TABLE sb_reference(norad_id,cospar_id);
    INSERT INTO sb_reference VALUES(100001,'2025-123A');",
    )?;
    let find = || super::super::lookup(&db, None, 100001);
    assert!(find()?["identity_link"].is_null());
    db.execute_batch(
        "CREATE TABLE ct_satcat(norad,intl,center,orbit_type,decay,perigee,apogee);
    INSERT INTO ct_satcat VALUES(100001,'2025-123A','EA','ORB',NULL,500,550);",
    )?;
    let out = find()?;
    assert_eq!(out["identity_link"]["original_norad_id"], 0);
    assert_eq!(out["fields"]["purpose"]["value"], "science");
    assert_eq!(out["fields"]["norad_id"]["value"], "100001");
    assert!(
        out["fields"]["norad_id"]["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["excluded"] == "provisional_id" && e["value"] == "0")
    );
    let a = audit(&db)?;
    assert_eq!(a["tables"]["keeptrack_object"]["unlinked_rows"], 0);
    assert_eq!(a["tables"]["keeptrack_object"]["linked_leo"], 1);
    assert_eq!(a["leo"]["fields"]["purpose"]["available"], 1);
    for sql in [
        "UPDATE ct_satcat SET intl='2025-123B'",
        "INSERT INTO keeptrack_object VALUES(99999,'2025-123A','overlap')",
        "INSERT INTO keeptrack_object VALUES(100001,'2025-123B','other')",
        "INSERT INTO sb_reference VALUES(99999,'2025-123A')",
        "INSERT INTO space_track_satcat VALUES(100001,'2025-123B')",
        "UPDATE ct_satcat SET intl='2025-123';UPDATE keeptrack_object SET cospar_id='2025-123';UPDATE sb_reference SET cospar_id='2025-123';UPDATE space_track_satcat SET intl_des='2025-123'",
        "DROP TABLE sb_reference",
    ] {
        db.execute_batch("SAVEPOINT conflict")?;
        db.execute_batch(sql)?;
        assert!(find()?["identity_link"].is_null(), "{sql}");
        assert_eq!(
            audit(&db)?["tables"]["keeptrack_object"]["unlinked_rows"],
            1,
            "{sql}"
        );
        db.execute_batch("ROLLBACK TO conflict;RELEASE conflict")?;
    }
    Ok(())
}
