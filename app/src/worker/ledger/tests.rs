use super::super::wire::CloseApproach;
use super::*;
use serde_json::Value;

const NOW: i64 = 1_735_689_600_123;
pub(super) fn setup(db: &Connection) {
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch("INSERT INTO operators(id,name,created_at,updated_at) VALUES('p','op','t','t');
      INSERT INTO objects(id,operator_id,object_name,hard_body_radius,maneuverability,created_at,updated_at)
      VALUES('o1','p','alpha',1,1,'t','t'),('o2','p','beta',2,0,'t','t');
      INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,
      uploaded_at,created_at,seq,auto_relinquish_pc_threshold)
      VALUES('a','o1','p','candidate','x','itc','t','t',1,0.01),
      ('b','o2','p','definitive','y','itc','t','t',2,NULL);
      UPDATE trajectories SET uploaded_at='2025-01-01T00:00:00Z',
        start_at='2024-12-31T23:00:00Z',end_at='2025-01-01T02:00:00Z';
      INSERT INTO screening_jobs(id,trajectory_id,against_trajectory_id,created_at,seq)
      VALUES('j1','a','b','t',1);").unwrap();
}
pub(super) fn db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    setup(&db);
    db
}
pub(super) fn more(db: &Connection, n: i64) {
    db.execute(
        "INSERT INTO screening_jobs(id,trajectory_id,against_trajectory_id,created_at,seq)
      VALUES('j'||?1,'a','b','t',?1)",
        [n],
    )
    .unwrap();
}
fn n(db: &Connection, query: &str) -> i64 {
    db.query_row(query, [], |r| r.get(0)).unwrap()
}
fn text(db: &Connection, query: &str) -> String {
    db.query_row(query, [], |r| r.get(0)).unwrap()
}
fn approach(ms: i64) -> CloseApproach {
    CloseApproach {
        tca_epoch_ms: ms,
        miss_distance_km: 0.1,
        total_miss_distance_km: 0.5,
        rtn_r: 0.3,
        rtn_t: 0.4,
        relative_speed_km_s: 10.,
        probability_of_collision: Some(0.01),
        cov_xx: 0.001,
        cov_yy: 0.002,
        ..Default::default()
    }
}
fn result(d: &Dispatch, approaches: Vec<CloseApproach>) -> ScreeningResult {
    ScreeningResult {
        job_id: d.key(),
        status: JobStatus::Completed as i32,
        approaches,
        ..Default::default()
    }
}
fn run(db: &mut Connection, events: Vec<CloseApproach>) {
    let d = claim(db, "worker", NOW).unwrap().unwrap();
    finish(db, &d, &result(&d, events), NOW + 1).unwrap();
}

#[test]
fn schema_matches_baseline() {
    let legacy = include_str!("../../../../src/db/ddl.ts").replace('\r', "");
    for table in schema::SCHEMA.split_terminator(';') {
        assert!(legacy.contains(table.trim()), "{table}");
    }
}

