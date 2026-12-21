use super::*;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{
    Request, Response, Status, Streaming,
    transport::{Server, ServerTlsConfig},
};
use wire::{
    DispatchJob, ScreeningJob, ServerMessage, StateVector, TrajectorySample,
    worker_control_server::{WorkerControl, WorkerControlServer},
};

pub(super) fn crossing() -> ScreeningJob {
    let track = |id: &str, dy: f64| TrajectorySample {
        trajectory_id: id.into(),
        hard_body_radius_km: 0.001,
        states: [0, 60000]
            .map(|epoch_ms| StateVector {
                epoch_ms,
                px: 6900.,
                py: dy * (epoch_ms as f64 / 1000. - 30.),
                vy: dy,
                vz: 5.,
                covariance: (0..36)
                    .map(|i| if i % 7 == 0 { 0.001 } else { 0. })
                    .collect(),
                ..Default::default()
            })
            .to_vec(),
        ..Default::default()
    };
    ScreeningJob {
        job_id: "job:2".into(),
        primary: Some(track("a", 0.)),
        secondary: Some(track("b", 10.)),
        max_sample_points: 4000,
    }
}

#[test]
fn invalid_cancel_and_deadline() {
    let flag = AtomicBool::new(false);
    let run = |job| job::execute(job, &flag, Duration::from_secs(10));
    let mut j = crossing();
    for point in &mut j.secondary.as_mut().unwrap().states {
        point.epoch_ms += 60_000;
    }
    let disjoint = run(j);
    assert_eq!(disjoint.status(), JobStatus::Failed);
    assert!(disjoint.error.contains("overlap"));
    let mut j = crossing();
    j.primary.as_mut().unwrap().states[0].covariance.pop();
    assert_eq!(run(j).status(), JobStatus::Failed);
    let mut j = crossing();
    j.secondary
        .as_mut()
        .unwrap()
        .states
        .resize(16385, StateVector::default());
    assert_eq!(run(j).status(), JobStatus::Failed);
    assert_eq!(
        job::execute(crossing(), &flag, Duration::ZERO).status(),
        JobStatus::Timeout
    );
    flag.store(true, Ordering::Relaxed);
    assert_eq!(run(crossing()).status(), JobStatus::Timeout);
    assert!(endpoint("127.0.0.1:50051", true, true).is_err());
    assert!(endpoint("192.0.2.1:50051", true, false).is_err());
}

type ServerReply = std::result::Result<ServerMessage, Status>;
type TestSession = (Streaming<WorkerMessage>, mpsc::Sender<ServerReply>);
#[derive(Clone)]
struct Harness(mpsc::Sender<TestSession>);
#[tonic::async_trait]
impl WorkerControl for Harness {
    type ConnectStream = ReceiverStream<std::result::Result<ServerMessage, Status>>;
    async fn connect(
        &self,
        r: Request<Streaming<WorkerMessage>>,
    ) -> std::result::Result<Response<Self::ConnectStream>, Status> {
        let (tx, rx) = mpsc::channel(8);
        self.0
            .send((r.into_inner(), tx))
            .await
            .map_err(|_| Status::unavailable("closed"))?;
        Ok(Response::new(ReceiverStream::new(rx)))
    }
}

