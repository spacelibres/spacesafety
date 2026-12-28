use super::*;
pub(super) fn fixture(count: usize) -> Result<(Connection, std::path::PathBuf)> {
    let (db, path) = super::super::tests::fixture();
    db.execute_batch("DELETE FROM screening_jobs;INSERT INTO catalog SELECT object_id,state_source,id,uploaded_at FROM trajectories;")?;
    for n in 2..count as i64 {
        let id = format!("t{n}");
        let object = format!("o{}", n + 1);
        db.execute("INSERT INTO objects SELECT ?1,operator_id,?1,?2,hard_body_radius,maneuverability,alive,created_at,updated_at FROM objects WHERE id='o2'",params![object,n])?;
        db.execute("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,seq)
        SELECT ?1,?2,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,?3 FROM trajectories WHERE id='b'",params![id,object,n+1])?;
        let raw: String = (0..6)
            .map(|i| {
                format!(
                    "2025/01/01 00:0{i}:00.000 {} {} 0 0 {} 7\n",
                    6900. + n as f64 * 0.01,
                    (6 * i - 15) as f64 * n as f64,
                    0.1 * n as f64
                )
            })
            .collect();
        db.execute("INSERT INTO trajectory_files VALUES(?,?)", params![id, raw])?;
        db.execute(
            "INSERT INTO catalog VALUES(?,'operator_ephemeris',?,'t')",
            params![object, id],
        )?;
    }
    Ok((db, path))
}
fn preview(db: &mut Connection, chunk: usize, threads: usize) -> Result<Value> {
    let mut opt = Options::parse(&[])?;
    opt.chunk = chunk;
    opt.threads = threads;
    execute(db, &opt, &AtomicBool::new(false))
}
#[test]
fn coverage_and_worker_parity() -> Result<()> {
    let (mut db, path) = fixture(5)?;
    let baseline = preview(&mut db, 1, 1)?;
    assert_eq!(baseline["pairs"], 10, "{baseline}");
    assert_eq!(baseline["block_track_loads"], 11);
    assert_eq!(baseline["screened"], 10);
    let clock = &baseline["time_coverage"];
    assert_eq!(
        clock["expired"].as_u64().unwrap()
            + clock["current"].as_u64().unwrap()
            + clock["not_started"].as_u64().unwrap(),
        5
    );
    assert_eq!(
        baseline["common_window"],
        json!({"start_ms":1735689600000_i64,"end_ms":1735689900000_i64})
    );
    assert_eq!(baseline["pairs_with_events"], 10);
    let mut identities = std::collections::HashSet::new();
    for event in baseline["events"].as_array().unwrap() {
        let d = Dispatch {
            id: "verify".into(),
            attempt: 1,
            worker: "local".into(),
            issued_ms: 0,
            primary: event["primary"].as_str().unwrap().into(),
            secondary: event["secondary"].as_str().unwrap().into(),
        };
        assert!(identities.insert((d.primary.clone(), d.secondary.clone())));
        let job = d.job(&db)?.0;
        let result = job::evaluate(Some(&db), &mut Vec::new(), &job, || Ok(()))?;
        assert_eq!(result.len(), 1);
        let e = &result[0];
        assert_eq!(event["tca_epoch_ms"], e.tca_epoch_ms);
        assert_eq!(event["miss_distance_km"], e.miss_distance_km);
        assert_eq!(event["relative_speed_km_s"], e.relative_speed_km_s);
        assert_eq!(event["pc"], json!(e.probability_of_collision));
        assert_eq!(event["pc_failure_reason"], e.pc_failure_reason);
        assert_eq!(event["rtn_km"], json!([e.rtn_r, e.rtn_t, e.rtn_n]));
    }
    for (chunk, threads) in [(2, 3), (3, 2), (5, 4), (8, 1)] {
        let next = preview(&mut db, chunk, threads)?;
        assert_eq!(next["block_track_loads"], if chunk == 2 { 6 } else { 5 });
        assert_eq!(next["confirmation"], baseline["confirmation"]);
        assert_eq!(next["events"], baseline["events"]);
        assert!(next["peak_loaded_tracks"].as_u64().unwrap() <= 2 * chunk as u64);
    }
    drop(db);
    std::fs::remove_file(path)?;
    Ok(())
}
#[test]
fn confirmation_ownership_and_rollback() -> Result<()> {
    let (mut db, path) = fixture(3)?;
    let token = preview(&mut db, 2, 1)?["confirmation"]
        .as_str()
        .unwrap()
        .to_string();
    let opt = Options::parse(&["--apply".into(), token])?;
    let apply = |db: &mut Connection| execute(db, &opt, &AtomicBool::new(false));
    db.execute_batch("UPDATE objects SET hard_body_radius=4 WHERE id='o1'")?;
    assert!(apply(&mut db).is_err());
    db.execute_batch(
        "UPDATE objects SET hard_body_radius=1 WHERE id='o1';CREATE TABLE ss_scheduler(id INTEGER)",
    )?;
    assert!(apply(&mut db).is_err());
    db.execute_batch("DROP TABLE ss_scheduler;CREATE TRIGGER fail_second BEFORE INSERT ON cdms WHEN NEW.seq=2 BEGIN SELECT RAISE(ABORT,'test'); END")?;
    assert!(apply(&mut db).is_err());
    assert_eq!(
        db.query_row(
            "SELECT (SELECT count(*) FROM events)+(SELECT count(*) FROM cdms)",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    db.execute_batch("DROP TRIGGER fail_second")?;
    assert_eq!(apply(&mut db)?["cdms_written"], 3);
    assert_eq!(apply(&mut db)?["cdms_written"], 0);
    assert_eq!(db.query_row("SELECT count(*) FROM cdms c JOIN events e ON c.event_id=e.id AND c.object1_id=e.object1_id AND c.object2_id=e.object2_id",[],|r|r.get::<_,i64>(0))?,3);
    db.execute_batch("DELETE FROM cdms WHERE seq=1")?;
    assert!(apply(&mut db).is_err());
    drop(db);
    std::fs::remove_file(path)?;
    Ok(())
}
#[test]
fn incomplete_inputs_cancel_and_deadline() -> Result<()> {
    let (mut db, path) = fixture(5)?;
    let mut opt = Options::parse(&[])?;
    assert!(execute(&mut db, &opt, &AtomicBool::new(true)).is_err());
    opt.budget = Duration::ZERO;
    assert!(execute(&mut db, &opt, &AtomicBool::new(false)).is_err());
    db.execute_batch("UPDATE objects SET norad_id=2 WHERE id='o4';DELETE FROM trajectory_files WHERE trajectory_id='t4';
        UPDATE trajectories SET start_at='2025-01-02T00:00:00Z',end_at='2025-01-02T00:05:00Z' WHERE id='b';
        UPDATE trajectory_files SET file_text=replace(file_text,'2025/01/01','2025/01/02') WHERE trajectory_id='b';")?;
    let r = preview(&mut db, 2, 2)?;
    assert_eq!(r["excluded"]["duplicate_norad"], 2, "{r}");
    assert_eq!(r["excluded"]["unreadable_trajectory"], 1);
    assert_eq!(r["no_overlap"], 1);
    assert_eq!(r["coverage"], "no_overlap");
    assert!(r["common_window"].is_null());
    assert_eq!(r["screened"], 0);
    drop(db);
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn radius_and_own_covariance_match_worker() -> Result<()> {
    let (mut db, path) = fixture(2)?;
    let first = crate::feeds::tests::fixture("itc");
    let mut second = first.clone();
    for n in 0..6 {
        second = second.replace(
            &format!("202500100{n:02}00.000 6900 0 0 0 0 7"),
            &format!("202500100{n:02}00.000 6900.01 {} 0 0 0.1 7", 6 * n - 15),
        );
    }
    db.execute_batch("UPDATE trajectories SET file_format='itc'")?;
    db.execute(
        "UPDATE trajectory_files SET file_text=CASE trajectory_id WHEN 'a' THEN ? ELSE ? END",
        params![first, second],
    )?;
    let r = preview(&mut db, 1, 1)?;
    let e = &r["events"][0];
    assert!(e["pc"].as_f64().is_some_and(|p| p > 0. && p <= 1.), "{r}");
    let d = Dispatch {
        id: "verify".into(),
        attempt: 1,
        worker: "local".into(),
        issued_ms: 0,
        primary: "a".into(),
        secondary: "b".into(),
    };
    let worker = job::evaluate(Some(&db), &mut Vec::new(), &d.job(&db)?.0, || Ok(()))?;
    assert_eq!(e["pc"], json!(worker[0].probability_of_collision));
    db.execute_batch("UPDATE objects SET hard_body_radius=0 WHERE id='o2'")?;
    let missing = preview(&mut db, 2, 2)?;
    assert!(missing["events"][0]["pc"].is_null());
    assert!(
        !missing["events"][0]["pc_failure_reason"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    assert_eq!(missing["events"][0]["tca_epoch_ms"], e["tca_epoch_ms"]);
    drop(db);
    std::fs::remove_file(path)?;
    Ok(())
}

#[test]
fn cli_limits_and_source_exclusions() -> Result<()> {
    for args in [
        vec!["--apply", "x"],
        vec!["--threads", "9"],
        vec!["--chunk", "0"],
        vec!["--dry-run", "--dry-run"],
        vec!["--limit", "0"],
        vec!["--timeout-ms", "0"],
    ] {
        assert!(Options::parse(&args.into_iter().map(String::from).collect::<Vec<_>>()).is_err());
    }
    let opt = Options::parse(&["--chunk".into(), "40".into(), "--limit".into(), "2".into()])?;
    assert_eq!(opt.chunk, 8);
    let (mut db, path) = fixture(5)?;
    db.execute_batch(
        "INSERT INTO catalog VALUES('o1','tle','unavailable','t');
        UPDATE trajectories SET state_source='tle' WHERE id='t4';
        UPDATE catalog SET state_source='tle' WHERE trajectory_id='t4';
        UPDATE trajectories SET operator_id='other' WHERE id='t3';",
    )?;
    let r = execute(&mut db, &opt, &AtomicBool::new(false))?;
    assert_eq!(r["catalogue_objects"], 5);
    assert_eq!(r["pairs"], 1);
    assert_eq!(r["coverage"], "partial");
    assert_eq!(
        r["excluded"],
        json!({"outside_limit":1,"unsupported_source":1,"invalid_identity":1})
    );
    drop(db);
    std::fs::remove_file(path)?;
    Ok(())
}
