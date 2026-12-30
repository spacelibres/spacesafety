use super::*;
fn fixture() -> Result<(Connection, Connection)> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE space_track_satcat(norad_id INTEGER PRIMARY KEY,sat_name,country,intl_des,inclination_deg,decay,updated_at);
 INSERT INTO space_track_satcat VALUES(42,'TRACK','US','2000-001A',0,'2020-10-02','t1');
 CREATE TABLE keeptrack_object(norad_id,cospar_id,name,launch_mass_kg,purpose,launch_vehicle,fetched_at);
 INSERT INTO keeptrack_object VALUES(42,'2000-001A','KT',100,'science','LV','t2');
 CREATE TABLE discos_objects(norad_id,cospar_id,name,mass,mission,pred_decay_date,updated_at);
 INSERT INTO discos_objects VALUES(42,'2000-001A','ESA',80,'mission','2020-10-05','t3');
 CREATE TABLE sb_reference(norad_id,comspoc_id,name,cospar_id,updated_at);
 INSERT INTO sb_reference VALUES(42,'uid','BOOK','2000-001A','t4');
 CREATE TABLE sb_status(spacebook_id,has_covariance_plot,updated_at);
 INSERT INTO sb_status VALUES('uid',0,'t5');
 CREATE TABLE object_physics(norad_id,adopted_mass_kg,hbr_mean_m);
 INSERT INTO object_physics VALUES(42,5,5);
 CREATE TABLE sb_details(norad_id,spacebook_id,gcat_parent);
 INSERT INTO sb_details VALUES(42,'uid','P');")?;
    let wide = Connection::open_in_memory()?;
    wide.execute_batch(
        "CREATE TABLE wide_override(id,field,source);
 INSERT INTO wide_override VALUES(42,'name','keeptrack'),(42,'mass_kg','keeptrack')",
    )?;
    Ok((db, wide))
}
#[test]
fn combines_without_conflating() -> Result<()> {
    let (db, w) = fixture()?;
    db.execute_batch("PRAGMA query_only=ON")?;
    let out = lookup(&db, Some(&w), 42)?;
    assert_eq!(out, lookup(&db, Some(&w), 42)?);
    assert_eq!(out["selected_providers"].as_array().unwrap().len(), 4);
    assert_eq!(out["unused_preferences"]["mass_kg"], "keeptrack");
    let filtered = query::find_filtered(&db, Some(&w), 42, &|key| key == "name")?.unwrap();
    assert_eq!(filtered["fields"]["name"], out["fields"]["name"]);
    assert_eq!(filtered["selected_providers"], json!(["keeptrack"]));
    assert_eq!(filtered["unused_preferences"], json!({}));
    assert_eq!(filtered["differing_fields"], 1);
    assert_eq!(filtered["review_fields"], 1);
    let f = &out["fields"];
    let views = &out["enrichment"]["providers"];
    let original = views["space-track"]["native"]["name"].as_u64().unwrap() as usize;
    assert_eq!(f["name"]["evidence"][original]["value"], "TRACK");
    assert_eq!(views["spacebook"]["filled"]["inclination_deg"], 0);
    assert_eq!(views["spacebook"]["native"]["has_covariance_plot"], 0);
    assert_eq!(views["keeptrack"]["extended"]["mass_kg"], 0);
    assert!(
        out["enrichment"]["missing"]
            .as_array()
            .unwrap()
            .contains(&json!("adopted_mass_kg"))
    );
    for (key, value) in [
        ("inclination_deg", "0"),
        ("has_covariance_plot", "0"),
        ("gcat_parent", "P"),
        ("name", "KT"),
        ("mass_kg", "80"),
        ("launch_mass_kg", "100"),
        ("decay_date", "2020-10-02"),
        ("predicted_decay_date", "2020-10-05"),
        ("launch_vehicle", "LV"),
        ("mission", "mission"),
    ] {
        assert_eq!(f[key]["value"], value, "{key}");
    }
    assert_eq!(f["name"]["reason"], "manual");
    assert_eq!(f["name"]["differs"], true);
    assert_eq!(f["name"]["evidence"].as_array().unwrap().len(), 4);
    assert_eq!(f["mass_kg"]["unit"], "kg");
    assert_eq!(f["purpose"]["evidence"][0]["observed_at"], "t2");
    assert_eq!(f["purpose"]["evidence"][0]["path"], "purpose");
    assert_eq!(
        f["adopted_mass_kg"]["evidence"][0]["excluded"],
        "placeholder"
    );
    assert!(f["adopted_mass_kg"]["value"].is_null());
    assert!(lookup(&db, None, 0).is_err());
    assert!(lookup(&db, None, 43).is_err());
    Ok(())
}
#[test]
fn fill_audit_requires_a_matching_row_and_column() -> Result<()> {
    let (db, _) = fixture()?;
    let read = || lookup(&db, None, 42);
    let first = read()?;
    let audit = &first["enrichment"]["audit"]["spacebook"];
    assert_eq!(audit["unverified"]["inclination_deg"], "space-track");
    assert!(audit["confirmed"]["inclination_deg"].is_null());
    assert!(
        audit["missing"]
            .as_array()
            .unwrap()
            .contains(&json!("adopted_mass_kg"))
    );
    db.execute_batch("ALTER TABLE sb_reference ADD COLUMN inclination_deg")?;
    let next = read()?;
    let audit = &next["enrichment"]["audit"]["spacebook"];
    assert_eq!(audit["confirmed"]["inclination_deg"], "space-track");
    assert!(audit["unverified"]["inclination_deg"].is_null());
    db.execute_batch("UPDATE sb_reference SET inclination_deg=0")?;
    let native = read()?;
    assert!(native["enrichment"]["audit"]["spacebook"]["confirmed"]["inclination_deg"].is_null());
    assert!(
        native["enrichment"]["providers"]["spacebook"]["native"]["inclination_deg"].is_number()
    );
    Ok(())
}
#[test]
fn ambiguity_is_retained_and_never_selected() -> Result<()> {
    let (db, w) = fixture()?;
    db.execute_batch(
        "UPDATE keeptrack_object SET cospar_id='2000-001B';
 INSERT INTO discos_objects SELECT * FROM discos_objects;
 UPDATE sb_details SET spacebook_id='other'",
    )?;
    let v = lookup(&db, Some(&w), 42)?;
    assert_eq!(
        v["quarantine"],
        json!({"keeptrack":"cospar_conflict","discos":"duplicate_rows","spacebook":"source_id_conflict"})
    );
    assert_eq!(
        v["fields"]["mass_kg"]["evidence"].as_array().unwrap().len(),
        2
    );
    assert_eq!(v["fields"]["mass_kg"]["reason"], "excluded");
    for site in ["discos", "spacebook", "keeptrack"] {
        assert!(v["enrichment"]["audit"].get(site).is_none());
        assert_eq!(
            v["enrichment"]["providers"][site],
            json!({"state":"quarantined","native":{},"filled":{},"extended":{}})
        );
    }
    assert_eq!(v["fields"]["name"]["value"], "TRACK");
    assert_eq!(v["unused_preferences"]["name"], "keeptrack");
    db.execute_batch("DELETE FROM space_track_satcat;UPDATE sb_details SET spacebook_id='uid'")?;
    let v = lookup(&db, None, 42)?;
    assert_eq!(v["selected_fields"], 0);
    Ok(())
}
#[test]
#[ignore = "requires the local Spacebook snapshot and Space-Track SATCAT"]
fn observed_object() -> Result<()> {
    let db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    for id in [25544, 20580, 44714, 1] {
        let out = lookup(&db, None, id)?;
        assert_eq!(out["quarantine"], json!({}), "{id}");
        let fields = &out["fields"];
        let name = db.query_row(
            "SELECT sat_name FROM space_track_satcat WHERE norad_id=?",
            [id],
            |r| r.get::<_, String>(0),
        )?;
        assert_eq!(fields["name"]["value"], name);
        let status=db.query_row("SELECT spacebook_status FROM sb_status JOIN sb_reference ON spacebook_id=comspoc_id WHERE norad_id=?",[id],|r|r.get::<_,String>(0))?;
        assert_eq!(fields["spacebook_status"]["value"], status);
        for field in fields.as_object().unwrap().values() {
            if let Some(i) = field["selected_index"].as_u64() {
                let evidence = &field["evidence"][i as usize];
                assert_eq!(field["value"], evidence["value"]);
                assert!(evidence["excluded"].is_null());
            }
        }
    }
    Ok(())
}
