use super::*;
const OLD:&str="CREATE TABLE master_object(name,norad_id,cospar_id,object_class,country,launch_date,launch_site,decay_date,mass_kg,hard_body_radius_m,cross_section_avg_m2,span_m,ballistic_coefficient,rcs_size,manufacturer,bus,orbit_type);
INSERT INTO master_object(name,norad_id,object_class,mass_kg,decay_date) VALUES('a',1,'Payload',2,NULL),('b',2,'Unknown',NULL,''),('c',3,'Debris',1,'2020');
CREATE TABLE master_conflict(field);INSERT INTO master_conflict VALUES('name'),('name');
CREATE TABLE satcat(norad_id,name);INSERT INTO satcat VALUES(1,'a');
CREATE TABLE space_track_satcat(norad_id);CREATE TABLE discos_objects(norad_id);CREATE TABLE object_physics(norad_id);CREATE TABLE object_launch_info(norad_id);";

#[test]
fn historical_counts_and_round_trip() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let out = dir.path().join("legacy.sqlite");
    let db = Connection::open_in_memory()?;
    db.execute_batch(OLD)?;
    let a = report::legacy(&db)?;
    assert_eq!(a["all"]["objects"], 3);
    assert_eq!(a["all"]["fields"].as_object().unwrap().len(), 17);
    assert_eq!(a["all"]["fields"]["object_class"]["available"], 2);
    assert_eq!(a["no_decay_report"]["missing_physics"]["total"], 2);
    assert_eq!(a["tables"]["satcat"], 1);
    assert_eq!(a["conflicts"]["name"], 2);
    export(&db, &out, true, false)?;
    assert_eq!(report::legacy(&diagnostics::open(&out)?)?, a);
    db.execute_batch("ALTER TABLE master_object ADD COLUMN ocm_body")?;
    assert!(schema::plan(&db, true).is_err());
    Ok(())
}

#[test]
fn registered_only_and_same_count_tamper() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let out = dir.path().join("copy.sqlite");
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE satcat(norad_id,name,ocm,decay_date);
    INSERT INTO satcat(rowid,norad_id,name) VALUES(55,42,'alpha');
    CREATE TABLE space_track_gp(norad_id,epoch,line1,line2);
    CREATE TABLE operators(email);
    CREATE TABLE object_physics(norad_id,adopted_mass_kg,hbr_mean_m);
    INSERT INTO object_physics VALUES(42,22,1);",
    )?;
    export(&db, &out, false, false)?;
    export(&db, &out, false, true)?;
    assert!(export(&db, &out, false, false).is_err());
    let dst = Connection::open(&out)?;
    assert!(!dst.table_exists(None, "operators")?);
    assert!(dst.prepare("SELECT ocm FROM satcat").is_err());
    assert!(dst.prepare("SELECT line1 FROM space_track_gp").is_err());
    let r = report::union(&dst, None)?;
    assert_eq!(r, report::union(&db, None)?);
    assert!(r["leo"].is_null());
    assert_eq!(r["all"]["objects"], 1);
    assert_eq!(r["all"]["missing_physics"]["total"], 0);
    assert_eq!(
        dst.execute("UPDATE satcat SET name='beta' WHERE rowid=55", [])?,
        1
    );
    assert!(export(&db, &out, false, true).is_err());
    dst.execute_batch("UPDATE satcat SET name='alpha'; CREATE TABLE unrelated(x)")?;
    assert!(export(&db, &out, false, true).is_err());
    Ok(())
}

#[test]
fn broken_source_never_published() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let out = dir.path().join("copy.sqlite");
    let db = Connection::open_in_memory()?;
    assert!(export(&db, &out, false, false).is_err());
    db.execute_batch("CREATE TABLE satcat(norad_id INTEGER PRIMARY KEY) WITHOUT ROWID;")?;
    assert!(export(&db, &out, false, false).is_err());
    assert_eq!(dir.path().read_dir()?.count(), 0);
    std::fs::write(dir.path().join("copy.sqlite-wal"), "reserved")?;
    assert!(vacant(&out).is_err());
    assert!(!out.exists());
    Ok(())
}

#[test]
fn empty_and_unlinked_are_distinct_from_leo() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE discos_objects(discos_id,norad_id,mass);
    INSERT INTO discos_objects VALUES('u',NULL,1);
    CREATE TABLE ct_satcat(norad,center,orbit_type,decay,perigee,apogee);",
    )?;
    let r = report::union(&db, None)?;
    assert_eq!(r["leo"]["objects"], 0);
    assert_eq!(r["tables"]["discos_objects"]["unlinked_rows"], 1);
    assert!(r["all"]["fields"]["mass_kg"]["fraction"].is_null());
    Ok(())
}
const SOURCE: &str = "CREATE TABLE space_track_satcat(norad_id,sat_name,intl_des,period_min);
INSERT INTO space_track_satcat VALUES (42,'TRACK','2000-001A',91),(49,'OTHER',NULL,NULL);
CREATE TABLE keeptrack_object(norad_id,name,cospar_id,purpose);
INSERT INTO keeptrack_object VALUES (42,'KT','2000-001A','science');
CREATE TABLE satcat(norad_id,name,inclination);
INSERT INTO satcat VALUES (42,'BOOK',51);
CREATE TABLE ct_satcat(norad,center,orbit_type,decay,perigee,apogee);
INSERT INTO ct_satcat VALUES(42,'EA','ORB',NULL,501,560);";

