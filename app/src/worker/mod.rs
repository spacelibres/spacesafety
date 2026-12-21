//! Optional outbound gRPC compute node. No incoming listener and no database writes.
pub use ledger::coordinator;
mod input;
mod job;
pub mod ledger;
#[cfg(test)]
mod tests;
mod wire {
    tonic::include_proto!("spacesafety.worker.v1");
}
use crate::Result;
use std::{
    collections::HashMap,
    env,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::mpsc,
    task::JoinSet,
    time::{interval, sleep, timeout},
};
use tokio_stream::wrappers::ReceiverStream;
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity};
use wire::{
    JobStatus, ScreeningResult, WorkerHeartbeat, WorkerHello, WorkerMessage,
    server_message::Payload as In, worker_control_client::WorkerControlClient,
    worker_message::Payload as Out,
};

struct Config {
    endpoint: Endpoint,
    hello: WorkerHello,
    deadline: Duration,
}
fn endpoint(host: &str, insecure: bool, production: bool) -> Result<Endpoint> {
    if host.contains(['@', '/', '?', '#']) || host.chars().any(char::is_whitespace) {
        return Err("invalid coordinator authority".into());
    }
    let scheme = if insecure { "http" } else { "https" };
    let mut ep = Endpoint::from_shared(format!("{scheme}://{host}"))?
        .connect_timeout(Duration::from_secs(8))
        .http2_keep_alive_interval(Duration::from_secs(30))
        .keep_alive_timeout(Duration::from_secs(10))
        .keep_alive_while_idle(true);
    if insecure {
        if production || !host.parse::<SocketAddr>()?.ip().is_loopback() {
            return Err("plaintext requires non-production loopback IP".into());
        }
    } else {
        let pem = |key: &str| -> Result<Vec<u8>> {
            Ok(std::fs::read(env::var(format!(
                "SPACE_SAFETY_GRPC_{key}"
            ))?)?)
        };
        ep = ep.tls_config(
            ClientTlsConfig::new()
                .ca_certificate(Certificate::from_pem(pem("CA")?))
                .identity(Identity::from_pem(pem("CERT")?, pem("KEY")?)),
        )?;
    }
    Ok(ep)
}
impl Config {
    fn load() -> Result<Self> {
        let host = env::var("SPACE_SAFETY_GRPC_HOST").unwrap_or_else(|_| "127.0.0.1:50051".into());
        let endpoint = endpoint(
            &host,
            env::var("SPACE_SAFETY_GRPC_INSECURE").as_deref() == Ok("1"),
            env::var("NODE_ENV").as_deref() == Ok("production"),
        )?;
        let concurrency = env::var("SPACE_SAFETY_WORKER_CONCURRENCY")
            .unwrap_or_else(|_| "2".into())
            .parse::<u32>()?;
        let seconds = env::var("SPACE_SAFETY_WORKER_TIMEOUT_S")
            .unwrap_or_else(|_| "30".into())
            .parse::<u64>()?;
        if !(1..=4).contains(&concurrency) || !(1..=300).contains(&seconds) {
            return Err("expected concurrency 1-4, timeout 1-300 s".into());
        }
        let host_label = env::var("COMPUTERNAME")
            .or_else(|_| env::var("HOSTNAME"))
            .unwrap_or_else(|_| "worker".into());
        let worker_id = env::var("SPACE_SAFETY_WORKER_ID")
            .unwrap_or_else(|_| format!("{host_label}-{}", std::process::id()));
        if worker_id.is_empty() || worker_id.len() > 128 {
            return Err("invalid worker ID".into());
        }
        Ok(Self {
            endpoint,
            deadline: Duration::from_secs(seconds),
            hello: WorkerHello {
                worker_id,
                version: "1.0.0".into(),
                concurrency,
                host_label,
            },
        })
    }
}

type Sender = mpsc::Sender<WorkerMessage>;
async fn send(tx: &Sender, msg: Out) -> Result<()> {
    timeout(
        Duration::from_secs(5),
        tx.send(WorkerMessage { payload: Some(msg) }),
    )
    .await??;
    Ok(())
}

