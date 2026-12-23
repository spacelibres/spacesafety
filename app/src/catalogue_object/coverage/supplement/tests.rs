use super::*;

#[test]
fn combined_gaps_and_limits() -> Result<()> {
    let db = Connection::open_in_memory()?;
    let mut q = Queue::default();
    let mut opt = Options::parse(&["--leo".into(), "--limit".into(), "1".into()])?;
    assert!(input::leo(&db, &mut q, &opt, 0).is_err());
    db.execute_batch("CREATE TABLE ct_satcat(norad,center,orbit_type,decay,perigee,apogee);
    INSERT INTO ct_satcat SELECT value,'EA','ORB',NULL,400,CASE value WHEN 6 THEN 2000 ELSE 500 END FROM
     (SELECT 1 value UNION SELECT 2 UNION SELECT 3 UNION SELECT 4 UNION SELECT 5 UNION SELECT 6);
    CREATE TABLE space_track_satcat(norad_id,sat_name,object_type,launch,decay);
    INSERT INTO space_track_satcat VALUES (1,'ISS','PAYLOAD','1998-11-20',NULL),
    (2,'STARLINK-1','PAYLOAD','2025-06-12',NULL),(3,'OTHER','PAYLOAD',NULL,NULL),
    (4,'ISS DEB','DEBRIS',NULL,NULL),(5,'HST','PAYLOAD',NULL,'2000-01-01'),(6,'GPS','PAYLOAD',NULL,NULL);
    CREATE TABLE keeptrack_object(norad_id,manufacturer,bus,shape,launch_mass_kg);
    INSERT INTO keeptrack_object VALUES(2,'M','?','cube',123);
    CREATE TABLE object_physics(norad_id,adopted_mass_kg,hbr_mean_m);
    INSERT INTO object_physics VALUES(2,5,5),(1,124,4);
    PRAGMA query_only=ON;")?;
    let now = 1797984000000;
    input::leo(&db, &mut q, &opt, now)?;
    assert_eq!(
        (q.payloads, q.debris, q.conflicting_decay, q.eligible),
        (3, 1, 1, 2)
    );
    assert_eq!(q.by_field["mass_kg"], 2);
    let rows = q.ranked.into_values().collect::<Vec<_>>();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].norad_id, 2);
    assert_eq!(rows[0].missing, ["bus", "mass_kg"]);
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("out.json");
    export(&path, &rows)?;
    assert!(export(&path, &[]).is_err());
    assert!(export(&dir.path().join("db.sqlite"), &rows).is_err());
    let list: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    assert_eq!(list[0]["noradId"], 2);
    opt.any_name = true;
    opt.fields = vec!["mass_kg"];
    let mut q = Queue::default();
    input::leo(&db, &mut q, &opt, now)?;
    assert_eq!(q.eligible, 3);
    Ok(())
}

#[test]
fn historical_queue() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE catalogue_wide(norad_id INTEGER PRIMARY KEY,name__spacetrack,name__spacebook,name__discos,cospar_id__spacetrack,object_class__spacetrack,country__spacetrack,launch_date__spacetrack,manufacturer__spacebook,bus__spacebook,shape__discos,mass_kg__discos,mass_kg__spacebook,decay_date__spacetrack);
INSERT INTO catalogue_wide VALUES
(1,'STARLINK-1',NULL,NULL,'2025-001A','PAYLOAD','US','2025-06-21',NULL,NULL,NULL,NULL,50,NULL),
(2,NULL,'OneWeb 2',NULL,NULL,'PAYLOAD','UK','2024-10-01','M','B','S',NULL,NULL,NULL),
(3,'ISS',NULL,NULL,NULL,'PAYLOAD',NULL,'1998-11-20',NULL,'B',NULL,50,NULL,NULL),
(4,'Other',NULL,NULL,NULL,'PAYLOAD',NULL,'2025-06-22',NULL,NULL,NULL,NULL,NULL,NULL),
(5,'ISS DEB',NULL,NULL,NULL,'DEBRIS',NULL,'2025-01-01',NULL,NULL,NULL,NULL,NULL,NULL),
(6,'NOAA',NULL,NULL,NULL,'PAYLOAD',NULL,'2020-01-01',NULL,NULL,NULL,NULL,NULL,'2024-02-03');")?;
    let mut q = Queue::default();
    let opt = Options::parse(&["--wide".into()])?;
    input::wide(&db, &mut q, &opt, 1797984000000)?;
    assert_eq!(
        q.ranked.values().map(|c| c.norad_id).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert_eq!(
        q.by_field,
        BTreeMap::from([
            ("manufacturer", 3),
            ("shape", 3),
            ("bus", 2),
            ("mass_kg", 2)
        ])
    );
    assert_eq!(q.debris, 1);
    for args in [
        ["--limit", "10001"],
        ["--fields", "no_such_key"],
        ["--wide", "--leo"],
    ] {
        assert!(Options::parse(&args.map(str::to_owned)).is_err());
    }
    Ok(())
}
