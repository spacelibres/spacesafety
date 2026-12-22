//! Direct HTTPS endpoint. Only the verified TLS peer can supply an identity.
mod catalogue;
mod conjunctions;
mod directory;
mod export;
mod kvn;
mod lists;
pub(crate) mod models;
mod paging;
mod routes;
mod screening;
mod tle;
pub(crate) mod web;
mod worker_batch;
use crate::{Result, store};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response,
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    convert::Infallible,
    env,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, sync::Semaphore, time::timeout};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        RootCertStore, ServerConfig,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
        server::WebPkiClientVerifier,
    },
};

const MAX_BODY: usize = 34 * 1024 * 1024;
fn thresholds() -> spacesafety::risk::Thresholds {
    use spacesafety::risk::Thresholds;
    let raw = env::var("SPACE_SAFETY_RISK_THRESHOLDS").unwrap_or_default();
    let mut values = raw
        .split(',')
        .map(|s| s.trim().parse::<f64>().ok().filter(|v| v.is_finite()));
    let defaults = Thresholds::default();
    Thresholds::new(
        values.next().flatten().unwrap_or(defaults.high()),
        values.next().flatten().unwrap_or(defaults.medium()),
    )
    .unwrap_or_default()
}
type WireReply = Response<http_body_util::combinators::UnsyncBoxBody<Bytes, std::io::Error>>;
fn buffered(reply: Reply) -> WireReply {
    reply.map(|body| body.map_err(|never| match never {}).boxed_unsync())
}
type Reply = Response<Full<Bytes>>;
type Api<T> = std::result::Result<T, Failure>;
#[derive(Debug)]
struct Failure(u16, &'static str, String, Value);
impl Failure {
    fn bad(msg: &str) -> Self {
        Self(400, "bad_request", msg.into(), json!({}))
    }
    fn forbidden(msg: &str) -> Self {
        Self(403, "forbidden", msg.into(), json!({}))
    }
    fn missing(msg: String) -> Self {
        Self(404, "not_found", msg, json!({}))
    }
    fn internal() -> Self {
        Self(
            500,
            "internal_error",
            "internal server error".into(),
            json!({}),
        )
    }
    fn large(n: Option<u64>) -> Self {
        Self(
            413,
            "payload_too_large",
            "request body is too large".into(),
            json!({"max_bytes":MAX_BODY,"received_bytes":n}),
        )
    }
    fn response(self, id: &str) -> Reply {
        let mut r = json_reply(
            self.0,
            json!({"correlation_id":id,"error_type":self.1,"error":self.2,"metadata":self.3}),
        );
        if let Some(n) = self.3["retry_after_seconds"].as_u64() {
            r.headers_mut().insert("retry-after", n.into());
        }
        r
    }
}
impl From<rusqlite::Error> for Failure {
    fn from(_: rusqlite::Error) -> Self {
        Self::internal()
    }
}
fn json_reply(status: u16, v: Value) -> Reply {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(v.to_string())))
        .unwrap()
}

