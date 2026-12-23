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
    let r = report::union(&dst)?;
    assert_eq!(r, report::union(&db)?);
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
    let r = report::union(&db)?;
    assert_eq!(r["leo"]["objects"], 0);
    assert_eq!(r["tables"]["discos_objects"]["unlinked_rows"], 1);
    assert!(r["all"]["fields"]["mass_kg"]["fraction"].is_null());
    Ok(())
}
