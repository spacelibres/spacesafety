use super::*;
#[test]
fn joined_rows_are_distinct_and_private() {
    let db = super::super::tests::fixture();
    db.execute_batch(include_str!("../../../space_track/satcat.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../../space_track/launch_site.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../../../tests/merged.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../../discos.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../../keeptrack/catalogue.sql"))
        .unwrap();
    db.execute_batch("INSERT INTO ct_satcat(norad,name) VALUES(42,'OPEN');
        INSERT INTO discos_objects(discos_id,norad_id,name,mass,updated_at) VALUES('a',5,'D',24,'2025-01-02'),('b',6,'B',42,'2025-01-02'),('c',6,'C',30,'2025-01-02');
        INSERT INTO keeptrack_object(norad_id,cospar_id,name,manufacturer,fetched_at) VALUES(6,'X','KT','Factory','2025-01-02'),(0,'Y','PENDING',NULL,'2025-01-02');
        UPDATE discos_objects SET object_class='Rocket Fragmentation Debris';
        UPDATE keeptrack_object SET purpose='Radar imaging';
        PRAGMA query_only=ON").unwrap();
    let args = Words::new();
    let page = Page::parse("/browse", &args, "").unwrap();
    let data = page.collect_population(&db, None, true).unwrap();
    assert_eq!(data.total, 3);
    assert_eq!(
        data.rows.iter().map(|v| v.id).collect::<Vec<_>>(),
        vec![5, 6, 42]
    );
    assert_eq!(data.rows[0].mass, Some(24.));
    assert_eq!(data.rows[0].fields[5], "ROCKET FRAGMENT");
    assert_eq!(data.rows[1].fields[6], "earth-observation");
    assert_eq!(data.rows[1].mass, None);
    assert_eq!(data.rows[1].name, "KT");
    let public = page.collect_population(&db, None, false).unwrap();
    assert_eq!(public.total, 1);
    assert!(!page.render(&db).unwrap().contains("AUTH"));
    assert!(catalogue::anonymous(&db, 5).is_err());
}
#[test]
fn authorized_intersection() {
    let db = super::super::tests::fixture();
    let wide = Connection::open_in_memory().unwrap();
    let args = Words::new();
    let p = Page::parse("/statistics", &args, "").unwrap();
    assert_eq!(
        p.population_page(&db, Some(&wide), true).unwrap_err().0,
        503
    );
    db.execute_batch("CREATE TABLE object_classification(norad_id INTEGER PRIMARY KEY,regime,object_class,constellation,country,class_detail,purpose_group);
    INSERT INTO object_classification VALUES(1,'LEO','PAYLOAD','private','US','sat','science'),(3,'LEO','DEBRIS','private',NULL,NULL,NULL),(4,'LEO','PAYLOAD',NULL,NULL,NULL,NULL),(6,'LEO','UNKNOWN',NULL,NULL,NULL,NULL);
    PRAGMA query_only=ON").unwrap();
    wide.execute_batch("CREATE TABLE catalogue_wide(norad_id INTEGER PRIMARY KEY,name__spacetrack,name__spacebook,name__discos,name__keeptrack,name__sbsup,launch_date__spacetrack,decay_date__spacetrack,mass_kg__discos,mass_kg__spacebook);
    INSERT INTO catalogue_wide VALUES(1,'A',NULL,NULL,NULL,NULL,'2021',NULL,20,99),(2,'skipped',NULL,NULL,NULL,NULL,NULL,NULL,90,NULL),(3,'B',NULL,NULL,NULL,NULL,'2022','2023',NULL,10),(4,'C',NULL,NULL,NULL,NULL,NULL,NULL,-1,NULL);
    PRAGMA query_only=ON").unwrap();
    let mut d = p.population_data(&db, Some(&wide)).unwrap();
    assert_eq!((d.total, d.orbit, d.leo), (3, 2, 2));
    assert_eq!(render::median(d.mass.get_mut("LEO").unwrap()), 15.);
    assert!(!p.render(&db).unwrap().contains("private"));
}
#[test]
fn linked_counts() {
    let db = super::super::tests::fixture();
    db.execute_batch(
        "WITH RECURSIVE n(i) AS(VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<55)
    INSERT INTO ct_satcat(norad,name,kind,owner,launch,center,orbit_type,perigee,apogee)
    SELECT i,'ONEWEB-'||i,'PAY','A&B','2024-01-01','EA','ORB',200,400 FROM n;
    UPDATE ct_satcat SET kind='DEB',name='<script>' WHERE norad=1;
    UPDATE ct_satcat SET decay='2025-01-01' WHERE norad=2;
    UPDATE ct_satcat SET apogee=2000 WHERE norad=3;
    UPDATE ct_satcat SET center='SU' WHERE norad=4;
    UPDATE ct_satcat SET orbit_type='ESC' WHERE norad=5;
    INSERT INTO sl_index VALUES(1,'duplicate'),(99,'no heights');
    PRAGMA query_only=ON",
    )
    .unwrap();
    let args = lists::Query::parse(
        "regime=LEO&objectClass=PAYLOAD&orbits=1&country=A%26B&launchYear=2024",
    )
    .unwrap()
    .0;
    let p = Page::parse("/browse", &args, "").unwrap();
    let data = p.population_data(&db, None).unwrap();
    assert_eq!((data.total, data.orbit, data.leo), (50, 50, 50));
    assert_eq!(data.facets[0]["HEO"], 1);
    assert_eq!(data.facets[1]["DEBRIS"], 1);
    assert_eq!(data.rows[0].id, 6);
    let html = p.shell(p.render(&db).unwrap());
    assert!(html.contains("country=A%26B") && html.contains("value=\"A&amp;B\""));
    let args = Words::new();
    let p = Page::parse("/statistics", &args, "").unwrap();
    let d = p.population_data(&db, None).unwrap();
    assert_eq!((d.total, d.orbit, d.leo), (56, 52, 51));
    assert_eq!(d.groups[0][NA], 2);
    assert_eq!(d.cross[0]["PAYLOAD"]["LEO"], 52);
    assert!(d.mass.is_empty());
    let p = Page::parse("/browse", &args, "").unwrap();
    let html = p.render(&db).unwrap();
    assert!(html.contains("&lt;script&gt;") && !html.contains("<script"));
    let a = Words::from([("page".to_owned(), "2".into())]);
    let p = Page::parse("/browse", &a, "").unwrap();
    let d = p.population_data(&db, None).unwrap();
    assert_eq!((d.rows.len(), d.rows[5].id), (6, 99));
    for bad in [
        "orbits=true",
        "regime=bad",
        "objectClass=X",
        "launchYear=123",
        "country=%00",
    ] {
        let args = lists::Query::parse(bad).unwrap().0;
        assert!(Page::parse("/statistics", &args, "").is_err())
    }
}
#[test]
#[ignore = "requires local public SATCAT"]
fn observed_bands() {
    let mut db = database(false).unwrap();
    let tx = db.transaction().unwrap();
    let a = Words::new();
    let p = Page::parse("/statistics", &a, "").unwrap();
    let d = p.population_data(&tx, None).unwrap();
    let count = |sql: &str| tx.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap() as usize;
    assert_eq!(
        d.total,
        count(
            "SELECT count(*) FROM (SELECT norad FROM ct_satcat UNION SELECT norad FROM ct_gp UNION SELECT norad FROM sl_index)"
        )
    );
    let filter = "SELECT count(*) FROM ct_satcat WHERE center='EA' AND orbit_type='ORB' AND coalesce(decay,'')=''";
    assert_eq!(d.orbit, count(filter));
    assert_eq!(
        d.leo,
        count(&format!(
            "{filter} AND perigee>=0 AND apogee>=perigee AND apogee>0 AND apogee<2000"
        ))
    );
    assert!(d.leo > 0);
    let a = lists::Query::parse("regime=LEO&orbits=1").unwrap().0;
    assert_eq!(
        Page::parse("/browse", &a, "")
            .unwrap()
            .population_data(&tx, None)
            .unwrap()
            .total,
        d.leo
    );
    eprintln!("total={} orbit={} leo={}", d.total, d.orbit, d.leo);
}
