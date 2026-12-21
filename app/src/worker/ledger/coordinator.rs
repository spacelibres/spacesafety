//! Single read-only trajectory replay batch. No production queue mutations.
use super::super::input::{self, Fingerprint};
use super::super::wire::{
    self,
    coordinator_server::{Coordinator, CoordinatorServer},
    server_message::Payload as Command,
    worker_control_server::{WorkerControl, WorkerControlServer},
    worker_message::Payload as Message,
};
mod checkpoint;
use super::{Dispatch, claim, now_ms, settle, utc};
use crate::{Result, store};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};

use std::{
    collections::{BTreeMap, HashMap},
    env,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{
    Request, Response, Status, Streaming,
    transport::{Certificate, Identity, Server, ServerTlsConfig},
};

struct Assignment {
    dispatch: Dispatch,
    expected: [u8; 32],
    started: Instant,
}

struct Batch {
    durable: bool,
    inputs: BTreeMap<String, Fingerprint>,
    scope: &'static str,
    mismatches: usize,
    db: Connection,
    epoch: i64,
    next: u64,
    workers: HashMap<u64, String>,
    // Preserve the wire-only diagnostics after the database transaction commits.
    details: HashMap<String, Vec<Value>>,
    failed: bool,
}
impl Batch {
    fn load(ids: Option<&[String]>) -> Result<Self> {
        let source = store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let tx = source.unchecked_transaction()?;
        Self::from_snapshot(&tx, ids)
    }
    fn from_snapshot(source: &Connection, ids: Option<&[String]>) -> Result<Self> {
        Self::initialize(Connection::open_in_memory()?, source, ids, false)
    }
    fn new(db: Connection, epoch: i64) -> Self {
        Self {
            db,
            epoch,
            durable: false,
            next: 0,
            scope: "distributed ITC replay",
            inputs: BTreeMap::new(),
            mismatches: 0,
            workers: HashMap::new(),
            details: HashMap::new(),
            failed: false,
        }
    }
    fn counts(&self) -> rusqlite::Result<(u32, u32)> {
        self.db.query_row(
            "SELECT count(*) FILTER(WHERE status='pending'),
            count(*) FILTER(WHERE status='dispatched') FROM screening_jobs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    }
    fn finished(&self) -> bool {
        self.failed || !matches!(self.counts(),Ok((a,b)) if a+b>0)
    }
    fn pending(&self, limit: u32) -> rusqlite::Result<Vec<wire::QueuedJob>> {
        let mut q = self.db.prepare(
            "SELECT id,trajectory_id,against_trajectory_id FROM screening_jobs
          WHERE status='pending' ORDER BY seq,id LIMIT ?1",
        )?;
        q.query_map([i64::from(limit)], |r| {
            Ok(wire::QueuedJob {
                job_id: r.get(0)?,
                object1_name: r.get(1)?,
                object2_name: r.get(2)?,
                queued_at_ms: self.epoch,
            })
        })?
        .collect()
    }
    fn dispatch(&mut self, session: u64) -> Result<Option<(Assignment, wire::ScreeningJob)>> {
        let worker = self.workers.get(&session).ok_or("unknown session")?;
        let Some(dispatch) = claim(&mut self.db, worker, now_ms()?)? else {
            return Ok(None);
        };
        let (job, _, _) = dispatch.job(&self.db)?;
        Ok(Some((
            Assignment {
                expected: self.expected(&job)?,
                dispatch,
                started: Instant::now(),
            },
            job,
        )))
    }
    fn expected(&self, job: &wire::ScreeningJob) -> Result<[u8; 32]> {
        let a = job.primary.as_ref().ok_or("missing primary")?;
        let b = job.secondary.as_ref().ok_or("missing secondary")?;
        let get = |t: &wire::TrajectorySample| {
            self.inputs
                .get(&t.trajectory_id)
                .ok_or("missing fingerprint")
        };
        Ok(input::pair(
            get(a)?,
            get(b)?,
            [a.hard_body_radius_km, b.hard_body_radius_km],
        ))
    }
    fn disconnect(&mut self, session: u64) -> Result<()> {
        // Duplicate worker names cannot register while their previous session holds this lock.
        if let Some(worker) = self.workers.remove(&session) {
            self.db.execute("UPDATE screening_jobs SET status=CASE WHEN attempts>=3 THEN 'failed' ELSE 'pending' END,
                completed_at=CASE WHEN attempts>=3 THEN ?1 ELSE NULL END,worker_id=NULL,dispatched_at=NULL,
                last_error='Worker disconnected' WHERE status='dispatched' AND worker_id=?2",
                params![utc(&self.db,now_ms()?)?,worker])?;
        }
        Ok(())
    }
    fn accept(&mut self, session: u64, l: &Assignment, r: wire::ScreeningResult) -> Result<()> {
        if self.workers.get(&session) != Some(&l.dispatch.worker)
            || l.started.elapsed() >= NETWORK_TIMEOUT
        {
            return Err("inactive worker assignment".into());
        }
        if r.input_sha256.as_slice() != l.expected {
            if self.durable {
                self.db
                    .execute("UPDATE replay_meta SET mismatches=mismatches+1", [])?;
            }
            self.mismatches += 1;
            return Err("missing or mismatched trajectory input digest".into());
        }
        let success = r.status() == wire::JobStatus::Completed && r.error.is_empty();
        if success
            && (self.details.values().map(Vec::len).sum::<usize>() + r.approaches.len() > 4096
                || r.approaches.iter().any(|e| {
                    e.probability_of_collision.is_some() != e.pc_failure_reason.is_empty()
                        || e.relative_speed_km_s > 1e6
                        || e.total_miss_distance_km > 1e6
                }))
        {
            return Err("invalid worker result".into());
        }
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        settle(&tx, &l.dispatch, &r, now_ms()?)?;
        if success {
            let events: Vec<Value> = r
                .approaches
                .into_iter()
                .map(|e| {
                    json!({
                        "tca_epoch_ms":e.tca_epoch_ms,"distance_m":e.total_miss_distance_km*1000.,
                        "relative_speed_km_s":e.relative_speed_km_s,
                        "primary_rtn_m":[e.rtn_r*1000.,e.rtn_t*1000.,e.rtn_n*1000.],
                        "pc":e.probability_of_collision,"pc_failure_reason":e.pc_failure_reason,
                        "low_relative_speed":e.low_relative_speed
                    })
                })
                .collect();
            if self.durable {
                tx.execute(
                    "INSERT INTO replay_reports(job_id,events) VALUES(?1,?2)",
                    params![l.dispatch.id, serde_json::to_string(&events)?],
                )?;
            }
            tx.commit()?;
            self.details.insert(l.dispatch.id.clone(), events);
        } else {
            tx.commit()?;
        }
        Ok(())
    }
    fn report(&self) -> Result<Value> {
        if self.failed {
            return Err("batch transaction failed".into());
        }
        let mut pairs = vec![];
        let mut completed_by = BTreeMap::<String, usize>::new();
        let mut events = 0;
        let mut q=self.db.prepare("SELECT j.id,j.status,j.attempts,j.worker_id,a.norad_id,b.norad_id,x.id,y.id
          FROM screening_jobs j LEFT JOIN trajectories x ON x.id=j.trajectory_id
          LEFT JOIN trajectories y ON y.id=j.against_trajectory_id
          LEFT JOIN objects a ON a.id=x.object_id LEFT JOIN objects b ON b.id=y.object_id ORDER BY j.seq,j.id")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            if r.get::<_, String>(1)? != "completed" {
                return Err("incomplete or failed batch".into());
            }
            let details = self
                .details
                .get(&r.get::<_, String>(0)?)
                .ok_or("missing report details")?;
            events += details.len();
            *completed_by.entry(r.get(3)?).or_default() += 1;
            pairs.push(
                json!({"primary":r.get::<_,Option<i64>>(4)?,"secondary":r.get::<_,Option<i64>>(5)?,
                "primary_trajectory_id":r.get::<_,String>(6)?,"secondary_trajectory_id":r.get::<_,String>(7)?,
                "attempts":r.get::<_,i64>(2)?,"events":details}),
            );
        }
        let (cdms, groups) = self.db.query_row(
            "SELECT (SELECT count(*) FROM cdms),(SELECT count(*) FROM events)",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )?;
        if pairs.is_empty() || events as i64 != cdms {
            return Err("inconsistent committed results".into());
        }
        Ok(
            json!({"scope":self.scope,"input_mismatches":self.mismatches,
            "inputs":self.inputs.iter().map(|(id,f)|(id,&f.summary)).collect::<BTreeMap<_,_>>(),"pairs_screened":pairs.len(),"events":events,
            "cdms":cdms,"event_groups":groups,"completed_by":completed_by,"pairs":pairs}),
        )
    }
}
const NETWORK_TIMEOUT: Duration = Duration::from_secs(60);
#[derive(Clone)]
struct Service(Arc<Mutex<Batch>>);
#[tonic::async_trait]
impl Coordinator for Service {
    async fn health(
        &self,
        _: Request<wire::HealthRequest>,
    ) -> std::result::Result<Response<wire::HealthResponse>, Status> {
        let b = self.0.lock().unwrap();
        let (jobs_queued, jobs_in_flight) = b
            .counts()
            .map_err(|_| Status::internal("queue unavailable"))?;
        Ok(Response::new(wire::HealthResponse {
            ok: !b.failed,
            version: env!("CARGO_PKG_VERSION").into(),
            connected_workers: b.workers.len() as u32,
            jobs_queued,
            jobs_in_flight,
        }))
    }
    async fn queue(
        &self,
        request: Request<wire::QueueRequest>,
    ) -> std::result::Result<Response<wire::QueueResponse>, Status> {
        let b = self.0.lock().unwrap();
        let jobs = b
            .pending(request.into_inner().limit)
            .map_err(|_| Status::internal("queue unavailable"))?;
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
        if b.disconnect(self.id).is_err() {
            b.failed = true;
        }
    }
}
impl Session {
    async fn pump(
        self,
        mut input: Streaming<wire::WorkerMessage>,
        tx: mpsc::Sender<Reply>,
        capacity: usize,
    ) {
        let mut active = HashMap::<String, Assignment>::new();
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
                            if let Some(l) = active.remove(&result.job_id)
                                && let Err(e)=self.service.0.lock().unwrap().accept(self.id, &l, result) {
                                eprintln!("Rejected assignment {}: {e}",l.dispatch.key());
                                let _=tx.try_send(Ok(wire::ServerMessage{payload:Some(Command::Shutdown(true))}));
                                break;
                            }
                        }
                        Some(Message::Draining(true)) => draining = true,
                        Some(Message::Heartbeat(_)) | Some(Message::Draining(false)) => {},
                        _ => return,
                    }
                }
            }
            let mut b = self.service.0.lock().unwrap();
            if active
                .values()
                .any(|l| l.started.elapsed() >= NETWORK_TIMEOUT)
            {
                return;
            }
            if b.finished() || draining && active.is_empty() {
                let _ = tx.try_send(Ok(wire::ServerMessage {
                    payload: Some(Command::Shutdown(true)),
                }));
                break;
            }
            while !draining && active.len() < capacity && tx.capacity() > 0 {
                let (lease, job) = match b.dispatch(self.id) {
                    Ok(Some(pair)) => pair,
                    Ok(None) => break,
                    Err(_) => {
                        b.failed = true;
                        return;
                    }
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

pub fn run(ids: Option<&[String]>) -> Result<()> {
    serve(Batch::load(ids)?)
}
pub fn create(path: &str, ids: Option<&[String]>) -> Result<()> {
    let source = store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = source.unchecked_transaction()?;
    let batch = Batch::initialize(checkpoint::open(path, true)?, &tx, ids, true)?;
    drop(tx);
    drop(source);
    serve(batch)
}
pub fn resume(path: &str) -> Result<()> {
    let batch = Batch::restore(checkpoint::open(path, false)?, || {
        store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY)
    })?;
    if batch.finished() {
        println!("{}", batch.report()?);
        return Ok(());
    }
    serve(batch)
}
fn serve(batch: Batch) -> Result<()> {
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
    let svc = Service(Arc::new(Mutex::new(batch)));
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
                if b.finished() && b.workers.is_empty() {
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
mod tests;
