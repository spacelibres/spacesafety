use super::*;
fn parse(s: &str) -> Result<Selection> {
    Selection::parse(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
}
#[test]
fn options() {
    for s in [
        "--sample 0",
        "--sample -1",
        "--norad 42,42",
        "--norad 0",
        "--norad 1,",
        "--all --norad 3",
        "--sample 1 --all",
        "--verbose --verbose",
        "--apply",
        "--operator-arcs --operator-arcs",
        "--leo --norad 42",
        "--norad 42 --leo",
    ] {
        assert!(parse(s).is_err(), "{s}")
    }
    assert_eq!(
        parse("--norad 2,3 --verbose").unwrap().ids,
        Some(vec![2, 3])
    );
}
#[test]
fn checked_three_sources() -> Result<()> {
    let mut db = crate::catalogue_object::coverage::elements::tests::sample()?;
    db.execute_batch("ALTER TABLE ct_satcat ADD COLUMN intl;ALTER TABLE ct_satcat ADD COLUMN kind;ALTER TABLE ct_satcat ADD COLUMN period;
 UPDATE ct_satcat SET intl='2020-001A',period=96;
 CREATE TABLE ct_gp AS SELECT *,'U' classification FROM sb_omm;
 CREATE TABLE object_sources(norad_id,source_id,epoch);
 INSERT INTO object_sources VALUES(42,'space-track','2000-01-01T00:00:00Z');")?;
    for (sql, status) in [
        ("", "ok"),
        ("UPDATE ct_gp SET intl='2020-001B'", "identity_conflict"),
        (
            "UPDATE ct_gp SET intl='2020-001A';INSERT INTO ct_gp SELECT * FROM ct_gp",
            "ambiguous",
        ),
    ] {
        db.execute_batch(sql)?;
        let tx = db.transaction()?;
        let out = audit(&tx, parse("--leo --all --verbose")?)?;
        assert_eq!(out["scope"], "leo");
        assert_eq!(out["shared"], 1);
        assert_eq!(out["agree"], 1);
        assert_eq!(out["source_status"]["celestrak"][status], 1, "{out}");
        assert_eq!(
            out["details"][0]["comparison"]["entries"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
    }
    db.execute_batch("UPDATE ct_satcat SET decay='2026-01-01';PRAGMA query_only=ON;")?;
    let tx = db.transaction()?;
    let out = audit(&tx, parse("--norad 42,44")?)?;
    assert_eq!(out["unpropagatable"], 2);
    assert_eq!(out["source_status"]["object"]["decay_reported"], 1);
    Ok(())
}
#[test]
fn arc_precision_and_bounds() {
    use spacesafety::{encounter::Sample, propagation::State};
    let point = |epoch_ms| Sample {
        epoch_ms,
        state: State {
            r: [7000., epoch_ms as f64 * 0.007, 0.],
            v: [0., 7., 0.],
        },
        position_covariance_km2: None,
    };
    let samples = [point(0), point(1000)];
    for ns in [-1, 0, 500000001, 1000000000, 1000000001] {
        let p = historical::position(&samples, DateTime::from_timestamp_nanos(ns));
        if (0..=1000000000).contains(&ns) {
            assert!((p.unwrap()[1] - 7. * ns as f64 * 1e-9).abs() < 1e-12)
        } else {
            assert!(p.is_none())
        }
    }
    assert!(
        historical::position(
            &[point(0), point(120001)],
            DateTime::from_timestamp_nanos(1)
        )
        .is_none()
    );
}
fn history(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE objects(id,operator_id,norad_id);
 INSERT INTO objects VALUES('obj','provider',5);
 CREATE TABLE catalog(object_id,state_source,trajectory_id);
 CREATE TABLE trajectories(id,object_id,operator_id,state_source,upload_type,file_format,point_count,start_at,end_at,companion_id);
 CREATE TABLE trajectory_files(trajectory_id,file_text);
 CREATE TABLE object_sources(norad_id,source_id,epoch);")?;
    Ok(())
}
#[test]
fn split_itc_uses_only_the_requested_store() -> Result<()> {
    use crate::feeds::{FileStore, owned_from};
    let db = Connection::open_in_memory()?;
    history(&db)?;
    db.execute_batch(
        "ATTACH ':memory:' AS orbits;
         CREATE TABLE orbits.trajectory_files(trajectory_id,file_text);
         CREATE TABLE itc_origins(trajectory_id,norad_id,epoch,received_at);
         INSERT INTO itc_origins VALUES('arc',5,'2026-01-01T00:00:00Z',0);
         INSERT INTO trajectories VALUES('arc','obj','provider','operator_ephemeris',
            'definitive','itc',6,'2026-01-01T00:00:00Z','2026-01-01T00:05:00Z',NULL);",
    )?;
    let mut text = String::from(
        "created:2026-01-01 00:00:00 UTC\nephemeris_start:2026-01-01 00:00:00 UTC ephemeris_stop:2026-01-01 00:05:00 UTC step_size:60\nephemeris_source:blend\nUVW\n",
    );
    for minute in 0..6 {
        text.push_str(&format!("2026001000{minute}00.000 6900 0 0 0 7.5 0\n"));
        text.push_str(&"0 0 0 0 0 0 0\n".repeat(3));
    }
    db.execute("INSERT INTO main.trajectory_files VALUES('arc',?)", [&text])?;
    let read = |store| owned_from(&db, "arc", "provider", store);
    assert_eq!(read(FileStore::Main)?[0].state.r[0], 6900.);
    assert!(read(FileStore::Orbits).is_err());
    let insert = || {
        db.execute(
            "INSERT INTO orbits.trajectory_files VALUES('arc',?)",
            [text.replace("6900", "7000")],
        )
    };
    insert()?;
    assert_eq!(read(FileStore::Orbits)?[0].state.r[0], 7000.);
    insert()?;
    assert!(read(FileStore::Orbits).is_err());
    Ok(())
}
#[test]
fn legacy_tle() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    history(&db)?;
    let tle = "1 00005U 58002B   00179.78495062  .00000023  00000-0  28098-4 0  4753\n2 00005  34.2682 348.7242 1859667 331.7664  19.3264 10.82419157413667";
    for source in ["space-track", "spacebook-omm"] {
        db.execute(
            "INSERT INTO object_sources VALUES (5,?,'2000-06-27T18:50:19.733Z')",
            [source],
        )?;
        db.execute("INSERT INTO trajectories VALUES (?1,'obj','provider',?1,'definitive','tle',0,NULL,NULL,NULL)",[source])?;
        db.execute("INSERT INTO trajectory_files VALUES (?,?)", [source, tle])?;
    }
    let out = audit(&db.transaction()?, parse("--all")?)?;
    assert_eq!(out["agree"], 1, "{out}");
    db.execute_batch(
        "UPDATE object_sources SET epoch='2002-01-01T00:00:00Z';PRAGMA query_only=ON",
    )?;
    let out = audit(&db.transaction()?, parse("--all")?)?;
    assert_eq!(out["unpropagatable"], 1);
    assert_eq!(
        out["source_status"]["space-track"]["invalid_tle_or_identity"],
        1
    );
    Ok(())
}
#[test]
fn legacy_bulk_import_is_scoped_and_model_checked() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    history(&db)?;
    let ordinary = "1 TEST NAME\n1 00005U 58002B   00179.78495062  .00000023  00000-0  28098-4 0  4753\n2 00005  34.2682 348.7242 1859667 331.7664  19.3264 10.82419157413667";
    let xp = ordinary.replace("4 0  4753", "4 4  4757");
    for name in [
        "space-track",
        "spacebook-entity-tle",
        "spacebook-xp-tle",
        "spacebook-omm",
    ] {
        db.execute(
            "INSERT INTO object_sources VALUES(5,?,'2000-06-27T18:50:19.733Z')",
            [name],
        )?;
        db.execute("INSERT INTO trajectories VALUES(?1,'obj','provider',?1,'catalog','tle',1,NULL,NULL,NULL)",[name])?;
        db.execute("INSERT INTO catalog VALUES('obj',?1,?1)", [name])?;
        db.execute(
            "INSERT INTO trajectory_files VALUES(?,?)",
            [
                name,
                if name == "spacebook-xp-tle" {
                    &xp
                } else {
                    ordinary
                },
            ],
        )?;
    }
    let source = "spacebook-entity-tle";
    for (change, expected) in [
        ("", "ok"),
        (
            "UPDATE trajectories SET operator_id='another'",
            "missing_trajectory",
        ),
        ("DELETE FROM catalog", "missing_trajectory"),
        (
            "UPDATE catalog SET trajectory_id='space-track'",
            "missing_trajectory",
        ),
        (
            "UPDATE trajectories SET upload_type='candidate'",
            "missing_trajectory",
        ),
        (
            "UPDATE trajectories SET file_format='itc'",
            "missing_trajectory",
        ),
        (
            "UPDATE trajectory_files SET file_text=replace(file_text,'4 0  4753','4 4  4757')",
            "model_mismatch",
        ),
        (
            "UPDATE object_sources SET epoch='2000-06-27T18:50:19.731Z'",
            "invalid_tle_or_identity",
        ),
    ] {
        let tx = db.transaction()?;
        tx.execute_batch(change)?;
        tx.execute_batch("PRAGMA query_only=ON")?;
        let out = audit(&tx, parse("--all")?)?;
        assert_eq!(out["source_status"][source][expected], 1, "{out}");
        if change.is_empty() {
            assert_eq!(out["agree"], 1);
            assert_eq!(
                out["source_status"]["spacebook-xp-tle"]["unsupported_xp"],
                1
            );
        }
        tx.execute_batch("PRAGMA query_only=OFF")?;
        tx.rollback()?;
    }
    Ok(())
}
#[test]
fn split_files_are_authoritative_and_read_only() -> Result<()> {
    use std::fs;
    let dir = tempfile::tempdir()?;
    let base = dir.path().join("base.sqlite");
    let orbit = dir.path().join("orbit.sqlite");
    let mut cfg = diagnostics::Settings::default();
    cfg.temporary("SPACE_SAFETY_BASE_DB", base.display().to_string());
    cfg.temporary("SPACE_SAFETY_ORBIT_DB", orbit.display().to_string());
    let db = crate::catalogue_object::coverage::elements::tests::sample()?;
    history(&db)?;
    db.execute_batch("ALTER TABLE ct_satcat ADD COLUMN kind; ALTER TABLE ct_satcat ADD COLUMN period;
        INSERT INTO objects VALUES('other','provider',42);
        INSERT INTO trajectories VALUES('arc','other','provider','operator_ephemeris','definitive','oem',6,'2026-01-02T00:00:00Z','2026-01-02T00:05:00Z',NULL);
        INSERT INTO catalog VALUES('other','operator_ephemeris','arc');
        INSERT INTO trajectories VALUES('track','obj','provider','space-track','catalog','tle',1,NULL,NULL,NULL);
        INSERT INTO catalog VALUES('obj','space-track','track');
        INSERT INTO object_sources VALUES(5,'space-track','2000-06-27T18:50:19.733Z');
        INSERT INTO trajectory_files VALUES('arc','incorrect'),('track','incorrect');")?;
    db.execute("VACUUM INTO ?", [base.to_str().unwrap()])?;
    assert!(open_snapshot(&cfg).is_err());
    assert!(!orbit.exists());
    let store = Connection::open(&orbit)?;
    store.execute_batch("CREATE TABLE trajectory_files(wrong)")?;
    assert!(open_snapshot(&cfg).is_err());
    store.execute_batch("DROP TABLE trajectory_files;CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT)")?;
    let tle = "1 00005U 58002B   00179.78495062  .00000023  00000-0  28098-4 0  4753\n2 00005  34.2682 348.7242 1859667 331.7664  19.3264 10.82419157413667";
    let arc = crate::feeds::tests::fixture("oem").replace("2025-01-01", "2026-01-02");
    store.execute(
        "INSERT INTO trajectory_files VALUES('arc',?),('track',?)",
        [arc.as_str(), tle],
    )?;
    drop(store);
    let original = (fs::read(&base)?, fs::read(&orbit)?);
    {
        let mut view = open_snapshot(&cfg)?;
        assert!(view.is_readonly("main")? && view.is_readonly("orbits")?);
        let out = audit(&view.transaction()?, parse("--norad 5,42 --verbose")?)?;
        assert_eq!(out["source_status"]["space-track"]["ok"], 2, "{out}");
        assert_eq!(out["source_status"]["operator_ephemeris"]["ok"], 1);
        assert!(
            view.execute("DELETE FROM orbits.trajectory_files", [])
                .is_err()
        );
    }
    assert!(original == (fs::read(&base)?, fs::read(&orbit)?));
    Connection::open(&orbit)?.execute("DELETE FROM trajectory_files", [])?;
    Connection::open(&base)?.execute(
        "UPDATE trajectory_files SET file_text=CASE trajectory_id WHEN 'track' THEN ? ELSE ? END",
        [tle, &arc],
    )?;
    let mut view = open_snapshot(&cfg)?;
    let out = audit(&view.transaction()?, parse("--norad 5,42")?)?;
    assert_eq!(out["source_status"]["space-track"]["missing_trajectory"], 1);
    assert_eq!(out["source_status"]["operator_ephemeris"]["invalid_arc"], 1);
    drop(view);
    Connection::open(&orbit)?.execute_batch("CREATE TABLE Objects(id)")?;
    assert!(open_snapshot(&cfg).is_err());
    cfg.temporary("SPACE_SAFETY_ORBIT_DB", base.display().to_string());
    assert!(open_snapshot(&cfg).is_err());
    Ok(())
}
#[test]
fn operator_without_elements_is_counted() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    history(&db)?;
    db.execute_batch("INSERT INTO catalog VALUES('obj','operator_ephemeris','arc');
    INSERT INTO trajectories VALUES('arc','obj','provider','operator_ephemeris','definitive','itc',6,NULL,NULL,NULL);")?;
    let out = audit(&db.transaction()?, parse("--operator-arcs --all")?)?;
    assert_eq!(out["shared"], 0);
    assert_eq!(out["operator_arcs"]["candidates"], 1);
    assert_eq!(out["operator_arcs"]["skipped"]["no_reference"], 1);
    assert_eq!(out["operator_arcs"]["with_positions"], 0);
    Ok(())
}

#[test]
fn read_only_operator_history() -> Result<()> {
    let mut db = crate::catalogue_object::coverage::elements::tests::sample()?;
    history(&db)?;
    db.execute_batch("ALTER TABLE ct_satcat ADD COLUMN kind;ALTER TABLE ct_satcat ADD COLUMN period;
 UPDATE objects SET norad_id=42;
 INSERT INTO catalog VALUES('obj','operator_ephemeris','arc');
 INSERT INTO trajectories VALUES('arc','obj','provider','operator_ephemeris','definitive','ocm',6,'2026-01-02T00:00:00Z','2026-01-02T00:05:00Z',NULL);")?;
    let arc = crate::feeds::tests::fixture("ocm").replace("2025-01-01", "2026-01-02");
    db.execute("INSERT INTO trajectory_files VALUES('arc',?)", [arc])?;
    db.execute_batch("PRAGMA query_only=ON")?;
    let out = audit(&db.transaction()?, parse("--norad 42 --verbose")?)?;
    assert_eq!(out["source_status"]["operator_ephemeris"]["ok"], 1, "{out}");
    assert!(out["median_drift_km_per_day"].is_null());
    assert!(!out.to_string().contains("TRAJ_START"));
    assert!(out.get("operator_arcs").is_none());
    let checked = audit(&db.transaction()?, parse("--operator-arcs --leo --all")?)?;
    let profile = &checked["operator_arcs"];
    assert_eq!(profile["arcs"], 1);
    assert_eq!(profile["distinct_models"], 1);
    assert_eq!(profile["input_samples"], 6);
    for site in ["space-track", "spacebook-omm"] {
        assert_eq!(profile["providers"][site]["samples"], 6);
        assert_eq!(
            profile["details"][0]["providers"][site]["profile"]["before_epoch"]["samples"],
            1
        );
    }
    assert!(!checked.to_string().contains("TRAJ_START"));
    Ok(())
}
#[test]
fn suspect_list_survives_ranking_and_no_drift() -> Result<()> {
    let mut db = crate::catalogue_object::coverage::elements::tests::sample()?;
    db.execute_batch("ALTER TABLE ct_satcat ADD COLUMN kind; ALTER TABLE ct_satcat ADD COLUMN period; UPDATE sb_omm SET anomaly=51;")?;
    let out = audit(&db.transaction()?, parse("--leo --all")?)?;
    assert_eq!(out["suspect"], 1);
    assert_eq!(out["suspects"][0]["norad_id"], 42);
    assert_eq!(
        out["suspects"][0]["suspect_cause"],
        "same-epoch-disagreement"
    );
    assert_eq!(out["worst"], json!([]));
    assert_eq!(out["exceeds_five_km"], 1);
    db.execute_batch("UPDATE ct_satcat SET apogee=35000,perigee=34000")?;
    assert!(audit(&db.transaction()?, parse("--leo --all")?).is_err());
    Ok(())
}
#[test]
fn sampling_and_quantiles() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    history(&db)?;
    for id in 1..=17 {
        db.execute(
            "INSERT INTO object_sources VALUES (?1,'a',NULL),(?1,'b',NULL)",
            [id],
        )?;
    }
    let out = audit(&db.transaction()?, parse("--sample 4 --verbose")?)?;
    let ids: Vec<_> = out["details"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["comparison"]["norad_id"].as_u64().unwrap())
        .collect();
    assert_eq!(ids, [1, 6, 11, 16]);
    assert_eq!(out["unpropagatable"], 4);
    assert!(out["median_km"].is_null());
    Ok(())
}