#[test]
fn competing_connections_restart_timeout_and_fencing() {
    let path = std::env::temp_dir().join(format!(
        "spacesafety-{}-{}.sqlite",
        std::process::id(),
        now_ms().unwrap()
    ));
    {
        std::fs::File::create_new(&path).unwrap();
        let mut first =
            Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        setup(&first);
        let mut other = Connection::open(&path).unwrap();
        let d = claim(&mut first, "one", NOW).unwrap().unwrap();
        assert!(claim(&mut other, "two", NOW + 1).unwrap().is_none());
        drop(first);
        drop(other);
        let mut other = Connection::open(&path).unwrap();
        let next = claim(&mut other, "two", NOW + LEASE_MS).unwrap().unwrap();
        assert_eq!(next.attempt, 2);
        assert!(finish(&mut other, &d, &result(&d, vec![]), NOW + 1).is_err());
        let mut timeout = result(&next, vec![]);
        timeout.status = JobStatus::Timeout as i32;
        finish(&mut other, &next, &timeout, NOW + LEASE_MS + 1).unwrap();
        let mut last = claim(&mut other, "three", NOW + LEASE_MS + 2)
            .unwrap()
            .unwrap();
        assert_eq!(last.attempt, 3);
        last.worker = "forged".into();
        assert!(finish(&mut other, &last, &result(&last, vec![]), last.issued_ms).is_err());
        last.worker = "three".into();
        assert!(
            finish(
                &mut other,
                &last,
                &result(&last, vec![]),
                last.issued_ms + LEASE_MS
            )
            .is_err()
        );
        assert!(
            claim(&mut other, "four", last.issued_ms + LEASE_MS)
                .unwrap()
                .is_none()
        );
        assert_eq!(text(&other, "SELECT status FROM screening_jobs"), "failed");
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn grouping_order_sources_and_hypothetical() {
    let mut db = db();
    for i in [3, 2, 4, 5] {
        more(&db, i)
    }
    run(&mut db, vec![approach(NOW)]);
    assert_eq!(
        text(
            &db,
            "SELECT id FROM screening_jobs WHERE status='completed'"
        ),
        "j1"
    );
    assert_eq!(
        text(&db, "SELECT screened_status FROM trajectories WHERE id='a'"),
        "not_screened"
    );
    assert_eq!(
        text(&db, "SELECT tca_gps_nanos FROM cdms"),
        "1419724818123000000"
    );
    let doc: Value = serde_json::from_str(&text(&db, "SELECT file_json FROM cdms")).unwrap();
    assert_eq!(doc["TCA"], "2025-01-01T00:00:00.123Z");
    assert_eq!(doc["OBJECT2"]["HARD_BODY_RADIUS"], 2.);
    assert_eq!(doc["OBJECT1"]["MANEUVERABLE"], true);
    assert_eq!(doc["MESSAGE_ID"], text(&db, "SELECT id FROM cdms"));
    run(&mut db, vec![approach(NOW + 1_200_000)]);
    assert_eq!(n(&db, "SELECT count(*) FROM events"), 1);
    assert_eq!(n(&db, "SELECT is_active FROM cdms WHERE seq=1"), 0);
    db.execute(
        "UPDATE screening_jobs SET trajectory_id='b',against_trajectory_id='a' WHERE id='j3'",
        [],
    )
    .unwrap();
    run(&mut db, vec![approach(NOW - 1_200_000)]);
    assert_eq!(n(&db, "SELECT count(*) FROM events"), 1);
    assert_eq!(n(&db, "SELECT sum(is_active) FROM cdms"), 2);
    run(&mut db, vec![approach(NOW + 1_200_001)]);
    assert_eq!(n(&db, "SELECT count(*) FROM events"), 2);
    db.execute(
        "UPDATE trajectories SET upload_type='hypothetical' WHERE id='a'",
        [],
    )
    .unwrap();
    run(&mut db, vec![approach(NOW)]);
    assert_eq!(
        n(
            &db,
            "SELECT count(*) FROM cdms WHERE event_id IS NULL AND is_hypothetical=1"
        ),
        1
    );
    assert_eq!(n(&db, "SELECT count(*) FROM events"), 2);
}

#[test]
fn promotion_requires_complete_primary_and_all_known_probabilities() {
    for (pc, promoted) in [(Some(0.01), true), (Some(0.01001), false), (None, false)] {
        let mut db = db();
        more(&db, 2);
        let mut e = approach(NOW);
        e.probability_of_collision = pc;
        if pc.is_none() {
            e.pc_failure_reason = "missing radius".into();
            e.low_relative_speed = true;
            db.execute("UPDATE objects SET hard_body_radius=0 WHERE id='o1'", [])
                .unwrap();
        }
        run(&mut db, vec![e]);
        assert_eq!(n(&db, "SELECT count(*) FROM catalog"), 0);
        if pc.is_none() {
            let doc: Value =
                serde_json::from_str(&text(&db, "SELECT file_json FROM cdms")).unwrap();
            assert!(doc["COLLISION_PROBABILITY"].is_null());
            assert!(doc["OBJECT1"]["HARD_BODY_RADIUS"].is_null());
            assert_eq!(doc["COMMENT"].as_array().unwrap().len(), 3);
            db.execute("UPDATE objects SET hard_body_radius=1 WHERE id='o1'", [])
                .unwrap();
        }
        run(&mut db, vec![approach(NOW)]);
        assert_eq!(n(&db, "SELECT count(*) FROM catalog"), i64::from(promoted));
        assert_eq!(
            text(&db, "SELECT screened_status FROM trajectories WHERE id='b'"),
            "not_screened"
        );
        assert_eq!(
            text(&db, "SELECT screened_status FROM trajectories WHERE id='a'"),
            if promoted {
                "candidate_to_definitive"
            } else {
                "screened"
            }
        );
    }
    let mut db = db();
    run(&mut db, vec![]);
    assert_eq!(n(&db, "SELECT count(*) FROM catalog"), 1);
}

#[test]
fn failures_rollback_all_effects_and_duplicate_rejected() {
    let mut db = db();
    more(&db, 2);
    run(&mut db, vec![approach(NOW)]);
    let d = claim(&mut db, "worker", NOW).unwrap().unwrap();
    let r = result(&d, vec![approach(NOW), approach(NOW + 2_000_000)]);
    for table in ["cdms", "catalog"] {
        db.execute_batch(&format!("CREATE TRIGGER abort_test BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'injected'); END;")).unwrap();
        assert!(
            finish(&mut db, &d, &r, NOW + 1)
                .unwrap_err()
                .to_string()
                .contains("injected")
        );
        db.execute_batch("DROP TRIGGER abort_test").unwrap();
        assert_eq!(n(&db, "SELECT count(*) FROM events"), 1);
        assert_eq!(n(&db, "SELECT count(*) FROM cdms"), 1);
        assert_eq!(n(&db, "SELECT is_active FROM cdms"), 1);
        assert_eq!(n(&db, "SELECT value FROM stream_seq WHERE name='cdms'"), 1);
        assert_eq!(
            text(&db, "SELECT status FROM screening_jobs WHERE id='j2'"),
            "dispatched"
        );
        assert_eq!(
            text(&db, "SELECT screened_status FROM trajectories WHERE id='a'"),
            "not_screened"
        );
    }
    let mut bad = r.clone();
    bad.approaches[1].probability_of_collision = Some(f64::NAN);
    assert!(finish(&mut db, &d, &bad, NOW + 1).is_err());
    finish(&mut db, &d, &r, NOW + 1).unwrap();
    assert!(finish(&mut db, &d, &r, NOW + 1).is_err());
    assert_eq!(n(&db, "SELECT count(*) FROM cdms"), 3);
    assert_eq!(n(&db, "SELECT count(*) FROM events"), 2);
}

#[test]
fn compute_through_commit_and_disjoint_failure() {
    for disjoint in [true, false] {
        let mut db = db();
        let d = claim(&mut db, "worker", NOW).unwrap().unwrap();
        let mut j = super::super::tests::crossing();
        j.job_id = d.key();
        for point in &mut j.primary.as_mut().unwrap().states {
            point.epoch_ms += NOW;
        }
        let b = j.secondary.as_mut().unwrap();
        b.hard_body_radius_km = 0.002;
        for point in &mut b.states {
            point.epoch_ms += NOW + if disjoint { 60_000 } else { 0 };
        }
        let r = job::execute(j, &AtomicBool::new(false), Duration::from_secs(2));
        finish(&mut db, &d, &r, NOW + 1).unwrap();
        if disjoint {
            assert_eq!(text(&db, "SELECT status FROM screening_jobs"), "failed");
            assert_eq!(n(&db, "SELECT count(*) FROM catalog"), 0);
            assert_eq!(n(&db, "SELECT count(*) FROM cdms"), 0);
        } else {
            let doc: Value =
                serde_json::from_str(&text(&db, "SELECT file_json FROM cdms")).unwrap();
            assert_eq!(doc["TCA"], "2025-01-01T00:00:30.123Z");
            assert_eq!(doc["RELATIVE_SPEED"], 10.);
            assert!(
                (doc["COLLISION_PROBABILITY"].as_f64().unwrap() - (1. - (-0.00225f64).exp())).abs()
                    < 1e-8
            );
            assert_eq!(n(&db, "SELECT count(*) FROM catalog"), 1);
        }
    }
}

#[test]
fn failure_attribution_requires_matching_side_and_identifier() {
    for (error, status, a, b) in [
        (
            "missing file (primary=a)",
            JobStatus::Failed,
            "unknown_trajectory_fetching_error",
            "not_screened",
        ),
        (
            "Unable to sample trajectory (secondary=b)",
            JobStatus::Failed,
            "not_screened",
            "failed_interpolation",
        ),
        (
            "sampling (primary=b)",
            JobStatus::Failed,
            "not_screened",
            "not_screened",
        ),
        (
            "fetch (secondary=b)",
            JobStatus::Timeout,
            "not_screened",
            "not_screened",
        ),
        (
            "interpolate (primary=a) (secondary=b)",
            JobStatus::Failed,
            "not_screened",
            "not_screened",
        ),
        (
            "fetch and sampling (primary=a)",
            JobStatus::Failed,
            "not_screened",
            "not_screened",
        ),
        (
            "failed (secondary=b)",
            JobStatus::Failed,
            "not_screened",
            "not_screened",
        ),
    ] {
        let mut db = db();
        let d = claim(&mut db, "worker", NOW).unwrap().unwrap();
        let mut r = result(&d, vec![]);
        r.status = status as i32;
        r.error = error.into();
        finish(&mut db, &d, &r, NOW + 1).unwrap();
        assert_eq!(
            text(&db, "SELECT screened_status FROM trajectories WHERE id='a'"),
            a
        );
        assert_eq!(
            text(&db, "SELECT screened_status FROM trajectories WHERE id='b'"),
            b
        );
    }
}

#[test]
fn uploaded_job_loads_through_screening_and_commits_once() {
    let mut db = crate::feeds::upload::tests::queued();
    let d = claim(&mut db, "worker", NOW).unwrap().unwrap();
    let (j, _, _) = d.job(&db).unwrap();
    let mut r = ScreeningResult {
        job_id: j.job_id.clone(),
        status: JobStatus::Completed as i32,
        ..Default::default()
    };
    r.approaches = job::evaluate(Some(&db), &mut r.input_sha256, &j, || Ok(())).unwrap();
    assert_eq!(r.input_sha256.len(), 32);
    assert!(r.approaches.is_empty());
    finish(&mut db, &d, &r, NOW + 1).unwrap();
    assert!(finish(&mut db, &d, &r, NOW + 2).is_err());
    assert_eq!(
        text(
            &db,
            "SELECT screened_status FROM trajectories WHERE object_id='y'"
        ),
        "screened"
    );
    assert!(claim(&mut db, "worker", NOW + 3).unwrap().is_none());
}
