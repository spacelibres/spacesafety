use super::super::tests::{db, more};
use super::*;
use crate::worker::{job, tests::crossing, wire::worker_control_client::WorkerControlClient};
use std::sync::atomic::AtomicBool;
use tokio_stream::wrappers::TcpListenerStream;

fn batch() -> Batch {
    let db = db();
    db.execute_batch("UPDATE objects SET norad_id=CASE id WHEN 'o1' THEN 1 ELSE 2 END;")
        .unwrap();
    Batch::new(db, now_ms().unwrap())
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
    job::execute(j, &AtomicBool::new(false), Duration::from_secs(1))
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