struct Limits {
    capacity: f64,
    entries: HashMap<String, (Instant, f64)>,
    sweep: Instant,
}
impl Limits {
    fn charge(&mut self, id: &str, method: &Method, now: Instant) -> Api<()> {
        if now.duration_since(self.sweep) >= Duration::from_secs(60) {
            self.entries
                .retain(|_, (at, _)| now.duration_since(*at) < Duration::from_secs(60));
            self.sweep = now;
        }
        let cost = if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
            1.
        } else {
            10.
        };
        let (at, available) = self
            .entries
            .entry(id.to_owned())
            .or_insert((now, self.capacity));
        *available = (*available + now.duration_since(*at).as_secs_f64() * self.capacity / 60.)
            .min(self.capacity);
        *at = now;
        if *available < cost {
            let retry = ((cost - *available) * 60. / self.capacity).ceil().max(1.) as u64;
            return Err(Failure(
                503,
                "rate_limited",
                "rate limit exceeded".into(),
                json!({"retry_after_seconds":retry}),
            ));
        }
        *available -= cost;
        Ok(())
    }
}
struct State {
    admin_fingerprint: Option<String>,
    pages: paging::Tokens,
    write: bool,
    limits: Mutex<Limits>,
    slots: Arc<Semaphore>,
}
fn principal(db: &Connection, fp: &str) -> Api<String> {
    let mut q = db.prepare(
        "SELECT c.operator_id,c.revoked_at IS NOT NULL,o.id FROM credentials c
        LEFT JOIN operators o ON o.id=c.operator_id WHERE c.fingerprint=?1 LIMIT 2",
    )?;
    let mut rows = q.query([fp])?;
    let row = rows
        .next()?
        .ok_or_else(|| Failure::forbidden("RBAC: access denied"))?;
    if row.get::<_, bool>(1)? {
        return Err(Failure::forbidden("client certificate has been revoked"));
    }
    let id = row
        .get::<_, Option<String>>(2)?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Failure::forbidden("certificate is not associated with an operator"))?;
    if rows.next()?.is_some() {
        return Err(Failure::forbidden("ambiguous credential"));
    }
    Ok(id)
}
fn database(write: bool) -> Api<Connection> {
    store::connect(if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    })
    .map_err(|_| Failure::internal())
}
fn touch(db: &Connection, fp: &str) {
    let _=db.execute("UPDATE credentials SET last_seen_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE fingerprint=?1 AND revoked_at IS NULL",[fp]);
}
enum Action {
    Reply(Reply),
    Write(String, directory::Mutation, bool),
}
impl State {
    fn authorize(&self, fp: &str, method: Method, uri: hyper::Uri, cookies: &str) -> Api<Action> {
        let mut db = database(self.write)?;
        let streams = self.write
            && matches!(method, Method::GET | Method::HEAD)
            && (lists::is_stream(uri.path()) || conjunctions::is_stream(uri.path()));
        let tx = if streams {
            db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?
        } else {
            db.transaction()?
        };
        let operator = principal(&tx, fp)?;
        self.limits
            .lock()
            .map_err(|_| Failure::internal())?
            .charge(&operator, &method, Instant::now())?;
        if matches!(method, Method::GET | Method::HEAD) && uri.path() == "/api/v1/tle" {
            let query = tle::Lookup::parse(&tx, &uri)?;
            tx.commit()?;
            drop(db);
            let reply = query.run()?;
            // A remote lookup may outlive the caller's credential.
            let db = database(self.write)?;
            if principal(&db, fp)? != operator {
                return Err(Failure::forbidden("operator changed"));
            }
            if self.write {
                touch(&db, fp);
            }
            return Ok(Action::Reply(reply));
        }
        let action = match method {
            Method::GET | Method::HEAD if !uri.path().starts_with("/api/") => {
                Action::Reply(web::operator(
                    &tx,
                    &operator,
                    &uri,
                    cookies,
                    self.admin_fingerprint.as_deref() == Some(fp),
                )?)
            }
            Method::GET | Method::HEAD => {
                Action::Reply(routes::get(&tx, &operator, &uri, &self.pages)?)
            }
            Method::POST | Method::PATCH | Method::PUT if self.write => {
                let admin = self.admin_fingerprint.as_deref() == Some(fp);
                let op = directory::Mutation::parse(method, uri.path())?;
                op.authorize(&tx, &operator, admin)?;
                Action::Write(operator, op, admin)
            }
            _ => {
                return Err(Failure(
                    405,
                    "method_not_allowed",
                    "method not allowed".into(),
                    json!({}),
                ));
            }
        };
        tx.commit()?;
        if self.write {
            touch(&db, fp);
        }
        Ok(action)
    }
    async fn dispatch(self: Arc<Self>, req: Request<Incoming>, peer: Option<String>) -> Api<Reply> {
        // Public table downloads never pass through operator handlers.
        if req.uri().path() == "/api/export" && matches!(*req.method(), Method::GET | Method::HEAD)
        {
            self.limits
                .lock()
                .map_err(|_| Failure::internal())?
                .charge("public:export", req.method(), Instant::now())?;
            let uri = req.into_parts().0.uri;
            return tokio::task::spawn_blocking(move || export::download(&uri))
                .await
                .map_err(|_| Failure::internal())?;
        }
        let fp = peer
            .ok_or_else(|| Failure(401, "unauthorized", "RBAC: access denied".into(), json!({})))?;
        let (parts, body) = req.into_parts();
        if parts.uri.path() == worker_batch::PATH && parts.method == Method::POST {
            worker_batch::authorize(&fp, &parts.headers)?;
            self.limits
                .lock()
                .map_err(|_| Failure::internal())?
                .charge(&format!("worker:{fp}"), &parts.method, Instant::now())?;
            let bytes = read_body(&parts.headers, body, 16384).await?;
            return tokio::task::spawn_blocking(move || worker_batch::read(bytes))
                .await
                .map_err(|_| Failure::internal())?;
        }
        let auth = fp.clone();
        let cookie = parts.headers.get("cookie").cloned();
        let action = tokio::task::spawn_blocking(move || {
            self.authorize(
                &auth,
                parts.method,
                parts.uri,
                cookie
                    .as_ref()
                    .and_then(|h| h.to_str().ok())
                    .unwrap_or_default(),
            )
        })
        .await
        .map_err(|_| Failure::internal())??;
        let (owner, op, admin) = match action {
            Action::Reply(r) => return Ok(r),
            Action::Write(o, op, admin) => (o, op, admin),
        };
        let limit = if matches!(op, directory::Mutation::Choice) {
            4096
        } else {
            MAX_BODY
        };
        let bytes = read_body(&parts.headers, body, limit).await?;
        tokio::task::spawn_blocking(move || routes::write(&fp, &owner, bytes, op, admin))
            .await
            .map_err(|_| Failure::internal())?
    }
    async fn route(
        self: Arc<Self>,
        req: Request<Incoming>,
        peer: Option<String>,
    ) -> Api<WireReply> {
        if matches!(*req.method(), Method::GET | Method::HEAD)
            && let Some(path) = models::relative(req.uri().path())
        {
            self.limits
                .lock()
                .map_err(|_| Failure::internal())?
                .charge("public:models", req.method(), Instant::now())?;
            let path = path.to_owned();
            let uri = req.into_parts().0.uri;
            return tokio::task::spawn_blocking(move || models::get(&path, &uri))
                .await
                .map_err(|_| Failure::internal())?;
        }
        self.dispatch(req, peer).await.map(buffered)
    }
    async fn handle(
        self: Arc<Self>,
        req: Request<Incoming>,
        peer: Option<String>,
    ) -> std::result::Result<WireReply, Infallible> {
        let mut raw = [0u8; 16];
        if getrandom::fill(&mut raw).is_err() {
            return Ok(buffered(json_reply(
                500,
                json!({"error_type":"internal_error","error":"random source unavailable","metadata":{},"correlation_id":""}),
            )));
        }
        raw[6] = (raw[6] & 15) | 64;
        raw[8] = (raw[8] & 63) | 128;
        let hex = format!("{:032x}", u128::from_be_bytes(raw));
        let id = format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        );
        let mut response = match self.slots.clone().try_acquire_owned() {
            Ok(_permit) => self.route(req, peer).await,
            Err(_) => Err(Failure(
                503,
                "rate_limited",
                "server busy".into(),
                json!({"retry_after_seconds":1}),
            )),
        }
        .unwrap_or_else(|e| buffered(e.response(&id)));
        response
            .headers_mut()
            .insert("x-correlation-id", id.parse().unwrap());
        response
            .headers_mut()
            .entry("cache-control")
            .or_insert("no-store".parse().unwrap());
        Ok(response)
    }
}

