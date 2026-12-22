use super::*;
#[test]
fn no_snapshot_and_exact_window() -> Result<()> {
    let db = Connection::open_in_memory()?;
    assert!(observed(&db)?.is_none());
    db.execute_batch(
        "CREATE TABLE environment_snapshot(source,last_observed);
        INSERT INTO environment_snapshot VALUES('CelesTrak EOP CSV','2025-01-02');",
    )?;
    db.execute_batch("CREATE TABLE earth_orientation(mjd INTEGER,x_arcsec,y_arcsec,dx_arcsec,dy_arcsec,ut1_utc_s,lod_s,dat_s);
    INSERT INTO earth_orientation VALUES(60676,0,0,0,0,0,0,37),(60677,0,0,0,0,0,0,37);")?;
    assert!(query(&db, false, false)?.is_none());
    db.execute_batch(include_str!("../public.sql"))?;
    db.execute_batch("DROP TABLE ct_gp;
        INSERT INTO ct_satcat(norad,name,center,orbit_type,perigee,apogee,kind) VALUES (1,'a','EA','ORB',410,420,'PAY'),(2,'b','EA','ORB',403,430,'DEB');")?;
    let dt = "2025-01-01T23:59:59Z".parse::<DateTime<Utc>>()?;
    let tr = crate::frames::Orientation::default().at(&db, dt.timestamp_millis())?;
    let inspect = || -> Result<Coverage> {
        let mut result = Coverage::default();
        let sql = query(&db, false, false)?.unwrap();
        assert!(!sql.contains("space_track"));
        assert!(result.scan(
            &mut db.prepare(&sql)?.query([""])?,
            false,
            dt,
            &tr,
            10,
            |_, _, _| {}
        )?);
        Ok(result)
    };
    assert_eq!(inspect()?.counts.missing, 2);
    db.execute_batch(include_str!("../public.sql"))?;
    db.execute_batch("INSERT INTO ct_gp(norad,name,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar) VALUES
    (1,'a','2024-12-25T23:59:59Z',15.5,0.001,51,1,2,3,0,0),
    (2,'b','2025-01-08T23:59:59.001Z',15.5,0.001,51,1,2,3,0,0);")?;
    let c = inspect()?;
    assert_eq!(c.classes[0].shown, 1);
    assert_eq!(c.classes[1].stale, 1);
    Ok(())
}
