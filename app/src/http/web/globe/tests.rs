use super::*;

#[test]
fn scope_age_gaps_and_limits() {
    let db = super::super::tests::fixture();
    let args = Words::new();
    let page = Page::parse("/globe", &args, "").unwrap();
    assert!(page.globe(&db).unwrap().contains("EOP ·"));
    assert!(
        Page::parse(
            "/globe",
            &Words::from([("scope".into(), "other".into())]),
            ""
        )
        .is_err()
    );
    db.execute_batch("CREATE TABLE environment_snapshot(source,last_observed);
 INSERT INTO environment_snapshot VALUES('CelesTrak EOP CSV','2025-01-02');
 CREATE TABLE earth_orientation(mjd INTEGER,x_arcsec,y_arcsec,dx_arcsec,dy_arcsec,ut1_utc_s,lod_s,dat_s);
 INSERT INTO earth_orientation VALUES(60676,0,0,0,0,0,0,37),(60677,0,0,0,0,0,0,37);
 INSERT INTO ct_gp(norad,name,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar)
 VALUES(25544,'ISS','2025-01-01T00:00:00Z',15.5,0.001,51.6,5,30,90,0,0);
 INSERT INTO ct_gp(norad,name,epoch) VALUES(1,'old','2024-12-25T23:59:58Z'),(2,'invalid','bad');
 INSERT INTO ct_satcat(norad,name,center,perigee,apogee) VALUES(25544,'ISS','EA',410,420),(2,'high','EA',2100,2400);").unwrap();
    let dt = observed(&db).unwrap().unwrap();
    assert_eq!(dt.to_rfc3339(), "2025-01-01T23:59:59+00:00");
    let tr = crate::frames::Orientation::default()
        .at(&db, dt.timestamp_millis())
        .unwrap();
    let read = |q, all| Snapshot::read(&db, q, all, dt, &tr);
    let all = read("", true).unwrap();
    assert_eq!((all.total(), all.stale, all.failed), (3, 1, 1));
    assert_eq!(read("", false).unwrap().total(), 1);
    assert_eq!(
        read("iss", true).unwrap().layers(),
        read("25544", true).unwrap().layers()
    );
    let html = page.globe(&db).unwrap();
    assert!(html.contains("data-fleet='[[25544,"));
    assert_eq!(html, page.globe(&db).unwrap());
    db.execute_batch("WITH RECURSIVE n(x) AS (VALUES(100000) UNION ALL SELECT x+1 FROM n WHERE x<150000) INSERT INTO ct_gp(norad,name,epoch) SELECT x,'missing','bad' FROM n").unwrap();
    assert!(read("missing", true).is_err());
    db.execute_batch("DELETE FROM earth_orientation WHERE mjd=60677")
        .unwrap();
    assert!(!page.globe(&db).unwrap().contains("data-fleet"));
}

#[test]
#[ignore = "requires local GP, SATCAT and observed EOP"]
fn observed_multi_constellation() {
    let db = database(false).unwrap();
    for (q, all) in [("", false), ("", true), ("ONEWEB", false), ("25544", true)] {
        let args = Words::from([
            ("scope".into(), if all { "all" } else { "leo" }.into()),
            ("q".into(), q.into()),
        ]);
        let p = Page::parse("/globe", &args, "").unwrap();
        let html = p.shell(p.globe(&db).unwrap());
        assert!(html.contains("data-fleet='[["), "{q}");
        assert!(html.len() < 3 * 1024 * 1024);
    }
}
