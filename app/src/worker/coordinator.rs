//! Single read-only ITC replay batch. No production queue mutations.
use super::wire::{
    self,
    coordinator_server::{Coordinator, CoordinatorServer},
    server_message::Payload as Command,
    worker_control_server::{WorkerControl, WorkerControlServer},
    worker_message::Payload as Message,
};
use crate::{Result, store};
use rusqlite::OpenFlags;
use serde_json::{Value, json};
use spacesafety::queue::{Lease, Queue, State};
use std::{
    collections::{BTreeMap, HashMap},
    env,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{
    Request, Response, Status, Streaming,
    transport::{Certificate, Identity, Server, ServerTlsConfig},
};

struct Pair {
    a: usize,
    b: usize,
}
struct Track {
    norad: i64,
    stub: wire::TrajectorySample,
}
struct Batch {
    tracks: Vec<Track>,
    queue: Queue<Pair, Vec<Value>>,
    workers: HashMap<u64, String>,
    completed_by: BTreeMap<String, usize>,
    next: u64,
    start: Instant,
    epoch: i64,
    events: usize,
}
impl Batch {
    fn load() -> Result<Self> {
        let db = store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut q=db.prepare("WITH ranked AS (
 SELECT i.norad_id,t.id,t.object_id,t.state_source,t.companion_id,
 row_number() OVER (PARTITION BY i.norad_id ORDER BY i.epoch DESC,i.received_at DESC,t.id) AS n
 FROM itc_origins i JOIN trajectories t ON t.id=i.trajectory_id WHERE t.file_format='itc')
 SELECT norad_id,id,object_id,state_source,companion_id FROM ranked WHERE n=1 ORDER BY norad_id LIMIT 65")?;
        let mut rows = q.query([])?;
        let mut tracks = vec![];
        while let Some(row) = rows.next()? {
            let norad = row.get::<_, i64>(0)?;
            if norad <= 0 || row.get::<_, Option<String>>(4)?.is_some() {
                return Err("invalid ID or companion ITC".into());
            }
            tracks.push(Track {
                norad,
                stub: wire::TrajectorySample {
                    trajectory_id: row.get(1)?,
                    object_id: row.get(2)?,
                    state_source: row.get(3)?,
                    ..Default::default()
                },
            });
        }
        if !(2..=64).contains(&tracks.len()) {
            return Err("expected 2-64 ITC targets".into());
        }
        Ok(Self::new(
            tracks,
            SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_millis()
                .try_into()?,
        ))
    }
    fn new(tracks: Vec<Track>, epoch: i64) -> Self {
        let n = tracks.len();
        let pairs = (0..n).flat_map(|a| (a + 1..n).map(move |b| Pair { a, b }));
        Self {
            tracks,
            queue: Queue::new(pairs, 3.try_into().unwrap()),
            workers: HashMap::new(),
            completed_by: BTreeMap::new(),
            next: 0,
            start: Instant::now(),
            epoch,
            events: 0,
        }
    }
    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn id(&self, index: usize) -> String {
        format!("{}-{index}", self.epoch)
    }
    fn dispatch(&mut self, session: u64) -> Option<(Lease, wire::ScreeningJob)> {
        let lease = self.queue.claim(session, self.now() + 60000)?;
        let p = &self.queue.entries()[lease.index].task;
        Some((
            lease,
            wire::ScreeningJob {
                job_id: format!("{}:{}", self.id(lease.index), lease.attempt),
                primary: Some(self.tracks[p.a].stub.clone()),
                secondary: Some(self.tracks[p.b].stub.clone()),
                max_sample_points: 4000,
            },
        ))
    }
    fn accept(&mut self, l: Lease, r: wire::ScreeningResult) {
        let Some(worker) = self.workers.get(&l.session) else {
            return;
        };
        if r.job_id != format!("{}:{}", self.id(l.index), l.attempt) {
            return;
        }
        let pair = &self.queue.entries()[l.index].task;
        let has_radius = [pair.a, pair.b]
            .iter()
            .all(|i| self.tracks[*i].stub.hard_body_radius_km > 0.);
        if r.status() != wire::JobStatus::Completed || !r.error.is_empty() {
            self.queue
                .release(l, r.status() == wire::JobStatus::Timeout);
            return;
        }
        let mut events = vec![];
        if self.events + r.approaches.len() > 4096 {
            self.queue.release(l, false);
            return;
        }
        for e in r.approaches {
            let measures = [
                e.total_miss_distance_km,
                e.miss_distance_km,
                e.relative_speed_km_s,
            ];
            let rtn = [e.rtn_r, e.rtn_t, e.rtn_n].map(|x| x * 1000.);
            if measures
                .iter()
                .any(|x| !x.is_finite() || *x < 0. || *x > 1e6)
                || rtn.iter().any(|x| !x.is_finite())
                || [e.cov_xx, e.cov_xy, e.cov_yy]
                    .iter()
                    .any(|x| !x.is_finite())
                || e.probability_of_collision.is_some() && !has_radius
                || e.probability_of_collision.is_some() != e.pc_failure_reason.is_empty()
                || e.pc_failure_reason.len() > 256
                || (rtn[0].hypot(rtn[1]).hypot(rtn[2]) - 1000. * e.total_miss_distance_km).abs()
                    > 1e-5
                || e.probability_of_collision
                    .is_some_and(|p| !(0.0..=1.).contains(&p))
            {
                self.queue.release(l, false);
                return;
            }
            events.push(
                json!({"tca_epoch_ms":e.tca_epoch_ms,"distance_m":e.total_miss_distance_km*1000.,
 "relative_speed_km_s":e.relative_speed_km_s,"primary_rtn_m":rtn,"pc":e.probability_of_collision,
 "pc_failure_reason":e.pc_failure_reason,"low_relative_speed":e.low_relative_speed}),
            );
        }
        let count = events.len();
        if self.queue.complete(l, self.now(), events) {
            self.events += count;
            *self.completed_by.entry(worker.clone()).or_default() += 1;
        }
    }
    fn report(&self) -> Result<Value> {
        let mut pairs = vec![];
        for entry in self.queue.entries() {
            let State::Completed(events) = &entry.state else {
                return Err("incomplete or failed batch".into());
            };
            pairs.push(json!({"primary":self.tracks[entry.task.a].norad,"secondary":self.tracks[entry.task.b].norad,
 "attempts":entry.attempts,"events":events}));
        }
        Ok(
            json!({"scope":"distributed ITC replay","pairs_screened":pairs.len(),"events":self.events,"completed_by":self.completed_by,"pairs":pairs}),
        )
    }
}

#[derive(Clone)]
struct Service(Arc<Mutex<Batch>>);
#[tonic::async_trait]
impl Coordinator for Service {
    async fn health(
        &self,
        _: Request<wire::HealthRequest>,
    ) -> std::result::Result<Response<wire::HealthResponse>, Status> {
        let b = self.0.lock().unwrap();
        Ok(Response::new(wire::HealthResponse {
            ok: true,
            version: env!("CARGO_PKG_VERSION").into(),
            connected_workers: b.workers.len() as u32,
            jobs_queued: b.queue.pending().count() as u32,
            jobs_in_flight: b.queue.in_flight(None) as u32,
        }))
    }
    async fn queue(
        &self,
        request: Request<wire::QueueRequest>,
    ) -> std::result::Result<Response<wire::QueueResponse>, Status> {
        let b = self.0.lock().unwrap();
        let jobs = b
            .queue
            .pending()
            .take(request.into_inner().limit as usize)
            .map(|(index, p)| wire::QueuedJob {
                job_id: b.id(index),
                object1_name: b.tracks[p.a].stub.trajectory_id.clone(),
                object2_name: b.tracks[p.b].stub.trajectory_id.clone(),
                queued_at_ms: b.epoch,
            })
            .collect();
        Ok(Response::new(wire::QueueResponse { jobs }))
    }
}
type Reply = std::result::Result<wire::ServerMessage, Status>;
struct Session {
    service: Service,
    id: u64,
}
impl Drop for Session {
    fn drop(&mut self) {
        let mut b = self.service.0.lock().unwrap();
        b.workers.remove(&self.id);
        b.queue.disconnect(self.id);
    }
}
impl Session {
    async fn pump(
        self,
        mut input: Streaming<wire::WorkerMessage>,
        tx: mpsc::Sender<Reply>,
        capacity: usize,
    ) {
        let mut active = HashMap::<String, Lease>::new();
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        let mut draining = false;
        loop {
            tokio::select! {
                _ = tx.closed() => return,
                _ = tick.tick() => {},
                msg = input.message() => {
                    let Ok(Some(m)) = msg else { return };
                    match m.payload {
                        Some(Message::Result(result)) => {
                            if let Some(l) = active.remove(&result.job_id) {
                                self.service.0.lock().unwrap().accept(l, result);
                            }
                        }
                        Some(Message::Draining(true)) => draining = true,
                        Some(Message::Heartbeat(_)) | Some(Message::Draining(false)) => {},
                        _ => return,
                    }
                }
            }
            let mut b = self.service.0.lock().unwrap();
            if active.values().any(|l| l.deadline_ms <= b.now()) {
                return;
            }
            if b.queue.finished() || draining && active.is_empty() {
                let _ = tx.try_send(Ok(wire::ServerMessage {
                    payload: Some(Command::Shutdown(true)),
                }));
                break;
            }
            while !draining && active.len() < capacity && tx.capacity() > 0 {
                let Some((lease, job)) = b.dispatch(self.id) else {
                    break;
                };
                active.insert(job.job_id.clone(), lease);
                let payload = Command::Dispatch(wire::DispatchJob { job: Some(job) });
                if tx
                    .try_send(Ok(wire::ServerMessage {
                        payload: Some(payload),
                    }))
                    .is_err()
                {
                    return;
                }
            }
        }
        // Keep the request stream open until the peer acknowledges our shutdown.
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            while let Ok(Some(message)) = input.message().await {
                if matches!(message.payload, Some(Message::Draining(true))) {
                    break;
                }
            }
        })
        .await;
    }
}