async fn roundtrip(tls: bool) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (tx, mut sessions) = mpsc::channel(2);
    let mut server = Server::builder();
    if tls {
        let read = |f: &str| {
            std::fs::read(std::path::Path::new(&env::var("SS_TEST_PKI").unwrap()).join(f)).unwrap()
        };
        server = server
            .tls_config(
                ServerTlsConfig::new()
                    .identity(Identity::from_pem(read("server.crt"), read("server.key")))
                    .client_ca_root(Certificate::from_pem(read("ca.crt"))),
            )
            .unwrap();
    }
    let server = tokio::spawn(
        server
            .add_service(WorkerControlServer::new(Harness(tx)))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    if tls {
        let dir = std::path::PathBuf::from(env::var("SS_TEST_PKI").unwrap());
        let ca = |name: &str| Certificate::from_pem(std::fs::read(dir.join(name)).unwrap());
        for tls in [
            ClientTlsConfig::new().ca_certificate(ca("ca.crt")),
            ClientTlsConfig::new()
                .ca_certificate(ca("other.crt"))
                .identity(Identity::from_pem(
                    std::fs::read(dir.join("client.crt")).unwrap(),
                    std::fs::read(dir.join("client.key")).unwrap(),
                )),
        ] {
            let ep = Endpoint::from_shared(format!("https://{address}"))
                .unwrap()
                .tls_config(tls)
                .unwrap();
            if let Ok(channel) = ep.connect().await {
                let call = WorkerControlClient::new(channel)
                    .connect(tokio_stream::empty::<WorkerMessage>())
                    .await;
                assert!(call.is_err());
            }
            assert!(sessions.try_recv().is_err());
        }
    }
    let config = Config {
        endpoint: endpoint(&address, !tls, tls).unwrap(),
        hello: WorkerHello {
            worker_id: "offline".into(),
            version: "1.0.0".into(),
            concurrency: 1,
            ..Default::default()
        },
        deadline: Duration::from_secs(5),
    };
    let worker = tokio::spawn(async move { monitor(config).await.unwrap() });
    for attempt in 0..2 {
        let (mut stream, commands) = sessions.recv().await.unwrap();
        assert!(
            matches!(stream.message().await.unwrap().unwrap().payload,Some(Out::Hello(h)) if h.worker_id=="offline" && h.concurrency==1)
        );
        if attempt == 0 {
            drop(commands);
            continue;
        }
        let message = |p| Ok(ServerMessage { payload: Some(p) });
        commands
            .send(message(In::Dispatch(DispatchJob {
                job: Some(crossing()),
            })))
            .await
            .unwrap();
        let mut received = false;
        let mut heartbeat = false;
        while !received || !heartbeat {
            match stream.message().await.unwrap().unwrap().payload.unwrap() {
                Out::Result(r) => {
                    assert_eq!(r.status(), JobStatus::Completed);
                    assert_eq!(r.job_id, "job:2");
                    assert_eq!(r.approaches.len(), 1);
                    let e = &r.approaches[0];
                    assert_eq!(e.tca_epoch_ms, 30000);
                    assert!(e.total_miss_distance_km < 1e-6);
                    assert!(
                        (e.probability_of_collision.unwrap() - (1. - (-0.001_f64).exp())).abs()
                            < 1e-6
                    );
                    received = true;
                }
                Out::Heartbeat(_) => heartbeat = true,
                _ => panic!("unexpected message"),
            }
        }
        commands.send(message(In::Shutdown(true))).await.unwrap();
        assert!(matches!(
            stream.message().await.unwrap().unwrap().payload,
            Some(Out::Draining(true))
        ));
    }
    worker.await.unwrap();
    server.abort();
}

#[tokio::test]
async fn reconnect_and_dispatch() {
    timeout(Duration::from_secs(18), roundtrip(false))
        .await
        .unwrap()
}
#[tokio::test]
#[ignore = "requires ephemeral SS_TEST_PKI and SPACE_SAFETY_GRPC_CA/CERT/KEY"]
async fn mutual_tls() {
    timeout(Duration::from_secs(18), roundtrip(true))
        .await
        .unwrap()
}

#[tokio::test]
async fn bounded_dispatch_and_cancel() {
    let cfg = Config {
        endpoint: endpoint("127.0.0.1:50051", true, false).unwrap(),
        hello: WorkerHello {
            concurrency: 1,
            ..Default::default()
        },
        deadline: Duration::from_secs(10),
    };
    let (tx, mut rx) = mpsc::channel(2);
    let mut jobs = Jobs::default();
    jobs.dispatch(crossing(), &cfg, &tx).await.unwrap();
    assert!(jobs.dispatch(crossing(), &cfg, &tx).await.is_err());
    let mut other = crossing();
    other.job_id = "job:3".into();
    jobs.dispatch(other, &cfg, &tx).await.unwrap();
    let Some(Out::Result(rejection)) = rx.recv().await.unwrap().payload else {
        panic!("expected rejection")
    };
    assert_eq!(rejection.status(), JobStatus::Timeout);
    assert_eq!(rejection.job_id, "job:3");
    assert_eq!(jobs.tasks.len(), 1);
    jobs.cancel_all();
    assert!(jobs.flags["job:2"].load(Ordering::Relaxed));
    jobs.tasks.join_next().await.unwrap().unwrap();
}
