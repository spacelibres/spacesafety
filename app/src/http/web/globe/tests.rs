use super::*;

#[test]
fn review_gaps_use_rendered_ids_in_event_order() {
    let mut frame = Snapshot::default();
    let pairs = [[9, 4], [4, 7], [3, 9]];
    assert_eq!(frame.unplaced(&pairs), [9, 4, 7, 3]);
    for norad in [7, 9, u64::from(u32::MAX) + 5] {
        frame.dots.push(Dot {
            norad,
            metres: [0; 3],
            height_km: 500,
            inertial_cm_s: [0; 3],
        });
    }
    assert_eq!(frame.unplaced(&pairs), [4, 3]);
    assert!(frame.unplaced(&[[9, 7]]).is_empty());
    assert!(frame.unplaced(&[]).is_empty());
}

#[test]
fn workspace_viewer_assets() {
    let db = super::super::tests::fixture();
    for path in [
        "/viewer/clock.wasm",
        "/viewer/spaceeyes.js",
        "/viewer/spaceeyes_bg.wasm",
        "/viewer/bridge.js",
        "/viewer/mesh.js",
        "/viewer/mesh_bg.wasm",
        "/viewer/inspect.js",
        "/viewer/icon.svg",
    ] {
        if let Some((mime, bytes)) = replay::resource(path) {
            assert!(!bytes.is_empty());
            let response =
                super::super::operator(&db, "sample", &path.parse().unwrap(), "", false).unwrap();
            assert_eq!(response.headers()["content-type"], mime);
            assert_eq!(response.headers()["cache-control"], "no-store");
        } else {
            assert!(std::env::var_os("SPACE_SAFETY_WEB_ASSETS").is_none());
        }
    }
}