#[tonic::async_trait]
impl WorkerControl for Service {
    type ConnectStream = ReceiverStream<Reply>;
    async fn connect(
        &self,
        request: Request<Streaming<wire::WorkerMessage>>,
    ) -> std::result::Result<Response<Self::ConnectStream>, Status> {
        let mut stream = request.into_inner();
        let first = tokio::time::timeout(Duration::from_secs(5), stream.message())
            .await
            .map_err(|_| Status::deadline_exceeded("hello timeout"))??;
        let Some(Message::Hello(h)) = first.and_then(|m| m.payload) else {
            return Err(Status::invalid_argument("expected hello"));
        };
        if h.worker_id.is_empty()
            || h.worker_id.len() > 128
            || h.concurrency == 0
            || h.version != "1.0.0"
        {
            return Err(Status::invalid_argument("invalid worker hello"));
        }
        let mut b = self.0.lock().unwrap();
        if b.workers.len() >= 16 || b.workers.values().any(|w| w == &h.worker_id) {
            return Err(Status::resource_exhausted(
                "worker limit or duplicate identity",
            ));
        }
        b.next += 1;
        let id = b.next;
        b.workers.insert(id, h.worker_id);
        let (tx, rx) = mpsc::channel(8);
        tokio::spawn(
            Session {
                service: self.clone(),
                id,
            }
            .pump(stream, tx, h.concurrency.min(4) as usize),
        );
        Ok(Response::new(ReceiverStream::new(rx)))
    }
}

