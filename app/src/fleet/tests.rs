use super::*;
#[cfg(feature = "http")]
#[test]
#[ignore = "run from repository root with local public GP and EOP archives"]
fn five_minute_display_check() -> Result<()> {
    use crate::{
        frames::display::forecast,
        propagation::{State, norm},
    };
    let db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    let anchor = observed(&db)?.ok_or("no anchor")?;
    let now = DateTime::from_timestamp(crate::store::now_ms()? / 1000, 0).unwrap();
    let end = now + Duration::seconds(300);
    let (initial, issued) = forecast(&db, now, anchor)?;
    let (final_frame, _) = forecast(&db, end, anchor)?;
    assert!(
        crate::frames::Orientation::default()
            .at(&db, now.timestamp_millis())
            .is_err()
    );
    let axes = initial.axes(false);
    let fixed = initial.axes(true);
    let apply = |m: [[f64; 3]; 3], v: [f64; 3]| -> [f64; 3] {
        std::array::from_fn(|i| (0..3).map(|j| m[i][j] * v[j]).sum())
    };
    let (s, c) = (-7.292115e-5_f64 * 300.).sin_cos();
    let mut q = db.prepare(&query(&db, false, true)?.ok_or("no GP")?)?;
    let mut rows = q.query([""])?;
    let mut errors = vec![];
    let mut eligible = 0;
    while let Some(r) = rows.next()? {
        let gp = match selected(r, end, now) {
            Ok((epoch, _)) => elements(r, epoch, 0)?,
            Err(_) => match alternate(r, end, now) {
                Some(v) => v,
                None => continue,
            },
        };
        eligible += 1;
        if eligible % 31 != 0 {
            continue;
        }
        let (Ok(a), Ok(b)) = (project(&gp, now, &initial), project(&gp, end, &final_frame)) else {
            continue;
        };
        let state = State {
            r: apply(axes, a.metres.map(|v| v as f64 / 1000.)),
            v: a.inertial_cm_s.map(|v| v as f64 / 100000.),
        };
        let [x, y, z] = apply(fixed, state.propagate(300., 10.)?.r);
        let p = [x * c - y * s, x * s + y * c, z];
        let delta = norm(std::array::from_fn(|i| {
            ((p[i] / 6378.137) as f32 as f64) * 6378137. - f64::from(b.metres[i])
        }));
        errors.push(delta);
    }
    assert!(errors.len() > 500);
    errors.sort_by(f64::total_cmp);
    let n = errors.len();
    eprintln!(
        "epoch={now} issued={issued} n={n} p50_m={} p95_m={} max_m={}",
        errors[n / 2],
        errors[(95 * n).div_ceil(100) - 1],
        errors[n - 1]
    );
    assert!(errors[n - 1] < 1000.);
    Ok(())
}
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
            |_, _, _, _| {}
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
#[test]
fn numeric_only_orbit_requires_exact_epoch() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE space_track_gp(norad_id,name,epoch,line1,line2);
INSERT INTO space_track_gp VALUES(123456789,'example','2025-01-01T00:00:00Z','','');
CREATE TABLE space_track_omm(norad_id,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar);
INSERT INTO space_track_omm VALUES(123456789,'2025-01-01T00:00:00Z',15.5,0.001,51.6,30.,40.,50.,0,0.0001);")?;
    let sql = query(&db, true, true)?.unwrap();
    let t = "2025-01-01T00:00:00Z".parse()?;
    let get = || db.query_row(&sql, [""], |r| Ok(selected(r, t, t)));
    let (_, Some(elements)) = get()?.unwrap() else {
        panic!()
    };
    assert_eq!(elements.norad_id, 123456789);
    assert_eq!(elements.bstar, 0.0001);
    db.execute(
        "UPDATE space_track_omm SET epoch='2025-01-02T00:00:00Z'",
        [],
    )?;
    assert_eq!(get()?.unwrap_err(), Outcome::Failed);
    Ok(())
}