#[test]
fn mixed_scope_and_epoch_priority() {
    let db = super::super::tests::fixture();
    db.execute_batch(include_str!("../../../space_track/satcat.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../../space_track/launch_site.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../../../tests/merged.sql"))
        .unwrap();
    let dt = observed(&db).unwrap().unwrap();
    let tr = crate::frames::Orientation::default()
        .at(&db, dt.timestamp_millis())
        .unwrap();
    let read = |q, auth| Snapshot::collect(&db, q, false, dt, &tr, auth, false).unwrap();
    assert_eq!(read("", false).total(), 0);
    assert_eq!(read("AUTH", true).coverage.track, 1);
    db.execute_batch("INSERT INTO ct_gp(norad,name,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar) VALUES(5,'OPEN','2025-01-01T00:00:00Z',15.5,0.001,51,1,2,3,0,0);
    INSERT INTO ct_satcat(norad,name,center,perigee,apogee,orbit_type) VALUES(5,'OPEN','EA',400,430,'ORB');").unwrap();
    assert_eq!(read("AUTH", false).total(), 0);
    assert_eq!(read("OPEN", true).coverage.track, 1);
    assert_eq!(read("", true).total(), 2);
    assert_eq!(read("", true).coverage.supplement, 1);
    assert_eq!(read("", true).coverage.counts.missing, 1);
    assert_ne!(read("", true).layers(), read("", false).layers());
    db.execute("UPDATE ct_gp SET epoch='2025-01-01T23:00:00Z'", [])
        .unwrap();
    assert_eq!(read("", true).coverage.track, 0);
    assert_eq!(read("", true).layers(), read("", false).layers());
    db.execute("UPDATE ct_satcat SET center='SU'", []).unwrap();
    assert_eq!(read("OPEN", true).total(), 0);
    db.execute("UPDATE space_track_satcat SET decay='2024-01-01'", [])
        .unwrap();
    assert_eq!(read("", true).total(), 0);
}

#[test]
fn public_operators_at_scene_time() {
    let db = super::super::tests::fixture();
    db.execute_batch("CREATE TABLE environment_snapshot(source,last_observed);
    INSERT INTO environment_snapshot VALUES('CelesTrak EOP CSV','2025-01-02');
    CREATE TABLE earth_orientation(mjd INTEGER,x_arcsec,y_arcsec,dx_arcsec,dy_arcsec,ut1_utc_s,lod_s,dat_s);
    INSERT INTO earth_orientation VALUES(60676,0,0,0,0,0,0,37),(60677,0,0,0,0,0,0,37);
    INSERT INTO ct_satcat(norad,name,intl,center,perigee,apogee,orbit_type) VALUES
    (1,'A','2020-001A','EA',410,420,'ORB'),(2,'B','2020-001B','EA',410,420,'ORB'),(3,'C','2020-001C','EA',410,420,'ORB');
    INSERT INTO ct_gp(norad,name,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar)
    VALUES(1,'A','2025-01-01T00:00:00Z',15.5,0.001,51.6,5,30,90,0,0),(3,'C','2024-12-01T00:00:00Z',15.5,0.001,51.6,5,30,90,0,0);
    INSERT INTO ct_supgp SELECT 'op',norad,intl,'2025-01-01T11:00:00Z',15.5,0.001,51.6,5,30,95,0,0,NULL FROM ct_satcat;").unwrap();
    let dt = observed(&db).unwrap().unwrap();
    let tr = crate::frames::Orientation::default()
        .at(&db, dt.timestamp_millis())
        .unwrap();
    let read = |q, auth, current| Snapshot::collect(&db, q, true, dt, &tr, auth, current).unwrap();
    let current = read("", false, true);
    assert_eq!(current.coverage.supgp, 3);
    assert_eq!(current.total(), 3);
    assert_eq!(current.coverage.shown_ct(), 0);
    assert_eq!(read("B", false, true).dots[0].norad, 2);
    for old in [read("", false, false), read("", true, true)] {
        assert_eq!(old.dots.len(), 1);
        assert_eq!(old.coverage.omitted[&3], "stale");
        assert_ne!(old.dots[0].metres, current.dots[0].metres);
    }
    db.execute_batch(
        "UPDATE ct_supgp SET epoch='2025-01-01T00:00:00Z' WHERE norad=1;
    UPDATE ct_supgp SET intl='2020-001D' WHERE norad=2;
    UPDATE ct_satcat SET decay='2025-01-01' WHERE norad=3;",
    )
    .unwrap();
    let tied = read("", false, true);
    assert_eq!(
        (tied.coverage.supgp, tied.coverage.shown_ct(), tied.total()),
        (0, 1, 2)
    );
    db.execute_batch(
        "UPDATE ct_supgp SET intl='2020-001B',epoch='2024-12-31T23:59:59Z' WHERE norad=2;",
    )
    .unwrap();
    assert_eq!(read("2", false, true).coverage.supgp, 1);
    for epoch in ["2024-12-31T23:59:58Z", "2025-01-02T00:00:00Z"] {
        db.execute("UPDATE ct_supgp SET epoch=? WHERE norad=2", [epoch])
            .unwrap();
        assert!(read("2", false, true).dots.is_empty());
    }
    db.execute_batch("UPDATE ct_supgp SET epoch='2025-01-01T11:00:00Z' WHERE norad=1;
    INSERT INTO ct_supgp SELECT 'other',norad,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly+1,ephemeris,bstar,NULL FROM ct_supgp WHERE norad=1;").unwrap();
    assert_eq!(read("1", false, true).coverage.shown_ct(), 1);
    db.execute_batch(
        "DELETE FROM ct_supgp WHERE feed='other';UPDATE ct_supgp SET bstar=1e20 WHERE norad=1;",
    )
    .unwrap();
    assert!(
        spacesafety_catalogue::assessment::operator_inputs(&db, dt)
            .unwrap()
            .contains_key(&1)
    );
    assert_eq!(read("1", false, true).coverage.shown_ct(), 1);
}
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
 INSERT INTO ct_satcat(norad,name,center,perigee,apogee,orbit_type) VALUES(25544,'ISS','EA',410,420,'ORB'),(2,'high','EA',2100,2400,'ORB');").unwrap();
    let dt = observed(&db).unwrap().unwrap();
    assert_eq!(dt.to_rfc3339(), "2025-01-01T23:59:59+00:00");
    let tr = crate::frames::Orientation::default()
        .at(&db, dt.timestamp_millis())
        .unwrap();
    let read = |q, all| Snapshot::read(&db, q, all, dt, &tr);
    let all = read("", true).unwrap();
    assert_eq!(
        (
            all.total(),
            all.coverage.counts.stale,
            all.coverage.counts.failed
        ),
        (3, 1, 1)
    );
    assert_eq!(read("", false).unwrap().total(), 1);
    assert_eq!(
        read("iss", true).unwrap().layers(),
        read("25544", true).unwrap().layers()
    );
    let html = page.globe(&db).unwrap();
    assert!(html.contains("data-fleet='[[25544,"));
    assert_eq!(html, page.globe(&db).unwrap());
    assert!(html.contains(r#"<svg id="trace""#));
    assert!(all.wire(true, false).1.is_empty());
    assert_eq!(all.wire(true, false).0, all.wire(true, true).0);
    for lang in LANGS.keys() {
        let args = Words::from([("lang".into(), lang.clone())]);
        let home = Page::parse("/", &args, "").unwrap();
        let body = home.globe(&db).unwrap();
        assert!(!body.contains("<svg") && !body.contains("id=\"trace\""));
        assert!(
            body.contains("id=\"globe-loading\"") && body.contains("<canvas id=\"earth\" hidden")
        );
        assert!(body.contains("id=\"fallback\" hidden"));
        if replay::resource("/viewer/clock.wasm").is_some() {
            assert!(body.contains(&home.t("globe.loading")));
            assert!(body.find("spaceeyes_bg.wasm").unwrap() < body.find("data-fleet=").unwrap());
        }
    }
    db.execute(
        "UPDATE ct_gp SET epoch='2099-01-01T00:00:00Z' WHERE norad=25544",
        [],
    )
    .unwrap();
    let future = page.globe(&db).unwrap();
    assert!(future.contains(&format!("{} <bdi>1</bdi>", page.t("globe.future"))));
    assert!(!future.contains("data-fleet='[[25544,"));
    db.execute(
        "UPDATE ct_gp SET epoch='2025-01-02T00:00:00Z' WHERE norad=25544",
        [],
    )
    .unwrap();
    let back = page.globe(&db).unwrap();
    assert!(back.contains(&format!("{} <bdi>1</bdi>", page.t("globe.back"))));
    assert!(back.contains("data-fleet='[[25544,"));
    db.execute(
        "UPDATE ct_gp SET epoch='2025-01-01T00:00:00Z' WHERE norad=25544",
        [],
    )
    .unwrap();
    db.execute_batch(
        "INSERT INTO ct_satcat(norad,name,center,orbit_type,perigee,apogee,kind,decay) VALUES
    (1,'old','EA','ORB',350,380,'PAY',NULL),(3,'missing-elements','EA','ORB',350,380,'DEB',NULL),
    (4,'decayed','EA','ORB',350,380,'DEB','2023-01-01'),(5,'escape','EA','ESC',350,380,'PAY',NULL),
    (6,'unknown','EA',NULL,350,380,'PAY',NULL);
    UPDATE ct_satcat SET apogee=500,perigee=400,kind='R/B' WHERE norad=2;",
    )
    .unwrap();
    let sample = read("", false).unwrap();
    let c = sample.coverage.counts;
    assert_eq!(
        (c.total(), c.shown, c.missing, c.stale, c.failed),
        (4, 1, 1, 1, 1)
    );
    assert_eq!(sample.coverage.classes[1].missing, 1);
    assert_eq!(sample.coverage.classes[2].failed, 1);
    assert_eq!(read("missing-elements", false).unwrap().total(), 1);
    assert_eq!(read("", true).unwrap().total(), 3);
    assert!(page.globe(&db).unwrap().contains("1 / 4 · 25.0%"));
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
    let dt = observed(&db).unwrap().unwrap();
    let tr = crate::frames::Orientation::default()
        .at(&db, dt.timestamp_millis())
        .unwrap();
    let snapshot = Snapshot::read(&db, "", false, dt, &tr).unwrap();
    for authorized in [false, true] {
        let scoped = Snapshot::collect(&db, "", false, dt, &tr, authorized, false).unwrap();
        let c = scoped.coverage.counts;
        assert_eq!(
            c.total(),
            c.shown + c.future + c.stale + c.missing + c.failed
        );
        assert!(c.back_propagated <= c.shown);
        assert_eq!(c.shown, scoped.dots.len());
        assert_eq!(
            c.future,
            scoped
                .coverage
                .classes
                .iter()
                .map(|v| v.future)
                .sum::<usize>()
        );
        assert_eq!(
            c.back_propagated,
            scoped
                .coverage
                .classes
                .iter()
                .map(|v| v.back_propagated)
                .sum::<usize>()
        );
        if !authorized {
            assert_eq!(scoped.coverage.track, 0);
        }
        eprintln!(
            "authorized={authorized} total={} projected={} future={} back={} failed={} track={}",
            c.total(),
            c.shown,
            c.future,
            c.back_propagated,
            c.failed,
            scoped.coverage.track
        );
    }
    let absent = if crate::spacebook::available(&db).unwrap() {
        "AND NOT EXISTS(SELECT 1 FROM sb_omm b JOIN sb_catalogue k USING(norad) WHERE b.norad=s.norad AND b.intl=s.intl AND b.intl=k.intl AND k.decay IS NULL AND b.intl<>'' AND b.ephemeris=0)"
    } else {
        ""
    };
    let gp = crate::debris::relation(&db).unwrap();
    let (total,missing)=db.query_row(&format!("SELECT count(*),sum(g.norad IS NULL {absent}) FROM ct_satcat s LEFT JOIN {gp} g USING(norad)
        WHERE s.center='EA' AND s.orbit_type='ORB' AND coalesce(s.decay,'')='' AND s.perigee>=0 AND s.apogee>=s.perigee AND s.apogee>0 AND s.apogee<2000"),[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).unwrap();
    assert_eq!(snapshot.total() as i64, total);
    assert_eq!(snapshot.coverage.counts.missing as i64, missing);
    assert_eq!(
        snapshot
            .coverage
            .classes
            .iter()
            .map(|c| c.total())
            .sum::<usize>(),
        snapshot.total()
    );
    assert_eq!(
        snapshot
            .coverage
            .classes
            .iter()
            .map(|c| c.shown)
            .sum::<usize>(),
        snapshot.dots.len()
    );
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