fn request(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

#[test]
fn precise_preferences_and_stale_data() -> Result<()> {
    use spacesafety_catalogue::{Catalogue, Options, Scope};
    use std::ops::ControlFlow;
    let dir = tempfile::tempdir()?;
    let base = dir.path().join("base.sqlite");
    let out = dir.path().join("preferences.sqlite");
    let db = Connection::open(&base)?;
    db.execute_batch(SOURCE)?;
    let args = request("42 name satcat 42 purpose keeptrack_object 49 name space_track_satcat");
    assert_eq!(preferences::create(&db, &out, &args)?["applied"], 3);
    assert!(preferences::create(&db, &out, &args).is_err());
    let cat = Catalogue::open(&base)?.with_preferences(&out)?;
    let target = cat.get(42, false)?.unwrap();
    assert_eq!(target.object.value("name"), Some("BOOK"));
    assert_eq!(cat.find(42)?.unwrap()["fields"]["name"]["reason"], "manual");
    let stats = cat.visit(
        Options {
            scope: Scope::Leo,
            elements: false,
        },
        |e| {
            assert_eq!(e.preferences, &target.preferences);
            assert_eq!(e.object.value("name"), Some("BOOK"));
            assert!(e.object.fields["purpose"].manual);
            Ok(ControlFlow::Continue(()))
        },
    )?;
    assert_eq!(stats.visited, 1);
    assert_eq!(stats.preferences.applied, 2);
    assert_eq!(stats.preferences.outside_scope, 1);
    let choices = diagnostics::open(&out)?;
    let r = report::union(&db, Some(&choices))?;
    assert_eq!(r["leo"]["applied_preferences"]["purpose"], 1);
    assert_eq!(r["preferences"]["applied"], 3);
    db.execute_batch(
        "DELETE FROM satcat; DELETE FROM space_track_satcat WHERE norad_id=49;
        UPDATE keeptrack_object SET cospar_id='2000-002A'",
    )?;
    let r = report::union(&db, Some(&choices))?;
    assert_eq!(r["preferences"]["missing_object"], 1);
    assert_eq!(r["preferences"]["unused"], 2);
    assert_eq!(r["leo"]["unused_preferences"]["name"], 1);
    assert_eq!(
        cat.find(42)?.unwrap()["unused_preferences"]
            .as_object()
            .unwrap()
            .len(),
        2
    );
    Ok(())
}

#[test]
fn invalid_selections_leave_no_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Connection::open_in_memory()?;
    db.execute_batch(SOURCE)?;
    db.execute_batch("UPDATE keeptrack_object SET name='UNKNOWN'")?;
    for text in [
        "42 name keeptrack_object",
        "42 mass_kg keeptrack_object",
        "42 name satcat 42 name satcat",
        "41 name satcat",
        "42 inclination_deg satcat 42 period_min space_track_satcat",
        "42 name",
        "42 name missing",
        "0 name satcat",
    ] {
        assert!(
            preferences::create(&db, &dir.path().join("out.sqlite"), &request(text)).is_err(),
            "{text}"
        );
        assert_eq!(dir.path().read_dir()?.count(), 0);
    }
    Ok(())
}

#[test]
fn legacy_preferences_agree_and_duplicates_fail() -> Result<()> {
    use spacesafety_catalogue::query;
    let db = Connection::open_in_memory()?;
    db.execute_batch(SOURCE)?;
    let w = Connection::open_in_memory()?;
    w.execute_batch("CREATE TABLE wide_override(id,field,source);
    INSERT INTO wide_override VALUES(3,'name','sbsup'),(42,'name','keeptrack'),(42,'mass_kg','keeptrack')")?;
    let r = report::union(&db, Some(&w))?;
    assert_eq!(
        r["preferences"],
        json!({"applied":1,"unused":1,"missing_object":1,"outside_scope":0})
    );
    assert_eq!(
        query::lookup(&db, Some(&w), 42)?["fields"]["name"]["value"],
        "KT"
    );
    w.execute_batch("INSERT INTO wide_override VALUES (42,'name','spacetrack')")?;
    assert!(query::lookup(&db, Some(&w), 42).is_err());
    assert!(report::union(&db, Some(&w)).is_err());
    Ok(())
}
