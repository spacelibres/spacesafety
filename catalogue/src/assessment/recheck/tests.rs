use super::*;
#[test]
#[ignore = "requires a local read-only catalogue with Spacebook GP and future CDMs"]
fn compare_dense_grid() -> crate::Result<()> {
    let mut db = Connection::open_with_flags(
        std::env::var("SPACE_SAFETY_DB")?,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let tx = db.transaction()?;
    let at = Time::from_timestamp_millis(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis() as i64,
    )
    .unwrap();
    let report = crate::assessment::read(&tx, at.timestamp_millis())?;
    let cdm = report.cdm.unwrap();
    let (event, result) = cdm
        .shortlist
        .iter()
        .find_map(|e| {
            e.cross_check
                .estimates
                .iter()
                .find(|v| v.sources.contains(&"Spacebook"))
                .map(|v| (e, v))
        })
        .unwrap();
    let mut stmt=tx.prepare("SELECT c.intl,g.intl,g.epoch,g.motion,g.eccentricity,g.inclination,g.raan,g.argp,g.anomaly,g.ephemeris,g.bstar FROM sb_omm g JOIN ct_satcat c USING(norad) WHERE g.norad=?")?;
    let [a, b] = event
        .ids
        .map(|id| Orbit::from_gp(&elements(&mut stmt, id, at, event.tca).unwrap()).unwrap());
    let mut best = (f64::INFINITY, 0);
    for ms in -120000..=120000 {
        let utc = event.tca + Duration::milliseconds(ms);
        let p = a.at_utc(utc, Frame::Teme).unwrap().position_km;
        let q = b.at_utc(utc, Frame::Teme).unwrap().position_km;
        let d = (0..3).map(|i| (p[i] - q[i]).powi(2)).sum::<f64>().sqrt();
        if d < best.0 {
            best = (d, ms)
        }
    }
    println!(
        "{:?} grid={best:?} refined=({}, {})",
        event.ids, result.miss_km, result.offset_s
    );
    assert!((best.1 as f64 - result.offset_s * 1000.).abs() <= 1.);
    assert!(
        best.0 + 1e-8 >= result.miss_km
            && best.0 - result.miss_km <= result.speed_km_s * 0.001 + 1e-6
    );
    Ok(())
}
use crate::{Result, assessment::read};
#[test]
fn search_edges_and_failure() {
    assert_eq!(
        minimum(|x| Ok((x - 2_172_839).unsigned_abs() as f64)),
        Ok(2_172_839)
    );
    assert_eq!(
        minimum(|x| Ok((x + 119_567_823).unsigned_abs() as f64)),
        Ok(-119_567_823)
    );
    assert_eq!(
        minimum(|x| Ok((120_000_000 - x) as f64)),
        Err(Gap::Boundary)
    );
    assert_eq!(minimum(|_| Ok(0.)), Err(Gap::Boundary));
    assert_eq!(minimum(|_| Err(Gap::Invalid)), Err(Gap::Invalid));
}

#[test]
fn whole_pairs_only() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE ct_satcat(norad INTEGER PRIMARY KEY,name,kind,center,orbit_type,decay,perigee,apogee,intl);
    INSERT INTO ct_satcat VALUES(1,'A','PAY','EA','ORB',NULL,500,510,'2020-001A'),(2,'B','DEB','EA','ORB',NULL,500,510,'2020-002B');
    CREATE TABLE space_track_cdm_public(cdm_id,sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency);
    INSERT INTO space_track_cdm_public VALUES(1,2,1,'2026-01-02T00:00:01Z',0.3,NULL,NULL,1);
    CREATE TABLE ct_gp(norad,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar);
    INSERT INTO ct_gp VALUES
    (1,'2020-001A','2026-01-02T00:00:00Z',15.1,0.0001,50.,0.,0.,0.,0,0.),
    (2,'2020-002B','2026-01-02T00:00:00Z',15.1,0.0001,110.,0.,0.,0.,0,0.);
    CREATE TABLE sb_omm AS SELECT * FROM ct_gp;")?;
    let now = "2026-01-02T00:00:00Z".parse::<Time>()?;
    let run = || -> Result<CrossCheck> {
        let report = read(&db, now.timestamp_millis())?.cdm.unwrap();
        let e = &report.shortlist[0];
        assert_eq!(e.pc, None);
        assert_eq!(e.miss_km, Some(0.3));
        assert_eq!(
            e.cross_check.estimates.len(),
            report.earliest.unwrap().cross_check.estimates.len()
        );
        Ok(e.cross_check.clone())
    };
    let check = run()?;
    assert_eq!(check.estimates.len(), 1);
    let v = &check.estimates[0];
    assert_eq!(v.sources, ["CelesTrak", "Spacebook"]);
    assert_eq!(check.gaps["Space-Track"], Gap::Missing);
    assert!((v.offset_s + 1.).abs() < 5.);
    assert!(v.speed_km_s > 5.);
    db.execute_batch("UPDATE sb_omm SET anomaly=0.01 WHERE norad=1")?;
    assert_eq!(run()?.estimates.len(), 2);
    for (change, gap) in [
        ("intl='2020-001Z'", Gap::Identity),
        (
            "intl='2020-001A',epoch='2026-01-02T00:00:00.001Z'",
            Gap::Future,
        ),
        ("epoch='2025-12-26T00:00:00Z'", Gap::Limit),
        ("epoch='2026-01-02T00:00:00Z',ephemeris=4", Gap::Invalid),
    ] {
        db.execute_batch(&format!("UPDATE sb_omm SET {change} WHERE norad=1"))?;
        assert_eq!(run()?.gaps["Spacebook"], gap);
    }
    db.execute_batch("DELETE FROM sb_omm WHERE norad=1; DELETE FROM ct_gp WHERE norad=2;")?;
    let check = run()?;
    assert!(check.estimates.is_empty());
    assert!(check.gaps.values().all(|g| *g == Gap::Missing));
    Ok(())
}
