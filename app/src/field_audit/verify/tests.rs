use super::*;
fn save(root: &Path, feed: &str, body: &str) -> Result<()> {
    let dir = root.join(feed).join("2026-12-01");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join(if feed.ends_with("-csv") {
            "capture.csv"
        } else {
            "capture.json"
        }),
        body,
    )?;
    Ok(())
}
#[test]
fn valid_rows_and_isolated_failures() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE sb_catalogue(norad INTEGER PRIMARY KEY,intl TEXT,decay TEXT);
        INSERT INTO sb_catalogue VALUES(42,'2000-001A',NULL);
        CREATE TABLE sb_status(spacebook_id TEXT PRIMARY KEY,has_covariance_plot INTEGER);
        INSERT INTO sb_status VALUES('hidden',0);
        CREATE TABLE space_track_satcat(norad_id INTEGER PRIMARY KEY,sat_name TEXT,inclination_deg REAL);
        INSERT INTO space_track_satcat VALUES(42,'local-only',0),(43,'extra',1);
        CREATE TABLE discos_objects(discos_id TEXT PRIMARY KEY,norad_id INTEGER,mass REAL);
        INSERT INTO discos_objects VALUES('private-id',42,2.5),('pending-id',NULL,41.5);
        PRAGMA query_only=ON;")?;
    save(
        root,
        "spacebook-satcat",
        r#"[{"noradId":42,"intlId":"2000-001A","decayDate":null}]"#,
    )?;
    save(
        root,
        STATUS,
        r#"[{"id":"hidden","hasCovariancePlotly":false}]"#,
    )?;
    save(
        root,
        "space-track-satcat",
        r#"[{"NORAD_CAT_ID":"00042","SATNAME":"not-local","INCLINATION":"0.0","unknown-token":1},{"NORAD_CAT_ID":42},{"NORAD_CAT_ID":44},{"NORAD_CAT_ID":0}]"#,
    )?;
    save(
        root,
        DISCOS,
        r#"{"data":[{"id":"private-id","attributes":{"satno":42,"mass":2.5}},{"id":"pending-id","attributes":{"satno":null,"mass":41.5}}]}"#,
    )?;
    save(root, DETAILS, "[invalid")?;
    save(root, CROSS, "NORAD Id,NORAD Id\n42,42\n")?;
    let a = audit(&db, root)?;
    assert_eq!(a, audit(&db, root)?);
    for s in [
        "hidden",
        "local-only",
        "not-local",
        "unknown-token",
        "private-id",
        "pending-id",
        "2000-001A",
    ] {
        assert!(!a.to_string().contains(s));
    }
    let f = &a["feeds"];
    assert_eq!(f["spacebook-satcat"]["state"], "matched");
    assert_eq!(
        f[STATUS]["tables"]["sb_status"]["fields"]["hasCovariancePlotly"]["boolean"],
        1
    );
    assert_eq!(
        f[DISCOS]["tables"]["discos_objects"]["fields"]["attributes.mass"]["numeric"],
        2
    );
    assert_eq!(f[CROSS]["state"], "verification_failed");
    assert_eq!(f[DETAILS]["state"], "verification_failed");
    assert_eq!(f["keeptrack-catalogue"]["state"], "not_archived");
    let st = &f["space-track-satcat"];
    for k in ["duplicate_keys", "invalid_keys", "unknown_paths"] {
        assert_eq!(st[k], 1, "{k}");
    }
    let t = &st["tables"]["space_track_satcat"];
    assert_eq!(t["missing_rows"], 1);
    assert_eq!(t["unmatched_table_rows"], 1);
    assert_eq!(t["fields"]["SATNAME"]["different"], 1);
    assert_eq!(t["fields"]["INCLINATION"]["numeric"], 1);
    assert!(!t["missing_columns"].as_array().unwrap().is_empty());
    Ok(())
}
#[test]
fn cross_format_and_missing_rows() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE sb_details(norad_id INTEGER PRIMARY KEY,name TEXT);
        INSERT INTO sb_details VALUES(42,'A'),(43,'B');
        CREATE TABLE object_physics(norad_id INTEGER PRIMARY KEY,adopted_mass_kg REAL);
        INSERT INTO object_physics VALUES(42,2.5);PRAGMA query_only=ON;",
    )?;
    save(
        temp.path(),
        CROSS,
        "NORAD Id,Space-Track Name,COMSPOC Adopted Mass (kg)\n43,,\n42,A,2.50\n",
    )?;
    save(
        temp.path(),
        DETAILS,
        r#"[{"noradId":42,"name":"A","discosMsg":{"comspocDerivedMessage":{"adoptedMass":2.5}}},{"noradId":43,"name":"B"}]"#,
    )?;
    let a = audit(&db, temp.path())?;
    let f = &a["feeds"];
    let csv = &f[CROSS]["tables"];
    assert_eq!(
        csv["sb_details"]["fields"]["Space-Track Name"]["only_table"],
        1
    );
    assert_eq!(
        csv["object_physics"]["fields"]["COMSPOC Adopted Mass (kg)"]["numeric"],
        1
    );
    assert_eq!(csv["object_physics"]["missing_rows"], 0);
    assert_eq!(f[DETAILS]["tables"]["object_physics"]["different_cells"], 0);
    assert_eq!(
        f[DETAILS]["tables"]["sb_details"]["fields"]["name"]["exact"],
        2
    );
    assert_eq!(f[DISCOS]["state"], "missing_archive");
    Ok(())
}
