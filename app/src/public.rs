//! Public feeds share the previous site's refresh claims, including failed attempts.
pub(crate) mod book_archive;
pub(crate) mod reference;
pub(crate) mod supplement;
use crate::{
    Result, catalogue, observations, sync,
    transport::{Client, Response, Validators},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Radio,
    Solar,
    Satcat,
    Gp,
    Supplement(supplement::Feed),
    Debris(crate::debris::Group),
    BookCat,
    BookOmm,
    BookKvn,
    BookXml,
    BookExtra(crate::schedule::download::Extra),
    Manifest,
    Socrates,
}
pub(crate) const SOCRATES_SECONDS: u64 = 900;
impl Source {
    fn client(self) -> Client {
        use std::time::Duration;
        match self {
            Self::Socrates => Client::bounded(
                Duration::from_secs(SOCRATES_SECONDS),
                Some(Duration::from_secs(90)),
            ),
            s if s.observation() => Client::with_timeout(Duration::from_secs(20)),
            _ => Client::with_timeout(Duration::from_secs(360)),
        }
    }
    pub(crate) const ALL: [Self; 6] = [
        Self::Radio,
        Self::Solar,
        Self::Satcat,
        Self::Gp,
        Self::Manifest,
        Self::Socrates,
    ];
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Radio => "radio",
            Self::Solar => "solar",
            Self::Satcat => "satcat",
            Self::Gp => "gp",
            Self::Supplement(f) => f.key,
            Self::Debris(g) => g.key(),
            Self::BookCat => "spacebook-satcat",
            Self::BookOmm => "spacebook-omm",
            Self::BookKvn => "spacebook-omm-kvn",
            Self::BookXml => "spacebook-omm-xml",
            Self::BookExtra(f) => f.id(),
            Self::Manifest => "manifest",
            Self::Socrates => "socrates",
        }
    }
    pub fn url(self) -> &'static str {
        match self {
            Self::Radio => "https://network.satnogs.org/api/observations/?status=good",
            Self::Solar => "https://services.swpc.noaa.gov/json/goes/primary/xrays-1-day.json",
            Self::Satcat => "https://celestrak.org/pub/satcat.csv",
            Self::Gp => "https://celestrak.org/NORAD/elements/gp.php?GROUP=active&FORMAT=csv",
            Self::Supplement(f) => f.url,
            Self::Debris(g) => g.url(),
            Self::BookCat => "https://www.spacebook.com/api/entity/satcat",
            Self::BookOmm => "https://www.spacebook.com/api/entity/omm/json",
            Self::BookKvn => "https://www.spacebook.com/api/entity/omm/kvn",
            Self::BookXml => "https://www.spacebook.com/api/entity/omm/xml",
            Self::BookExtra(f) => f.url(),
            Self::Manifest => "https://api.starlink.com/public-files/ephemerides/MANIFEST.txt",
            Self::Socrates => "https://celestrak.org/SOCRATES/sort-minRange.csv",
        }
    }
    pub(crate) fn minutes(self) -> i64 {
        match self {
            Self::Radio | Self::Solar => 5,
            Self::Satcat | Self::BookCat | Self::BookXml => 1440,
            Self::BookOmm => 240,
            Self::Supplement(_) => 360,
            Self::BookExtra(f) => f.minutes(),
            Self::Gp | Self::Manifest | Self::Debris(_) | Self::BookKvn => 120,
            Self::Socrates => 480,
        }
    }
    fn limit(self) -> u64 {
        (match self {
            Self::Satcat => 24,
            Self::BookCat => 32,
            Self::BookOmm | Self::BookKvn => 48,
            Self::BookXml => 96,
            Self::BookExtra(f) => f.limit_mib(),
            Self::Socrates => 64,
            Self::Gp | Self::Supplement(_) => 12,
            _ => 4,
        }) * 1024
            * 1024
    }
    pub(crate) fn observation(self) -> bool {
        matches!(self, Self::Radio | Self::Solar)
    }
    fn encoding_only(self) -> bool {
        matches!(self, Self::BookKvn | Self::BookXml | Self::BookExtra(_))
    }
    fn format(self) -> &'static str {
        if self.observation() || matches!(self, Self::BookCat | Self::BookOmm) {
            "json"
        } else if let Self::BookExtra(f) = self {
            f.format()
        } else if self == Self::BookKvn {
            "kvn"
        } else if self == Self::BookXml {
            "xml"
        } else if self == Self::Manifest {
            "txt"
        } else {
            "csv"
        }
    }
    pub(crate) fn id(self) -> String {
        if self.encoding_only() {
            return self.key().into();
        }
        format!("public-{}", self.key())
    }
}