#[test]
fn epoch_cutoff_and_source_fallback() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../public.sql"))?;
    db.execute_batch("CREATE TABLE space_track_gp(norad_id,name,epoch,line1,line2);
        INSERT INTO space_track_gp VALUES(5,'example','2025-01-02T00:00:00.000000001Z','','');
        CREATE TABLE space_track_omm(norad_id,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar);
        INSERT INTO space_track_omm VALUES(5,'2025-01-02T00:00:00.000000001Z',15.5,0.001,51.6,30.,40.,50.,0,0.0001);
        INSERT INTO ct_gp(norad,name,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar)
        VALUES(5,'open','2025-01-02T00:00:00Z',15.5,0.001,51,1,2,3,0,0);")?;
    let instant = "2025-01-01T00:00:00Z".parse::<DateTime<Utc>>()?;
    let cutoff = instant + Duration::days(1);
    let sql = query(&db, true, true)?.unwrap();
    let get = |now| db.query_row(&sql, [""], |r| Ok(selected(r, instant, now)));
    assert!(get(cutoff)?.unwrap().1.is_none());
    assert!(get(cutoff + Duration::nanoseconds(1))?.unwrap().1.is_some());
    assert_eq!(
        get(cutoff - Duration::nanoseconds(1))?.unwrap_err(),
        Outcome::Future
    );
    db.execute_batch("UPDATE ct_gp SET epoch='2025-01-02T00:00:00.000000001Z'")?;
    assert!(get(cutoff + Duration::nanoseconds(1))?.unwrap().1.is_some());
    db.execute_batch("UPDATE ct_gp SET epoch='2025-01-09T00:00:00Z'")?;
    assert!(get(instant + Duration::days(9))?.unwrap().1.is_some());
    db.execute_batch("UPDATE ct_gp SET epoch='2024-12-24T00:00:00Z'")?;
    assert_eq!(get(cutoff)?.unwrap_err(), Outcome::Stale);
    Ok(())
}

#[test]
fn future_and_back_propagated_counts_are_distinct() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../public.sql"))?;
    db.execute_batch("CREATE TABLE environment_snapshot(source,last_observed);
    INSERT INTO environment_snapshot VALUES('CelesTrak EOP CSV','2025-01-02');
    CREATE TABLE earth_orientation(mjd INTEGER,x_arcsec,y_arcsec,dx_arcsec,dy_arcsec,ut1_utc_s,lod_s,dat_s);
    INSERT INTO earth_orientation VALUES(60676,0,0,0,0,0,0,37),(60677,0,0,0,0,0,0,37);
    INSERT INTO ct_gp(norad,name,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar) VALUES
    (1,'a','2025-01-01T12:00:00Z',15.5,0.001,51,1,2,3,0,0),
    (2,'b','2025-01-01T12:00:00.001Z',15.5,0.001,51,1,2,3,0,0),
    (3,'c','2025-01-01T00:00:00Z',15.5,0.001,51,1,2,3,0,0);")?;
    let instant = "2025-01-01T00:00:00Z".parse::<DateTime<Utc>>()?;
    let tr = crate::frames::Orientation::default().at(&db, instant.timestamp_millis())?;
    let mut c = Coverage {
        cutoff: Cutoff(instant + Duration::hours(12)),
        ..Default::default()
    };
    let sql = query(&db, false, true)?.unwrap();
    let mut ids = vec![];
    c.scan(
        &mut db.prepare(&sql)?.query([""])?,
        true,
        instant,
        &tr,
        10,
        |id, _, _, _| ids.push(id),
    )?;
    assert_eq!(ids, [1, 3]);
    assert_eq!(
        (
            c.counts.total(),
            c.counts.shown,
            c.counts.future,
            c.counts.back_propagated
        ),
        (3, 2, 1, 1)
    );
    assert_eq!(c.classes[3].report(), c.counts.report());
    Ok(())
}
