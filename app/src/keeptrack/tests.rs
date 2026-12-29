use super::*;

#[test]
fn watch_is_opt_in_and_event_only() {
    let parse = |args: &str, full| {
        Options::parse(
            &args
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>(),
            full,
        )
    };
    let once = parse("", false).unwrap();
    assert!(!once.vault && !once.watch);
    let watched = parse("--windows-vault --only conjunctions --watch", false).unwrap();
    assert!(watched.vault && watched.watch);
    assert_eq!(watched.only, Some(Group::Conjunctions));
    for arg in ["--watch", "--windows-vault"] {
        assert!(parse(arg, true).is_err());
        assert!(parse(&format!("{arg} {arg}"), false).is_err());
    }
    assert!(parse("--watch --archive-dir archive", false).is_err());
    assert!(parse("--db --windows-vault", false).is_err());
}
#[test]
fn nested_norad_total_is_atomic_and_compatible() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let sync = |db: &mut Connection, norad: Value| {
        refresh(db, Group::Metrics, None, |path| {
            let mut r = fixture(path)?;
            if path == "health" {
                let mut h: Value = serde_json::from_slice(r.body.as_ref().unwrap())?;
                h["noradSatellites"] = norad.clone();
                r.body = Some(serde_json::to_vec(&h)?);
            }
            Ok(r)
        })
    };
    assert_eq!(
        sync(&mut db, json!({"total":300,"orbiting":201,"reentered":99}))?["status"],
        "ok"
    );
    for bad in [
        json!({"total":300,"orbiting":201}),
        json!({"total":302,"orbiting":201,"reentered":99}),
        json!({"total":0,"orbiting":-1,"reentered":1}),
        json!({"total":0,"orbiting":i64::MAX,"reentered":1}),
        json!("300"),
        json!(1.5),
        Value::Null,
    ] {
        due(&db)?;
        assert_eq!(sync(&mut db, bad)?["status"], "failed");
        verify(
            &db,
            "SELECT value=300 FROM keeptrack_metrics WHERE name='noradSatellites'",
        )?;
    }
    due(&db)?;
    assert_eq!(sync(&mut db, json!(332))?["status"], "ok");
    verify(
        &db,
        "SELECT value=332 FROM keeptrack_metrics WHERE name='noradSatellites'",
    )?;
    Ok(())
}
#[test]
fn empty_group_cannot_replace() -> Result<()> {
    for group in Group::FEEDS {
        assert!(group.collect(|_| Ok(b"[]".to_vec())).is_err());
    }
    Ok(())
}
fn fixture(path: &str) -> Result<Response<Vec<u8>>> {
    let body = match path {
        "socrates/latest" => {
            json!([{"ID":1,"SAT1":"123","SAT2":234,"MIN_RNG":0.04,"REL_SPEED":7.8,"MAX_PROB":1.0,"TOCA":"2026-12-22T02:00:00Z","notProjected":"secret"},{"ID":2,"SAT1":123,"SAT2":"456","MAX_PROB":0.0001}])
        }
        "reentries" => {
            json!([{"noradId":"321","windowHours":12.5,"incl":42.5,"highInterest":true,"lat":1.5,"lon":-1}])
        }
        "launch-history/years" => json!([{"year":2025,"launches":9,"successes":8,"failures":1}]),
        "launch-history/by-site" => {
            json!([{"year":2025,"launches":3,"successes":3,"failures":0,"site":"A"}])
        }
        "launch-history/by-vehicle" => {
            json!([{"year":2025,"launches":3,"successes":3,"failures":0,"vehicle":"B"}])
        }
        "launch-history/months" => json!([{"ym":"2025-01","launches":3}]),
        "launches" => {
            json!([{"id":23,"name":"L","status":{"abbrev":"Go"},"rocket":{"configuration":{"name":"booster"}},"pad":{"name":"AA"}},{"id":"launch-2","status":"Hold"}])
        }
        "metrics/active/count"
        | "metrics/inactive/count"
        | "metrics/payload/count"
        | "metrics/debris/count" => json!({"count":123}),
        "health" => {
            json!({"totalSatellites":333,"noradSatellites":332,"orbitingSatellites":111,"reenteredSatellites":222})
        }
        _ => panic!("unknown request"),
    };
    let bytes = serde_json::to_vec(&body)?;
    Ok(Response {
        bytes: bytes.len() as i64,
        body: Some(bytes),
        validators: Validators::default(),
    })
}
fn due(db: &Connection) -> Result<()> {
    db.execute("UPDATE data_sources SET last_success_at=datetime('now','-2 days'),last_attempt_at=datetime('now','-2 days')",[])?;
    Ok(())
}
fn verify(db: &Connection, sql: &str) -> Result<()> {
    assert!(db.query_row(sql, [], |r| r.get::<_, bool>(0))?, "{sql}");
    Ok(())
}
#[test]
fn all_groups_sql_units_archive_and_daily_gate() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let root = std::env::temp_dir().join(store::uuid(&db)?);
    let mut calls = std::collections::HashSet::new();
    for (group, count) in Group::FEEDS.into_iter().zip([2, 1, 4, 2, 8]) {
        let report = refresh(&mut db, group, Some(&root), |p| {
            assert!(calls.insert(p));
            fixture(p)
        })?;
        assert_eq!(report["processed"], count, "{report}");
        assert_eq!(report["archive"], true);
        let skip = refresh(&mut db, group, None, |_| panic!("duplicate request"))?;
        assert_eq!(skip["status"], "not_due");
    }
    assert_eq!(calls.len(), 12);
    verify(
        &db,
        "SELECT max_prob IS NULL AND min_range_km=0.04 AND rel_speed_kms=7.8 AND sat1_norad=123 FROM keeptrack_conjunction WHERE id=1",
    )?;
    verify(
        &db,
        "SELECT max_prob=0.0001 FROM keeptrack_conjunction WHERE id=2",
    )?;
    verify(
        &db,
        "SELECT norad_id=321 AND window_hours=12.5 AND inclination_deg=42.5 AND high_interest=1 FROM keeptrack_reentry",
    )?;
    verify(
        &db,
        "SELECT key1='2025' AND key2='B' AND launches=3 FROM keeptrack_launch_stat WHERE kind='vehicle'",
    )?;
    verify(
        &db,
        "SELECT key1='2025-01' AND key2 IS NULL AND failures IS NULL FROM keeptrack_launch_stat WHERE kind='month'",
    )?;
    verify(
        &db,
        "SELECT status='Go' AND vehicle='booster' AND pad='AA' FROM keeptrack_upcoming_launch WHERE id='23'",
    )?;
    verify(
        &db,
        "SELECT value=333 FROM keeptrack_metrics WHERE name='totalSatellites'",
    )?;
    verify(
        &db,
        "SELECT count(*)=5 FROM source_fetches WHERE status='ok' AND length(sha256)=64 AND bytes>0",
    )?;
    let day = std::fs::read_dir(&root)?.next().unwrap()?.path();
    assert_eq!(std::fs::read_dir(&day)?.count(), 5);
    for file in std::fs::read_dir(&day)? {
        let path = file?.path();
        let out: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert!(!out.to_string().contains("secret"));
        if path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("socrates-")
        {
            assert_eq!(out[0]["sat1Norad"], 123);
            assert_eq!(out[0]["relSpeedKmS"], 7.8);
            assert!(out[0]["maxProb"].is_null());
        }
    }
    std::fs::remove_dir_all(root)?;
    Ok(())
}
#[test]
fn preserve_snapshot_on_incomplete_statistics_bad_keys_and_private_failure() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    refresh(&mut db, Group::Launches, None, fixture)?;
    for error in ["timeout", "duplicate", "empty"] {
        due(&db)?;
        let result = refresh(&mut db, Group::Launches, None, |p| {
            let mut response = fixture(p)?;
            if p == "launch-history/months" {
                response.body = Some(match error {
                    "timeout" => return Err("secret".into()),
                    "duplicate" => {
                        br#"[{"ym":"2026-06","launches":2},{"ym":"2026-06","launches":3}]"#.to_vec()
                    }
                    _ => b"[]".to_vec(),
                });
            }
            Ok(response)
        })?;
        assert_eq!(result["status"], "failed");
        assert!(!result.to_string().contains("secret"));
        verify(
            &db,
            "SELECT count(*)=4 AND max(key1)='2025-01' FROM keeptrack_launch_stat",
        )?;
        verify(
            &db,
            "SELECT count(*)=0 FROM source_fetches WHERE error LIKE '%secret%'",
        )?;
        assert_eq!(
            refresh(&mut db, Group::Launches, None, |_| panic!())?["status"],
            "retry_later"
        );
    }
    assert_eq!(
        refresh(&mut db, Group::Metrics, None, fixture)?["status"],
        "ok"
    );
    db.execute("UPDATE data_sources SET enabled=0", [])?;
    assert_eq!(
        refresh(&mut db, Group::Metrics, None, |_| panic!())?["status"],
        "disabled"
    );
    Ok(())
}
#[test]
fn superseded_owner_teardown_and_rejected_rows() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../ledger.sql"))?;
    let group = Group::Reentries;
    let Claim::Start(old) = Lease::claim(&mut db, group)? else {
        panic!()
    };
    assert_eq!(
        refresh(&mut db, group, None, |_| panic!())?["status"],
        "running"
    );
    db.execute(
        "UPDATE source_fetches SET started_at=datetime('now','-16 minutes')",
        [],
    )?;
    let path = std::env::temp_dir().join(store::uuid(&db)?);
    std::fs::write(&path, b"file")?;
    let report = refresh(&mut db, group, Some(&path), fixture)?;
    assert_eq!(report["archive"], false);
    assert_eq!(report["processed"], 1);
    std::fs::remove_file(path)?;
    let stale = group.collect(|_| Ok(br#"[{"noradId":1}]"#.to_vec()))?;
    assert!(old.finish(&mut db, &stale, 1, "stale").is_err());
    old.fail(&mut db, "late")?;
    verify(&db, "SELECT last_error IS NULL FROM data_sources")?;
    for bytes in [
        r#"[{"noradId":0}]"#,
        r#"[{"noradId":1,"lat":91}]"#,
        r#"[{"noradId":1},{"noradId":1}]"#,
    ] {
        due(&db)?;
        let r = refresh(&mut db, group, None, |p| {
            let mut response = fixture(p)?;
            response.body = Some(bytes.as_bytes().to_vec());
            Ok(response)
        })?;
        assert_eq!(r["status"], "failed");
        verify(&db, "SELECT norad_id=321 FROM keeptrack_reentry")?;
    }
    Ok(())
}
#[test]
fn full_socrates_export_retains_independent_summary() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    refresh(&mut db, Group::Conjunctions, None, fixture)?;
    public::prepare(&db)?;
    db.execute(
        "INSERT INTO public_sync(feed,checked) VALUES('socrates',?)",
        [store::now_ms()?],
    )?;
    db.execute("INSERT INTO socrates_event(norad1,name1,norad2,name2,min_range_km,fetched_at) VALUES(1,'A',2,'B',0.5,'today')",[])?;
    let dir = std::env::temp_dir().join(store::uuid(&db)?);
    let report = socrates(&mut db, Some(&dir))?;
    assert_eq!(report["snapshot"]["under_1km"], 1);
    verify(&db, "SELECT count(*)=2 FROM keeptrack_conjunction")?;
    let day = std::fs::read_dir(&dir)?.next().unwrap()?.path();
    let path = std::fs::read_dir(&day)?.next().unwrap()?.path();
    let out: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    assert_eq!(out["rows"][0]["minRangeKm"], 0.5);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