struct Lease {
    fetch: String,
    checked: i64,
    digest: Option<String>,
    validators: Validators,
    modified: Option<String>,
}
fn now() -> Result<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

fn claim(db: &mut Connection, source: Source, at: i64) -> Result<Option<Lease>> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let key = source.key();
    let id = source.id();
    let iso: String = tx.query_row(
        "SELECT strftime('%Y-%m-%dT%H:%M:%fZ',?1/1000.0,'unixepoch')",
        [at],
        |r| r.get(0),
    )?;
    tx.execute(
        "INSERT INTO data_sources(id,label,kind,format,refresh_minutes,notes,created_at,updated_at)
       VALUES(?1,?2,'public',?3,?4,?5,?6,?6) ON CONFLICT(id) DO NOTHING",
        params![
            id,
            key,
            source.format(),
            source.minutes(),
            source.url(),
            iso
        ],
    )?;
    let plan = crate::schedule::Endpoint::Public(source).plan(&tx, at)?;
    if plan.status != "due" {
        tx.commit()?;
        return Ok(None);
    }
    let due = at.saturating_sub(plan.minutes.saturating_mul(60_000));
    let acquired = if source.observation() {
        tx.execute("INSERT INTO observation_feed(source,checked_at) VALUES(?1,?2) ON CONFLICT(source) DO UPDATE SET checked_at=?2 WHERE checked_at<=?3",params![key,at,due])?
    } else {
        tx.execute("INSERT INTO public_sync(feed,checked) VALUES(?1,?2) ON CONFLICT(feed) DO UPDATE SET checked=?2 WHERE checked<=?3",params![key,at,due])?
    };
    if acquired == 0 {
        tx.commit()?;
        return Ok(None);
    }
    tx.execute("UPDATE source_fetches SET status='aborted',finished_at=?2,error='expired public refresh' WHERE source_id=?1 AND status='running'",params![id,iso])?;
    let (received, modified): (Option<i64>, Option<String>) = if source.observation() {
        tx.query_row(
            "SELECT received_at,NULL FROM observation_feed WHERE source=? AND payload IS NOT NULL",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .unwrap_or_default()
    } else {
        tx.query_row(
            "SELECT received,modified FROM public_sync WHERE feed=?",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
    };
    let digest: Option<String> = tx
        .query_row(
            "SELECT sha256 FROM public_checkpoint WHERE feed=? AND received=?",
            params![key, received],
            |r| r.get(0),
        )
        .optional()?;
    // Pre-migration sl_index snapshots cannot reconstruct delivery filenames on a 304.
    let digest = if source == Source::Manifest && !tx.table_exists(Some("main"), "sl_delivery")? {
        None
    } else {
        digest
    };
    let validators=tx.query_row("SELECT etag,last_modified FROM source_fetches WHERE source_id=? AND status IN('ok','unchanged') AND sha256=? ORDER BY seq DESC LIMIT 1",params![id,digest],|r|Ok(Validators{etag:r.get(0)?,modified:r.get(1)?})).optional()?.unwrap_or_default();
    let fetch: String = tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
    tx.execute("INSERT INTO source_fetches(id,source_id,started_at,seq) SELECT ?1,?2,?3,coalesce(max(seq),0)+1 FROM source_fetches",params![fetch,id,iso])?;
    tx.execute(
        "UPDATE data_sources SET last_attempt_at=?1,updated_at=?1 WHERE id=?2",
        params![iso, id],
    )?;
    tx.commit()?;
    Ok(Some(Lease {
        fetch,
        checked: at,
        digest,
        validators,
        modified,
    }))
}

pub(crate) struct Hashed<'a> {
    pub(crate) reader: &'a mut dyn Read,
    pub(crate) hash: Sha256,
}
impl Read for Hashed<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.reader.read(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }
}
struct Batch {
    count: usize,
    digest: String,
    payload: Option<Vec<Value>>,
}
fn stage(db: &mut Connection, source: Source, reader: &mut dyn Read) -> Result<Batch> {
    let mut hashed = Hashed {
        reader,
        hash: Sha256::new(),
    };
    let (count, payload) = if source.observation() {
        let mut bytes = Vec::new();
        hashed.read_to_end(&mut bytes)?;
        let items = observations::parse(source, &bytes, now()?)?;
        (items.len(), Some(items))
    } else {
        (catalogue::stage(db, source, &mut hashed)?, None)
    };
    if count < source.min_rows() {
        return Err(format!("incomplete {} ({count} rows)", source.key()).into());
    }
    Ok(Batch {
        count,
        digest: format!("{:x}", hashed.hash.finalize()),
        payload,
    })
}