#[derive(Default)]
struct Jobs {
    flags: HashMap<String, Arc<AtomicBool>>,
    tasks: JoinSet<ScreeningResult>,
}
impl Jobs {
    fn cancel_all(&self) {
        for flag in self.flags.values() {
            flag.store(true, Ordering::Relaxed)
        }
    }
    async fn dispatch(&mut self, job: wire::ScreeningJob, cfg: &Config, tx: &Sender) -> Result<()> {
        if job.job_id.is_empty() || job.job_id.len() > 256 || self.flags.contains_key(&job.job_id) {
            return Err("invalid or duplicate job ID".into());
        }
        if self.flags.len() >= cfg.hello.concurrency as usize {
            return send(
                tx,
                Out::Result(ScreeningResult {
                    job_id: job.job_id,
                    status: JobStatus::Timeout as i32,
                    error: "worker capacity exceeded".into(),
                    ..Default::default()
                }),
            )
            .await;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.flags.insert(job.job_id.clone(), cancel.clone());
        let deadline = cfg.deadline;
        self.tasks
            .spawn_blocking(move || job::execute(job, &cancel, deadline));
        Ok(())
    }
    async fn serve(&mut self, cfg: &Config) -> Result<bool> {
        let channel = cfg.endpoint.connect().await?;
        let mut client =
            WorkerControlClient::new(channel).max_decoding_message_size(12 * 1024 * 1024);
        let (tx, rx) = mpsc::channel(8);
        send(&tx, Out::Hello(cfg.hello.clone())).await?;
        // grpc-js can delay response headers until its first dispatch.
        let mut tick = interval(Duration::from_secs(10));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let request = client.connect(ReceiverStream::new(rx));
        tokio::pin!(request);
        let mut stream = loop {
            tokio::select! {
                result=&mut request=>break result?.into_inner(),
                _=tick.tick()=>send(&tx,Out::Heartbeat(WorkerHeartbeat::default())).await?,
                _=tokio::signal::ctrl_c()=>return Ok(true),
            }
        };
        eprintln!("worker stream ready: {}", cfg.hello.worker_id);
        let (mut total, mut count) = (0u64, 0u64);
        let mut draining = false;
        loop {
            if draining && self.tasks.is_empty() {
                drop(tx);
                let _ = timeout(Duration::from_secs(2), async {
                    while let Ok(Some(_)) = stream.message().await {}
                })
                .await;
                return Ok(true);
            }
            tokio::select! {
                _ = tokio::signal::ctrl_c(), if !draining => {
                    draining = true;
                    send(&tx, Out::Draining(true)).await?;
                }
                msg = stream.message(), if !draining => {
                    let Some(msg) = msg? else {return Ok(false)};
                    match msg.payload.ok_or("empty coordinator message")? {
                        In::Shutdown(true) => {
                            draining = true;
                            // A peer can close the stream immediately after Shutdown.
                            let _ = send(&tx, Out::Draining(true)).await;
                        }
                        In::Shutdown(false) => {}
                        In::Cancel(c) => if let Some(flag) = self.flags.get(&c.job_id) {
                            flag.store(true, Ordering::Relaxed)
                        },
                        In::Dispatch(d) => self.dispatch(d.job.ok_or("missing dispatch job")?,cfg,&tx).await?,
                    }
                }
                Some(result) = self.tasks.join_next(), if !self.tasks.is_empty() => {
                    let mut result = result?;
                    if self.flags.remove(&result.job_id).is_some_and(|flag|flag.load(Ordering::Relaxed)) {
                        result.approaches.clear();
                        result.status = JobStatus::Timeout as i32;
                        result.error = "cancelled".into();
                    }
                    total += u64::from(result.compute_ms);
                    count += 1;
                    send(&tx, Out::Result(result)).await?;
                }
                _ = tick.tick(), if !draining => {
                    send(&tx, Out::Heartbeat(WorkerHeartbeat{
                        jobs_in_flight:self.flags.len() as u32,
                        avg_compute_ms:(total/count.max(1)) as u32
                    })).await?;
                }
            }
        }
    }
}

async fn monitor(cfg: Config) -> Result<()> {
    let mut delay = 1;
    loop {
        let mut jobs = Jobs::default();
        let start = std::time::Instant::now();
        let outcome = jobs.serve(&cfg).await.map_err(|e| e.to_string());
        jobs.cancel_all();
        while jobs.tasks.join_next().await.is_some() {}
        match outcome {
            Ok(true) => return Ok(()),
            Ok(false) => eprintln!("coordinator disconnected"),
            Err(e) => eprintln!("worker stream failed: {e}"),
        }
        if start.elapsed() >= Duration::from_secs(30) {
            delay = 1
        }
        tokio::select! {_=tokio::signal::ctrl_c()=>return Ok(()),_=sleep(Duration::from_secs(delay))=>{}}
        delay = (delay * 2).min(30);
    }
}

pub fn run() -> Result<()> {
    let cfg = Config::load()?;
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(6)
        .enable_all()
        .build()?
        .block_on(monitor(cfg))
}
