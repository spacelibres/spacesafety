use super::super::tests::{db, more};
use super::*;
use crate::worker::{job, tests::crossing, wire::worker_control_client::WorkerControlClient};
use std::sync::atomic::AtomicBool;
use tokio_stream::wrappers::TcpListenerStream;

fn batch() -> Batch {
    let db = db();
    db.execute_batch("UPDATE objects SET norad_id=CASE id WHEN 'o1' THEN 1 ELSE 2 END;")
        .unwrap();
    let mut b = Batch::new(db, now_ms().unwrap());
    for id in ["a", "b"] {
        b.inputs.insert(
            id.into(),
            Fingerprint {
                digest: [0; 32],
                summary: Value::Null,
            },
        );
    }
    b
}

fn compute(mut j: wire::ScreeningJob) -> wire::ScreeningResult {
    let fixture = crossing();
    j.primary.as_mut().unwrap().states = fixture.primary.unwrap().states;
    j.secondary.as_mut().unwrap().states = fixture.secondary.unwrap().states;
    for track in [j.primary.as_mut().unwrap(), j.secondary.as_mut().unwrap()] {
        for point in &mut track.states {
            point.epoch_ms += 1_735_689_600_000;
        }
    }
    let digest = batch().expected(&j).unwrap();
    let mut r = job::execute(j, &AtomicBool::new(false), Duration::from_secs(1));
    r.input_sha256 = digest.to_vec();
    r
}

#[test]
fn crossing_report_and_invalid_results() {
    for case in 0..4 {
        let mut b = batch();
        if case == 1 {
            b.db.execute("UPDATE objects SET hard_body_radius=0 WHERE id='o2'", [])
                .unwrap();
        }
        b.workers.insert(1, "one".into());
        let (l, job) = b.dispatch(1).unwrap().unwrap();
        assert!(b.report().is_err());
        let mut r = compute(job);
        let mut wrong = r.clone();
        wrong.job_id.clear();
        assert!(b.accept(1, &l, wrong).is_err());
        assert_eq!(b.counts().unwrap(), (0, 1));
        if case == 2 {
            r.approaches[0].rtn_r = f64::NAN;
        }
        if case == 3 {
            r.approaches[0].probability_of_collision = Some(2.);
        }
        if case >= 2 {
            assert!(b.accept(1, &l, r).is_err());
            assert!(b.report().is_err());
            continue;
        }
        b.accept(1, &l, r.clone()).unwrap();
        assert!(b.accept(1, &l, r).is_err());
        let report = b.report().unwrap();
        assert_eq!(report["completed_by"]["one"], 1);
        assert_eq!(report["events"], 1);
        let event = &report["pairs"][0]["events"][0];
        assert_eq!(event["tca_epoch_ms"], 1_735_689_630_000i64);
        assert_eq!(event["distance_m"], 0.);
        assert_eq!(event["relative_speed_km_s"], 10.);
        if case == 1 {
            assert!(event["pc"].is_null());
        } else {
            assert!((event["pc"].as_f64().unwrap() - (1. - (-0.00225f64).exp())).abs() < 1e-8);
        }
    }
}