fn finish(
    db: &mut Connection,
    source: Source,
    lease: &Lease,
    response: Response<Batch>,
    capture: Option<book_archive::Capture>,
) -> Result<Value> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let key = source.key();
    let modified = response.validators.modified.as_deref();
    if let (Some(old), Some(new)) = (lease.modified.as_ref(), modified)
        && httpdate::parse_http_date(old)? > httpdate::parse_http_date(new)?
    {
        return Err("older Last-Modified".into());
    }
    let digest = response
        .body
        .as_ref()
        .map(|b| b.digest.clone())
        .or_else(|| lease.digest.clone())
        .ok_or("304 without stored snapshot")?;
    let mut count = 0;
    if let Some(batch) = response.body
        && Some(&digest) != lease.digest.as_ref()
    {
        let received = now()?;
        count = batch.count;
        let changed = if let Some(payload) = batch.payload {
            let older: Option<i64> = tx.query_row(
                "SELECT json_extract(payload,'$[0].at') FROM observation_feed WHERE source=?",
                [key],
                |r| r.get(0),
            )?;
            if payload[0]["at"].as_i64() < older {
                return Err("older observation snapshot".into());
            }
            tx.execute("UPDATE observation_feed SET payload=?,received_at=? WHERE source=? AND checked_at=?",params![serde_json::to_string(&payload)?,received,key,lease.checked])?
        } else {
            if source.encoding_only() {
                if capture.is_none() {
                    return Err("missing public archive".into());
                }
            } else {
                catalogue::publish(&tx, source, count, modified)?;
            }
            tx.execute("UPDATE public_sync SET rows=?,received=?,modified=?,error=NULL WHERE feed=? AND checked=?",params![i64::try_from(count)?,received,modified,key,lease.checked])?
        };
        if changed != 1 {
            return Err("superseded public refresh".into());
        }
        tx.execute("INSERT INTO public_checkpoint(feed,received,sha256) VALUES (?,?,?) ON CONFLICT(feed) DO UPDATE SET received=excluded.received,sha256=excluded.sha256",params![key,received,digest])?;
    } else if source.observation() {
        // The legacy site compares received_at to checked_at to indicate a failed poll.
        // Sample timestamps remain in the payload.
        let received = now()?;
        if tx.execute(
            "UPDATE observation_feed SET received_at=? WHERE source=? AND checked_at=?",
            params![received, key, lease.checked],
        )? != 1
        {
            return Err("superseded observation refresh".into());
        }
        tx.execute(
            "UPDATE public_checkpoint SET received=? WHERE feed=?",
            params![received, key],
        )?;
    } else {
        if tx.execute(
            "UPDATE public_sync SET error=NULL WHERE feed=? AND checked=?",
            params![key, lease.checked],
        )? != 1
        {
            return Err("superseded public refresh".into());
        }
    }
    let published = capture
        .map(|c| c.publish(&tx, &source.id(), &lease.fetch, &digest))
        .transpose()?;
    let mut report = sync::complete(
        tx,
        &source.id(),
        &lease.fetch,
        count,
        &digest,
        response.bytes,
        &response.validators,
    )?;
    if let Some(capture) = published {
        capture.commit(&mut report)
    }
    Ok(report)
}
pub(crate) fn poll(db: &mut Connection, source: Source) -> Result<Value> {
    poll_inner(db, source, &[])
}
pub(crate) fn poll_manifest(db: &mut Connection, nodes: &[ureq::Proxy]) -> Result<Value> {
    poll_inner(db, Source::Manifest, nodes)
}
fn poll_inner(db: &mut Connection, source: Source, nodes: &[ureq::Proxy]) -> Result<Value> {
    let Some(lease) = claim(db, source, now()?)? else {
        let (enabled, error): (bool, Option<String>) = db.query_row(
            "SELECT enabled,last_error FROM data_sources WHERE id=?",
            [source.id()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let status = if !enabled {
            "disabled"
        } else if error.is_some() {
            "retry_later"
        } else {
            "not_due"
        };
        return Ok(json!({"status":status,"last_error":error,"wire_bytes":0}));
    };
    let result = if nodes.is_empty() {
        // Debris automation requires HTTP 200. Omit conditional headers so
        // an unchanged snapshot is identified by digest rather than a 304.
        let unconditional = Validators::default();
        let validators = if matches!(source, Source::Debris(_)) {
            &unconditional
        } else {
            &lease.validators
        };
        source
            .client()
            .stream(source.url(), validators, source.limit(), |r| {
                stage(db, source, r)
            })
    } else {
        through_nodes(nodes, |client, started| {
            client.stream(source.url(), &lease.validators, source.limit(), |r| {
                *started = true;
                stage(db, source, r)
            })
        })
    }
    .and_then(|response| finish(db, source, &lease, response, None));
    complete(db, source, lease, result)
}
fn through_nodes<T>(
    nodes: &[ureq::Proxy],
    mut send: impl FnMut(Client, &mut bool) -> Result<T>,
) -> Result<T> {
    for node in nodes.iter().take(4) {
        let mut started = false;
        match send(Client::manifest_node(node.clone()), &mut started) {
            Ok(value) => return Ok(value),
            Err(e) => {
                let label = crate::transport::failure(e.as_ref());
                if started || !matches!(label, "transport_failed" | "timeout") {
                    return Err(label.into());
                }
            }
        }
    }
    Err("manifest_proxy_failed".into())
}
fn complete(
    db: &mut Connection,
    source: Source,
    lease: Lease,
    result: Result<Value>,
) -> Result<Value> {
    db.execute_batch(
        "DROP TABLE IF EXISTS temp.ss_incoming; DROP TABLE IF EXISTS temp.sl_incoming",
    )?;
    match result {
        Ok(report) => Ok(report),
        Err(err) => {
            let message: String =
                if source.encoding_only() || matches!(source, Source::BookCat | Source::BookOmm) {
                    crate::transport::failure(err.as_ref()).into()
                } else {
                    err.to_string().chars().take(200).collect()
                };
            let tx = db.transaction()?;
            if tx.execute("UPDATE source_fetches SET status='failed',error=?,finished_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=? AND status='running'",params![message,lease.fetch])?==1{
                tx.execute("UPDATE data_sources SET last_error=?,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=?",params![message,source.id()])?;
                if !source.observation(){tx.execute("UPDATE public_sync SET error=? WHERE feed=? AND checked=?",params![message,source.key(),lease.checked])?;}
            }
            tx.commit()?;
            Ok(json!({"status":"failed","error":message}))
        }
    }
}
pub fn open() -> Result<Connection> {
    let local = match std::fs::read_to_string(".env.local") {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let setting = |key: &str| {
        std::env::var_os(key)
            .map(std::path::PathBuf::from)
            .or_else(|| {
                local
                    .lines()
                    .filter_map(|l| l.split_once('='))
                    .find(|(k, _)| k.trim() == key)
                    .map(|(_, v)| {
                        std::path::PathBuf::from(v.trim().trim_matches(['"', char::from(39)]))
                    })
            })
    };
    let path = setting("SPACE_SAFETY_BASE_DB")
        .or_else(|| setting("SPACE_SAFETY_DATA_DIR").map(|dir| dir.join("spacesafety-base.sqlite")))
        .or_else(|| setting("SPACE_SAFETY_DB"))
        .unwrap_or_else(|| "data/spacesafety.sqlite".into());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?
    }
    let db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    db.execute_batch("PRAGMA journal_mode=WAL;PRAGMA synchronous=NORMAL;")?;
    Ok(db)
}
pub fn wait_gp() -> Result<Value> {
    let db = open()?;
    db.execute_batch(include_str!("public.sql"))?;
    let last: Option<i64> = db
        .query_row("SELECT checked FROM public_sync WHERE feed='gp'", [], |r| {
            r.get(0)
        })
        .optional()?;
    drop(db);
    if let Some(last) = last {
        let delay = last.saturating_add(7200000).saturating_sub(now()?);
        if delay > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay as u64 + 1000))
        }
    }
    run(Some("gp"))
}
pub fn run(only: Option<&str>) -> Result<Value> {
    let selected: Vec<_> = Source::ALL
        .into_iter()
        .filter(|f| {
            only.is_none_or(|k| {
                f.key() == k
                    || k == "observations" && f.observation()
                    || k == "bulk" && !f.observation()
            })
        })
        .collect();
    if selected.is_empty() {
        return Err("unknown public source".into());
    }
    let mut db = open()?;
    prepare(&db)?;
    let mut report = json!({});
    for source in selected {
        report[source.key()] = poll(&mut db, source)?;
    }
    Ok(report)
}