fn tls() -> Result<TlsAcceptor> {
    let file = |name: &str| env::var(format!("SPACE_SAFETY_HTTP_{name}"));
    let mut roots = RootCertStore::empty();
    for cert in CertificateDer::pem_file_iter(file("CA")?)? {
        roots.add(cert?)?;
    }
    #[expect(
        deprecated,
        reason = "Match the existing tonic ring provider while keeping the local preview independent of AWS-LC"
    )]
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .allow_unauthenticated()
        .build()?;
    let certs = CertificateDer::pem_file_iter(file("CERT")?)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_file(file("KEY")?)?;
    let cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_client_cert_verifier(verifier)
        .with_single_cert(certs, key)?;
    Ok(TlsAcceptor::from(Arc::new(cfg)))
}
pub(crate) fn serve(write: bool) -> Result<()> {
    let addr: SocketAddr = env::var("SPACE_SAFETY_HTTP_BIND")
        .unwrap_or_else(|_| "127.0.0.1:3443".into())
        .parse()?;
    if !addr.ip().is_loopback() {
        return Err("API preview requires loopback".into());
    }
    let acceptor = tls()?;
    let db = store::connect(if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    })?;
    db.prepare("SELECT fingerprint,operator_id,revoked_at FROM credentials LIMIT 0")?;
    drop(db);
    let capacity = env::var("SPACE_SAFETY_RATE_LIMIT_PER_MINUTE")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite() && *n > 0.)
        .unwrap_or(600.);
    let state = Arc::new(State {
        admin_fingerprint: directory::admin_fingerprint(write)?,
        pages: paging::Tokens::new(write)?,
        write,
        limits: Mutex::new(Limits {
            capacity,
            entries: HashMap::new(),
            sweep: Instant::now(),
        }),
        slots: Arc::new(Semaphore::new(2)),
    });
    let connections = Arc::new(Semaphore::new(8));
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?.block_on(async{
        let listener=TcpListener::bind(addr).await?;
        eprintln!("SpaceSafety HTTPS listening on {}",listener.local_addr()?);
        loop{
            let (stream,_)=tokio::select!{r=listener.accept()=>r?,_=tokio::signal::ctrl_c()=>return Ok(())};
            let Ok(permit)=connections.clone().try_acquire_owned() else{continue};
            let state=state.clone();
            let acceptor=acceptor.clone();
            tokio::spawn(async move{
                let _permit=permit;
                let Ok(Ok(stream))=timeout(Duration::from_secs(8),acceptor.accept(stream)).await else{return};
                let peer=stream.get_ref().1.peer_certificates().and_then(|c|c.first()).map(|leaf|format!("{:x}",Sha256::digest(leaf.as_ref())));
                let svc=service_fn(move|req|state.clone().handle(req,peer.clone()));
                let mut builder=http1::Builder::new();
                builder.timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(10)).max_buf_size(32768);
                let _=timeout(Duration::from_secs(90),builder.serve_connection(TokioIo::new(stream),svc)).await;
            });
        }
    })
}