#[test]
fn disconnect_only_releases_own_jobs_and_stops_at_three() {
    let mut b = batch();
    more(&b.db, 2);
    b.workers.insert(1, "one".into());
    b.workers.insert(2, "two".into());
    let (mut first, j) = b.dispatch(1).unwrap().unwrap();
    let r = compute(j);
    let (second, j) = b.dispatch(2).unwrap().unwrap();
    assert!(b.accept(2, &first, r.clone()).is_err());
    first.started -= NETWORK_TIMEOUT;
    assert!(b.accept(1, &first, r).is_err());
    b.disconnect(1).unwrap();
    assert_eq!(b.counts().unwrap(), (1, 1));
    b.accept(2, &second, compute(j)).unwrap();
    for id in [3, 4] {
        b.workers.insert(id, "one".into());
        b.dispatch(id).unwrap().unwrap();
        b.disconnect(id).unwrap();
    }
    assert!(b.finished());
    assert!(b.report().is_err());
    assert_eq!(
        b.db.query_row(
            "SELECT count(*) FROM screening_jobs WHERE status='failed' AND attempts=3",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

async fn connect(
    addr: &str,
) -> (
    mpsc::Sender<wire::WorkerMessage>,
    Streaming<wire::ServerMessage>,
) {
    let channel = tonic::transport::Endpoint::from_shared(format!("http://{addr}"))
        .unwrap()
        .connect()
        .await
        .unwrap();
    let (tx, rx) = mpsc::channel(8);
    tx.send(wire::WorkerMessage {
        payload: Some(Message::Hello(wire::WorkerHello {
            worker_id: "node".into(),
            version: "1.0.0".into(),
            concurrency: 1,
            ..Default::default()
        })),
    })
    .await
    .unwrap();
    let stream = WorkerControlClient::new(channel)
        .connect(ReceiverStream::new(rx))
        .await
        .unwrap()
        .into_inner();
    (tx, stream)
}

async fn receive(stream: &mut Streaming<wire::ServerMessage>) -> wire::ScreeningJob {
    let Some(Command::Dispatch(d)) = stream.message().await.unwrap().unwrap().payload else {
        panic!("expected dispatch")
    };
    d.job.unwrap()
}

#[tokio::test]
async fn stream_reconnect_fences_late_result_and_commits_once() {
    tokio::time::timeout(Duration::from_secs(8), async {
        let svc = Service(Arc::new(Mutex::new(batch())));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(
            Server::builder()
                .add_service(WorkerControlServer::new(svc.clone()))
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );
        let (tx, mut stream) = connect(&addr).await;
        let old = receive(&mut stream).await;
        drop((stream, tx));
        while !svc.0.lock().unwrap().workers.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let pending = svc
            .queue(Request::new(wire::QueueRequest { limit: 1 }))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(pending.jobs[0].job_id, "j1");
        let (tx, mut stream) = connect(&addr).await;
        let current = receive(&mut stream).await;
        assert_eq!(old.job_id, "j1:1");
        assert_eq!(current.job_id, "j1:2");
        let mut stale = compute(old);
        stale.approaches.clear();
        let good = compute(current);
        for r in [stale, good.clone(), good] {
            tx.send(wire::WorkerMessage {
                payload: Some(Message::Result(r)),
            })
            .await
            .unwrap();
        }
        assert!(matches!(
            stream.message().await.unwrap().unwrap().payload,
            Some(Command::Shutdown(true))
        ));
        drop(tx);
        let b = svc.0.lock().unwrap();
        let report = b.report().unwrap();
        assert_eq!(report["cdms"], 1);
        assert_eq!(report["event_groups"], 1);
        assert_eq!(report["pairs"][0]["attempts"], 2);
        assert_eq!(
            b.db.query_row("SELECT trajectory_id FROM catalog", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "a"
        );
        server.abort();
    })
    .await
    .unwrap();
}

fn mixed() -> Connection {
    let db = db();
    db.execute_batch("CREATE TABLE itc_origins(trajectory_id TEXT,norad_id INTEGER);
        CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT);
        UPDATE trajectories SET point_count=6,start_at='2025-01-01T00:00:00Z',end_at='2025-01-01T00:05:00Z',
        file_format=CASE id WHEN 'a' THEN 'utc' ELSE 'oem' END;").unwrap();
    for (id, kind, x) in [("a", "utc", "6900"), ("b", "oem", "7100")] {
        db.execute(
            "INSERT INTO trajectory_files VALUES(?1,?2)",
            params![id, crate::feeds::tests::fixture(kind).replace("6900", x)],
        )
        .unwrap();
    }
    db
}
#[test]
fn snapshot_identity_order_and_duplicates() {
    let db = mixed();
    let ids = ["a".to_owned(), "b".to_owned()];
    let b = Batch::from_snapshot(&db, Some(&ids)).unwrap();
    let a = &b.inputs["a"];
    let other = &b.inputs["b"];
    assert_ne!(
        input::pair(a, other, [0.; 2]),
        input::pair(other, a, [0.; 2])
    );
    assert_ne!(
        input::pair(a, other, [1., 2.]),
        input::pair(a, other, [2., 1.])
    );
    db.execute_batch(include_str!("../../../environment.sql"))
        .unwrap();
    db.execute_batch("INSERT INTO environment_snapshot VALUES('CelesTrak EOP CSV',lower(hex(zeroblob(32))),'2025-01-02','t',2);
        INSERT INTO earth_orientation VALUES(60676,0.1,0.2,0.15,0,0,0,0,0,37),(60677,0.1,0.2,0.15,0,0,0,0,0,37);
        UPDATE trajectory_files SET file_text=replace(file_text,'EME2000','ITRF2000') WHERE trajectory_id='b';").unwrap();
    let read = || Fingerprint::read(&db, "b", "o2").unwrap().0.digest;
    let before = read();
    db.execute(
        "UPDATE environment_snapshot SET sha256=?1",
        ["a".repeat(64)],
    )
    .unwrap();
    assert_ne!(before, read());
    assert_eq!(
        a.digest,
        Fingerprint::read(&db, "a", "o1").unwrap().0.digest
    );
    db.execute("UPDATE objects SET norad_id=42", []).unwrap();
    assert!(Batch::from_snapshot(&db, Some(&ids)).is_err());
    db.execute_batch("UPDATE objects SET norad_id=NULL;UPDATE trajectories SET object_id='o1'")
        .unwrap();
    assert!(Batch::from_snapshot(&db, Some(&ids)).is_err());
}

#[tokio::test]
async fn mixed_zero_events_require_matching_inputs() {
    tokio::time::timeout(Duration::from_secs(8), async {
        let db = mixed();
        let b = Batch::from_snapshot(&db, Some(&["a".into(), "b".into()])).unwrap();
        let svc = Service(Arc::new(Mutex::new(b)));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(
            Server::builder()
                .add_service(WorkerControlServer::new(svc.clone()))
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );
        for attempt in 1..=3 {
            let (tx, mut stream) = connect(&addr).await;
            let j = receive(&mut stream).await;
            db.execute(
                "UPDATE trajectory_files SET file_text=?1 WHERE trajectory_id='b'",
                [crate::feeds::tests::fixture("oem")
                    .replace("6900", if attempt == 2 { "7200" } else { "7100" })],
            )
            .unwrap();
            let mut r = wire::ScreeningResult {
                job_id: j.job_id.clone(),
                status: wire::JobStatus::Completed as i32,
                ..Default::default()
            };
            r.approaches = job::evaluate(Some(&db), &mut r.input_sha256, &j, || Ok(())).unwrap();
            assert!(r.approaches.is_empty());
            if attempt == 1 {
                r.input_sha256.clear();
            }
            tx.send(wire::WorkerMessage {
                payload: Some(Message::Result(r)),
            })
            .await
            .unwrap();
            assert!(matches!(
                stream.message().await.unwrap().unwrap().payload,
                Some(Command::Shutdown(true))
            ));
            drop((tx, stream));
            while !svc.0.lock().unwrap().workers.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let b = svc.0.lock().unwrap();
            if attempt < 3 {
                assert_eq!(b.counts().unwrap(), (1, 0));
                assert!(b.report().is_err());
            } else {
                let report = b.report().unwrap();
                assert_eq!(report["input_mismatches"], 2);
                assert_eq!(report["events"], 0);
                assert_eq!(report["pairs"][0]["attempts"], 3);
                assert!(report["pairs"][0]["primary"].is_null());
                assert_eq!(report["pairs"][0]["secondary_trajectory_id"], "b");
            }
        }
        server.abort();
    })
    .await
    .unwrap();
}

fn queue_path(label: &str) -> String {
    std::env::temp_dir()
        .join(format!(
            "spacesafety-{label}-{}-{}.ssqueue",
            std::process::id(),
            now_ms().unwrap()
        ))
        .to_str()
        .unwrap()
        .to_owned()
}
fn resume_file(path: &str) -> Result<Batch> {
    Batch::restore(checkpoint::open(path, false)?, || Ok(mixed()))
}

#[test]
fn exclusive_recovery_preserves_attempts_and_fences_stale_results() {
    let path = queue_path("attempts");
    let ids = ["a".into(), "b".into()];
    let mut b = Batch::initialize(
        checkpoint::open(&path, true).unwrap(),
        &mixed(),
        Some(&ids),
        true,
    )
    .unwrap();
    assert!(checkpoint::open(&path, true).is_err());
    assert!(resume_file(&path).is_err());
    b.workers.insert(1, "node".into());
    let (old, j) = b.dispatch(1).unwrap().unwrap();
    let mut r = compute(j);
    r.input_sha256 = old.expected.to_vec();
    drop(b);
    let changed = mixed();
    changed
        .execute(
            "UPDATE trajectory_files SET file_text=replace(file_text,'7100','7200')",
            [],
        )
        .unwrap();
    assert!(Batch::restore(checkpoint::open(&path, false).unwrap(), || Ok(changed)).is_err());
    let mut second = resume_file(&path).unwrap();
    assert!(resume_file(&path).is_err());
    second.workers.insert(1, "node".into());
    let (next, _) = second.dispatch(1).unwrap().unwrap();
    assert_eq!(next.dispatch.attempt, 2);
    assert!(second.accept(1, &old, r.clone()).is_err());
    r.input_sha256.clear();
    assert!(second.accept(1, &next, r).is_err());
    drop(second);
    let mut third = resume_file(&path).unwrap();
    assert_eq!(third.mismatches, 1);
    third.workers.insert(2, "other".into());
    assert_eq!(third.dispatch(2).unwrap().unwrap().0.dispatch.attempt, 3);
    drop(third);
    assert!(resume_file(&path).is_err());
    let db = Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM screening_jobs WHERE status='failed' AND attempts=3",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    drop(db);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn report_failure_rolls_back_event_and_completed_replay_needs_no_source() {
    let path = queue_path("events");
    let ids = ["a".into(), "b".into()];
    let source = mixed();
    let mut b = Batch::initialize(
        checkpoint::open(&path, true).unwrap(),
        &source,
        Some(&ids),
        true,
    )
    .unwrap();
    b.workers.insert(1, "node".into());
    let (l, j) = b.dispatch(1).unwrap().unwrap();
    let mut result = compute(j);
    result.input_sha256 = l.expected.to_vec();
    assert_eq!(result.approaches.len(), 1);
    b.db.execute_batch("CREATE TRIGGER stop_report BEFORE INSERT ON replay_reports BEGIN SELECT RAISE(ABORT,'full'); END;").unwrap();
    assert!(b.accept(1, &l, result.clone()).is_err());
    assert_eq!(b.counts().unwrap(), (0, 1));
    assert!(b.details.is_empty());
    for table in ["events", "cdms", "replay_reports"] {
        assert_eq!(
            b.db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    b.db.execute_batch("DROP TRIGGER stop_report;").unwrap();
    b.accept(1, &l, result).unwrap();
    let report = b.report().unwrap();
    assert_eq!(report["cdms"], 1);
    assert_eq!(report["event_groups"], 1);
    drop(b);
    for _ in 0..2 {
        let restored = Batch::restore(checkpoint::open(&path, false).unwrap(), || {
            panic!("offline report opened source")
        })
        .unwrap();
        assert_eq!(restored.report().unwrap(), report);
    }
    let db = Connection::open(&path).unwrap();
    db.execute("DELETE FROM replay_reports", []).unwrap();
    drop(db);
    assert!(resume_file(&path).is_err());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn failed_preflight_leaves_no_partial_batch() {
    let path = queue_path("preflight");
    let src = mixed();
    src.execute("DELETE FROM trajectory_files WHERE trajectory_id='b'", [])
        .unwrap();
    assert!(
        Batch::initialize(
            checkpoint::open(&path, true).unwrap(),
            &src,
            Some(&["a".into(), "b".into()]),
            true
        )
        .is_err()
    );
    let db = Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM sqlite_master", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(db);
    assert!(resume_file(&path).is_err());
    std::fs::remove_file(path).unwrap();
}

#[path = "../../../../tests/https/oem.rs"]
mod fixture;

#[tokio::test]
async fn contracts_retry_after_disconnect_and_timeout() {
    tokio::time::timeout(Duration::from_secs(10), retry_sequence())
        .await
        .unwrap();
}
async fn retry_sequence() {
    let db = mixed();
    db.execute_batch(
        "UPDATE trajectories SET file_format='oem',point_count=11,end_at='2025-01-01T00:10:00Z';",
    )
    .unwrap();
    for id in ["a", "b"] {
        db.execute(
            "UPDATE trajectory_files SET file_text=?1 WHERE trajectory_id=?2",
            params![fixture::oem("2025-01-01", id == "b"), id],
        )
        .unwrap();
    }
    // Replay snapshots intentionally discard unverified catalogue radii.
    // Exercise dispatch from a queue with explicit operator measurements.
    let mut batch = Batch::new(super::super::tests::db(), now_ms().unwrap());
    batch
        .db
        .execute_batch("UPDATE objects SET hard_body_radius=CASE id WHEN 'o1' THEN 2 ELSE 1 END;")
        .unwrap();
    for (tid, oid) in [("a", "o1"), ("b", "o2")] {
        batch
            .inputs
            .insert(tid.into(), Fingerprint::read(&db, tid, oid).unwrap().0);
    }
    let svc = Service(Arc::new(Mutex::new(batch)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let server = tokio::spawn(
        Server::builder()
            .add_service(WorkerControlServer::new(svc.clone()))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );

    let mut stale = None;
    for attempt in 1..=3 {
        let (tx, mut stream) = connect(&addr).await;
        let j = receive(&mut stream).await;
        assert!(j.job_id.ends_with(&format!(":{attempt}")));
        assert_eq!(j.primary.as_ref().unwrap().hard_body_radius_km, 0.002);
        assert_eq!(j.secondary.as_ref().unwrap().hard_body_radius_km, 0.001);
        let mut r = wire::ScreeningResult {
            job_id: j.job_id.clone(),
            status: wire::JobStatus::Completed as i32,
            ..Default::default()
        };
        let events = job::evaluate(Some(&db), &mut r.input_sha256, &j, || Ok(())).unwrap();
        match attempt {
            1 => stale = Some(r),
            2 => {
                r.status = wire::JobStatus::Timeout as i32;
                for msg in [
                    Message::Draining(true),
                    Message::Result(stale.take().unwrap()),
                    Message::Result(r),
                ] {
                    tx.send(wire::WorkerMessage { payload: Some(msg) })
                        .await
                        .unwrap();
                }
            }
            _ => {
                r.approaches = events;
                tx.send(wire::WorkerMessage {
                    payload: Some(Message::Result(r)),
                })
                .await
                .unwrap();
            }
        }
        if attempt > 1 {
            assert!(matches!(
                stream.message().await.unwrap().unwrap().payload,
                Some(Command::Shutdown(true))
            ));
        }
        drop((tx, stream));
        while !svc.0.lock().unwrap().workers.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let b = svc.0.lock().unwrap();
        if attempt < 3 {
            assert_eq!(b.counts().unwrap(), (1, 0));
            let reason: String =
                b.db.query_row(
                    "SELECT last_error FROM screening_jobs WHERE status='pending' AND attempts=?1",
                    [attempt],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(
                reason,
                if attempt == 1 {
                    "Worker disconnected"
                } else {
                    "worker timeout"
                }
            );
        }
    }
    let report = svc.0.lock().unwrap().report().unwrap();
    assert_eq!(report["input_mismatches"], 0);
    assert_eq!(report["events"], 1);
    assert_eq!(report["cdms"], 1);
    assert_eq!(report["event_groups"], 1);
    assert_eq!(report["pairs"][0]["attempts"], 3);
    let event = &report["pairs"][0]["events"][0];
    assert_eq!(event.get("pc"), Some(&Value::Null));
    assert!(!event["pc_failure_reason"].as_str().unwrap().is_empty());
    assert!((event["distance_m"].as_f64().unwrap() - 250.).abs() < 0.01);
    assert_eq!(
        db.query_row(
            "SELECT attempts FROM screening_jobs WHERE id='j1' AND status='pending'",
            [],
            |r| r.get::<_, i32>(0)
        )
        .unwrap(),
        0
    );
    server.abort();
}