pub fn run() -> Result<()> {
    let addr: SocketAddr = env::var("SPACE_SAFETY_GRPC_BIND")
        .unwrap_or_else(|_| "127.0.0.1:50052".into())
        .parse()?;
    let mut server = Server::builder();
    if env::var("SPACE_SAFETY_GRPC_INSECURE").as_deref() == Ok("1") {
        if !addr.ip().is_loopback() || env::var("NODE_ENV").as_deref() == Ok("production") {
            return Err("plaintext requires non-production loopback".into());
        }
    } else {
        let pem = |key: &str| -> Result<Vec<u8>> {
            Ok(std::fs::read(env::var(format!(
                "SPACE_SAFETY_GRPC_{key}"
            ))?)?)
        };
        server = server.tls_config(
            ServerTlsConfig::new()
                .identity(Identity::from_pem(pem("CERT")?, pem("KEY")?))
                .client_ca_root(Certificate::from_pem(pem("CA")?)),
        )?;
    }
    let svc = Service(Arc::new(Mutex::new(Batch::load()?)));
    let router = server
        .add_service(CoordinatorServer::new(svc.clone()))
        .add_service(WorkerControlServer::new(svc.clone()));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let waiting = async {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let b = svc.0.lock().unwrap();
                if b.queue.finished() && b.workers.is_empty() {
                    break;
                }
            }
        };
        tokio::select! {
            r = router.serve_with_shutdown(addr, waiting) => r?,
            _ = tokio::time::sleep(Duration::from_secs(180)) => return Err("batch deadline exceeded".into()),
            _ = tokio::signal::ctrl_c() => return Err("interrupted".into()),
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    })?;
    let result = svc.0.lock().unwrap().report()?;
    println!("{result}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    #[test]
    fn crossing_report_and_invalid_results() {
        for case in 0..4 {
            let j = super::super::tests::crossing();
            let mut tracks = vec![
                Track {
                    norad: 1,
                    stub: j.primary.unwrap(),
                },
                Track {
                    norad: 2,
                    stub: j.secondary.unwrap(),
                },
            ];
            if case == 1 {
                tracks[1].stub.hard_body_radius_km = 0.;
            }
            let mut b = Batch::new(tracks, 1234);
            b.workers.insert(1, "one".into());
            let (l, job) = b.dispatch(1).unwrap();
            assert!(b.report().is_err());
            let mut r =
                super::super::job::execute(job, &AtomicBool::new(false), Duration::from_secs(1));
            let mut wrong = r.clone();
            wrong.job_id.clear();
            b.accept(l, wrong);
            assert_eq!(b.queue.in_flight(Some(1)), 1);
            if case == 2 {
                r.approaches[0].rtn_r = f64::NAN;
            }
            if case == 3 {
                r.approaches[0].probability_of_collision = Some(2.);
            }
            b.accept(l, r.clone());
            b.accept(l, r);
            if case >= 2 {
                assert!(b.report().is_err());
                continue;
            }
            let report = b.report().unwrap();
            assert_eq!(report["completed_by"]["one"], 1);
            assert_eq!(report["events"], 1);
            let event = &report["pairs"][0]["events"][0];
            assert_eq!(event["tca_epoch_ms"], 30000);
            assert_eq!(event["distance_m"], 0.);
            assert_eq!(event["relative_speed_km_s"], 10.);
            if case == 1 {
                assert!(event["pc"].is_null());
            } else {
                assert!((event["pc"].as_f64().unwrap() - (1. - (-0.001f64).exp())).abs() < 1e-8);
            }
        }
    }
}