pub(crate) fn prepare(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("public.sql"))?;
    db.execute_batch(include_str!("ledger.sql"))?;
    db.execute_batch(
        "PRAGMA temp_store=FILE;PRAGMA temp.cache_size=-2048;PRAGMA cache_size=-4096;",
    )?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manifest_proxy_policy() -> Result<()> {
        let nodes = vec![ureq::Proxy::new("socks5h://node.invalid:1234")?; 6];
        let mut attempts = 0;
        let answer = through_nodes(&nodes, |_, _| {
            attempts += 1;
            if attempts == 1 {
                return Err(std::io::Error::other("private node").into());
            }
            Ok(42)
        })?;
        assert_eq!((answer, attempts), (42, 2));
        for (started, status, expected) in [
            (true, None, 1),
            (false, None, 4),
            (false, Some(429), 1),
            (false, Some(403), 1),
            (false, Some(302), 1),
        ] {
            attempts = 0;
            let e = through_nodes::<()>(&nodes, |_, flag| {
                *flag = started;
                attempts += 1;
                if let Some(code) = status {
                    return Err(ureq::Error::StatusCode(code).into());
                }
                Err(std::io::Error::other("private node").into())
            })
            .unwrap_err();
            assert_eq!(attempts, expected);
            assert!(!e.to_string().contains("private"));
        }
        Ok(())
    }
    #[test]
    fn manifest_proxy_remote_dns() -> Result<()> {
        use std::{io::Write, net::TcpListener, thread, time::Duration};
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let proxy = ureq::Proxy::new(&format!("socks5h://{}", listener.local_addr()?))?;
        let server = thread::spawn(move || -> std::io::Result<()> {
            listener.set_nonblocking(true)?;
            let start = std::time::Instant::now();
            let mut s = loop {
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && start.elapsed() < Duration::from_secs(5) =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(e) => return Err(e),
                }
            };
            s.set_nonblocking(false)?;
            s.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut greet = [0; 2];
            s.read_exact(&mut greet)?;
            assert_eq!(greet[0], 5);
            s.read_exact(&mut vec![0; greet[1] as usize])?;
            s.write_all(&[5, 0])?;
            let mut header = [0; 5];
            s.read_exact(&mut header)?;
            assert_eq!(&header[..4], &[5, 1, 0, 3]);
            let mut name = vec![0; header[4] as usize];
            s.read_exact(&mut name)?;
            assert_eq!(name, b"manifest.invalid");
            let mut port = [0; 2];
            s.read_exact(&mut port)?;
            assert_eq!(u16::from_be_bytes(port), 80);
            s.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 80])?;
            let mut req = String::new();
            let mut reader = std::io::BufReader::new(&s);
            while !req.ends_with("\r\n\r\n") {
                if std::io::BufRead::read_line(&mut reader, &mut req)? == 0 {
                    break;
                }
            }
            assert!(req.starts_with("GET /MANIFEST.txt "));
            s.write_all(
                b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?;
            Ok(())
        });
        let result = through_nodes(&[proxy], |client, _| {
            client.fetch(
                "http://manifest.invalid/MANIFEST.txt",
                &Validators::default(),
            )
        });
        server.join().unwrap()?;
        assert_eq!(result.err().unwrap().to_string(), "rate_limited");
        Ok(())
    }
    fn db() -> Result<Connection> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("public.sql"))?;
        db.execute_batch(include_str!("ledger.sql"))?;
        Ok(db)
    }
    #[test]
    fn legacy_archive_alias_blocks_direct_claim_without_touching_checkpoint() -> Result<()> {
        let mut db = db()?;
        let at = now()?;
        let stamp = crate::store::utc(&db, at)?;
        db.execute(
            "INSERT INTO source_fetches(id,source_id,started_at,status,seq)
        VALUES('legacy','spacebook-omm-json',?,'running',1)",
            [&stamp],
        )?;
        assert!(claim(&mut db, Source::BookOmm, at)?.is_none());
        db.execute(
            "UPDATE source_fetches SET finished_at=?,status='unchanged' WHERE id='legacy'",
            [stamp],
        )?;
        let deadline = at + 240 * 60_000;
        assert!(claim(&mut db, Source::BookOmm, deadline - 1)?.is_none());
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM public_sync WHERE feed='spacebook-omm'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        assert!(claim(&mut db, Source::BookOmm, deadline)?.is_some());
        assert!(claim(&mut db, Source::BookOmm, deadline)?.is_none());
        Ok(())
    }
    #[test]
    fn spacebook_cooldown_does_not_poll_or_short_circuit_other_feeds() -> Result<()> {
        let mut db = db()?;
        let at = now()?;
        for (src, hours) in [(Source::BookCat, 24), (Source::BookOmm, 4)] {
            let lease = claim(&mut db, src, at)?.unwrap();
            let result = complete(&mut db, src, lease, Err("secret upstream text".into()))?;
            assert_eq!(result["error"], "invalid_response");
            let next = at + hours * 3600000;
            assert!(claim(&mut db, src, next - 1)?.is_none());
            assert!(claim(&mut db, src, next)?.is_some());
            assert!(!Source::ALL.contains(&src));
        }
        Ok(())
    }
    #[test]
    fn debris_cooldown_is_two_hours_per_group() -> Result<()> {
        let mut db = db()?;
        let at = now()?;
        let src = Source::Debris(crate::debris::Group::Cosmos);
        let lease = claim(&mut db, src, at)?.unwrap();
        complete(&mut db, src, lease, Err("timeout".into()))?;
        assert!(claim(&mut db, src, at + 7_199_999)?.is_none());
        assert!(claim(&mut db, src, at + 7_200_000)?.is_some());
        Ok(())
    }
    #[test]
    fn timeout_keeps_previous_events_and_cooldown() -> Result<()> {
        let mut db = db()?;
        let at = now()?;
        db.execute_batch("INSERT INTO socrates_event(norad1,norad2,name1,name2,fetched_at) VALUES(1,2,'a','b','old')")?;
        let source = Source::Socrates;
        let lease = claim(&mut db, source, at)?.unwrap();
        db.execute_batch("CREATE TEMP TABLE ss_incoming(dummy);")?;
        let result = complete(&mut db, source, lease, Err("timeout: global".into()))?;
        assert_eq!(result["status"], "failed");
        assert_eq!(
            db.query_row("SELECT fetched_at FROM socrates_event", [], |r| r
                .get::<_, String>(0))?,
            "old"
        );
        assert!(db.prepare("SELECT * FROM temp.ss_incoming").is_err());
        assert!(claim(&mut db, source, at + 28_799_999)?.is_none());
        assert!(claim(&mut db, source, at + 28_800_000)?.is_some());
        Ok(())
    }
    #[test]
    fn respect_legacy_claims_and_no_small_snapshot() -> Result<()> {
        let mut db = db()?;
        let ms = now()?;
        db.execute(
            "INSERT INTO public_sync(feed,checked) VALUES ('gp',?)",
            [ms],
        )?;
        assert!(claim(&mut db, Source::Gp, ms + 7199999)?.is_none());
        assert!(claim(&mut db, Source::Gp, ms + 7200000)?.is_some());
        assert!(
            stage(
                &mut db,
                Source::Manifest,
                &mut &b"MEME_900_STARLINK-4_12_Nominal_123_UNCLASSIFIED.txt\n"[..]
            )
            .is_err()
        );
        Ok(())
    }
    fn radio(at: i64, digest: &str) -> Response<Batch> {
        Response {
            body: Some(Batch {
                count: 1,
                digest: digest.to_string(),
                payload: Some(vec![json!({"at":at})]),
            }),
            validators: Validators {
                etag: Some("abc".into()),
                modified: None,
            },
            bytes: 80,
        }
    }
    #[test]
    fn retain_newer_observations_and_validators() -> Result<()> {
        let mut db = db()?;
        let now = now()?;
        let src = Source::Radio;
        let a = claim(&mut db, src, now)?.unwrap();
        finish(&mut db, src, &a, radio(1000, "hash"), None)?;
        assert!(claim(&mut db, src, now + 299999)?.is_none());
        let b = claim(&mut db, src, now + 300000)?.unwrap();
        assert_eq!(b.validators.etag.as_deref(), Some("abc"));
        assert!(finish(&mut db, src, &b, radio(500, "older"), None).is_err());
        let newer = claim(&mut db, src, now + 600000)?.unwrap();
        finish(&mut db, src, &newer, radio(1100, "newer"), None)?;
        assert!(finish(&mut db, src, &b, radio(1300, "raced"), None).is_err());
        assert_eq!(
            db.query_row(
                "SELECT json_extract(payload,'$[0].at') FROM observation_feed",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            1100
        );
        Ok(())
    }
}