async fn read_body(headers: &hyper::HeaderMap, body: Incoming, limit: usize) -> Api<Bytes> {
    let large = |len| {
        Failure(
            413,
            "payload_too_large",
            "request body is too large".into(),
            json!({"max_bytes":limit,"received_bytes":len}),
        )
    };
    let len = headers
        .get("content-length")
        .and_then(|h| h.to_str().ok()?.parse::<u64>().ok());
    if len.is_some_and(|n| n > limit as u64) {
        return Err(large(len));
    }
    let bytes = Limited::new(body, limit)
        .collect()
        .await
        .map_err(|e| {
            if e.is::<http_body_util::LengthLimitError>() {
                large(len)
            } else {
                Failure::bad("invalid request body")
            }
        })?
        .to_bytes();

    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_budgets_and_refill() {
        let start = Instant::now();
        let mut limits = Limits {
            capacity: 10.,
            entries: HashMap::new(),
            sweep: start,
        };
        limits.charge("x", &Method::POST, start).unwrap();
        let rejected = limits.charge("x", &Method::GET, start).unwrap_err();
        assert_eq!(rejected.0, 503);
        assert_eq!(rejected.3["retry_after_seconds"], 6);
        limits.charge("y", &Method::POST, start).unwrap();
        limits
            .charge("x", &Method::GET, start + Duration::from_secs(6))
            .unwrap();
        limits
            .charge("z", &Method::GET, start + Duration::from_secs(66))
            .unwrap();
        assert_eq!(limits.entries.len(), 1);
    }
}
