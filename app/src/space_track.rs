//! Single account per scheduler. The session cookie never enters the ledger.
use crate::{
    Result,
    diagnostics::{Settings, budget::Budget},
    schedule::{
        Endpoint,
        lease::{Claim, Lease},
    },
    transport::{Client, Validators},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, time::Duration};
use ureq::http::{HeaderValue, Response};
pub(crate) mod archive;
mod catalogue;
pub(crate) use catalogue::insert_satcat;
mod cdm;
pub(crate) use cdm::archive_row as archive_cdm;
pub(crate) use events::Dataset;
mod decay;
mod events;
pub(crate) mod export;
mod fault;
pub(crate) mod ingest;
mod omm;
pub(crate) use decay::safe_issues;
pub(crate) use fault::safe_location;
use std::{cell::Cell, io::Read, time::Instant};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Feed {
    Cdm,
    Gp,
    Satcat,
    Tip,
    Decay,
    Boxscore,
    LaunchSite,
}
impl Feed {
    pub const ALL: [Self; 7] = [
        Self::Cdm,
        Self::Gp,
        Self::Tip,
        Self::Satcat,
        Self::Decay,
        Self::Boxscore,
        Self::LaunchSite,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Self::Cdm => "space-track-cdm-public",
            Self::Gp => "space-track-gp",
            Self::Satcat => "space-track-satcat",
            Self::Tip => "space-track-tip",
            Self::Decay => "space-track-decay",
            Self::Boxscore => "space-track-boxscore",
            Self::LaunchSite => "space-track-launch-site",
        }
    }
    pub fn minutes(self) -> i64 {
        match self {
            Self::Cdm => 60,
            Self::Gp => 120,
            Self::Tip => 360,
            Self::Satcat | Self::Decay | Self::Boxscore | Self::LaunchSite => 1440,
        }
    }
    fn path(self) -> &'static str {
        match self {
            Self::Cdm => "cdm_public/format/json",
            Self::Gp => omm::PATH,
            Self::Satcat => "satcat/format/json",
            Self::Tip => "tip/format/json",
            Self::Decay => "decay/format/json",
            Self::Boxscore => "boxscore/format/json",
            Self::LaunchSite => "launch_site/format/json",
        }
    }
}
#[cfg(test)]
mod tests;

fn selection(args: &[String]) -> Result<(bool, Vec<Feed>)> {
    match args {
        [flag] if flag == "--status" => Ok((false, Feed::ALL.to_vec())),
        [flag] if flag == "--once" => Ok((true, Feed::ALL.to_vec())),
        [flag, ids @ ..] if flag == "--only" && !ids.is_empty() => {
            let mut selected = Vec::new();
            for id in ids {
                let feed = Feed::ALL
                    .into_iter()
                    .find(|f| f.id().strip_prefix("space-track-") == Some(id))
                    .ok_or("unknown Space-Track feed")?;
                if selected.contains(&feed) {
                    return Err("duplicate Space-Track feed".into());
                }
                selected.push(feed);
            }
            Ok((true, selected))
        }
        _ => Err("expected sync-space-track --status | --once | --only FEED ...".into()),
    }
}

fn options(args: &[String]) -> Result<(bool, Vec<Feed>, bool)> {
    let mut flags = args.to_vec();
    let vault = if let Some(pos) = flags.iter().position(|s| s == "--windows-vault") {
        flags.remove(pos);
        true
    } else {
        false
    };
    let (live, feeds) = selection(&flags)?;
    Ok((live, feeds, vault))
}
pub(crate) fn configured_settings(vault: bool) -> Result<Settings> {
    let settings = Settings::load()?;
    if !vault {
        return Ok(settings);
    }
    #[cfg(windows)]
    {
        let mut settings = settings;
        crate::schedule::catalogue::load_track(&mut settings)?;
        Ok(settings)
    }
    #[cfg(not(windows))]
    Err("--windows-vault requires Windows".into())
}
pub(crate) fn run(args: &[String]) -> Result<()> {
    let (live, feeds, vault) = options(args)?;
    let settings = configured_settings(vault)?;
    let path = settings.database();
    let (mut db, session) = if live {
        if [
            "SPACE_SAFETY_DB",
            "SPACE_SAFETY_DATA_DIR",
            "SPACE_SAFETY_BASE_DB",
        ]
        .iter()
        .all(|k| settings.get(k).is_none())
        {
            return Err("set an explicit database for Space-Track".into());
        }
        let session = Session::new(&settings).ok_or("Space-Track not configured")?;
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA cache_size=-4096; PRAGMA temp_store=FILE; PRAGMA temp.cache_size=-2048;")?;
        (db, Some(session))
    } else {
        (crate::diagnostics::open(&path)?, None)
    };
    let mut report = json!({});
    let mut failed = false;
    for feed in feeds {
        let endpoint = Endpoint::Track(feed);
        let result = match session.as_ref() {
            Some(s) => s.poll(&mut db, feed)?,
            None => Value::Null,
        };
        let mut plan = endpoint.plan(&db, crate::store::now_ms()?)?.row(&db)?;
        if vault {
            plan["credential_status"] = json!({"configured":configured(&settings),"user":settings.origin(USER),"password":settings.origin(PASS)});
        }
        failed |= matches!(result["status"].as_str(), Some("failed" | "retry_later"));
        plan["result"] = result;
        report[feed.id()] = plan;
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    if failed {
        return Err("Space-Track refresh incomplete".into());
    }
    Ok(())
}
pub(crate) const PASS: &str = "SPACE_SAFETY_SPACETRACK_PASS";
pub(crate) const USER: &str = "SPACE_SAFETY_SPACETRACK_USER";
pub(crate) struct Session {
    user: String,
    password: String,
    budget: Budget,
    client: Client,
    cookie: RefCell<Option<HeaderValue>>,
    login_failure: Cell<Option<Instant>>,
    #[cfg(test)]
    base: String,
}
pub(crate) fn configured(config: &Settings) -> bool {
    [USER, PASS].iter().all(|key| {
        config
            .get(key)
            .is_some_and(|value| !value.trim().is_empty())
    })
}
impl Session {
    pub(crate) fn new(config: &Settings) -> Option<Self> {
        let user = config.get(USER)?.trim().to_owned();
        let password = config.get(PASS)?;
        if user.is_empty() || password.trim().is_empty() {
            return None;
        }
        let timeout = config
            .get("SPACE_SAFETY_SPACETRACK_TIMEOUT_MS")
            .and_then(|x| x.parse().ok())
            .filter(|x| (1..=120000).contains(x))
            .unwrap_or(45000);
        Some(Self {
            user,
            password,
            budget: Budget::new(config),
            client: Client::with_timeout(Duration::from_millis(timeout)),
            cookie: RefCell::default(),
            login_failure: Cell::default(),
            #[cfg(test)]
            base: "https://www.space-track.org".into(),
        })
    }
    fn url(&self, path: &str) -> String {
        #[cfg(test)]
        let base = &self.base;
        #[cfg(not(test))]
        let base = "https://www.space-track.org";
        format!("{base}/{path}")
    }
    fn body(&self, response: Response<ureq::Body>, limit: u64) -> Result<(Vec<u8>, i64)> {
        if response.status().as_u16() == 429 {
            self.budget.charge(true)?;
            return Err("rate limited".into());
        }
        let data = Client::consume(response, &Validators::default(), limit, |reader| {
            let mut bytes = vec![];
            reader.read_to_end(&mut bytes)?;
            Ok(bytes)
        })?;
        let bytes = data.body.ok_or("missing response")?;
        if String::from_utf8_lossy(&bytes[..bytes.len().min(2048)])
            .to_ascii_lowercase()
            .contains("rate limit")
        {
            self.budget.charge(true)?;
            return Err("rate limited".into());
        }
        Ok((bytes, data.bytes))
    }
    fn login(&self) -> Result<HeaderValue> {
        self.budget.charge(false)?;
        let response = self
            .client
            .agent()
            .post(self.url("ajaxauth/login"))
            .config()
            .http_status_as_error(false)
            .build()
            .send_form([("identity", &self.user), ("password", &self.password)])?;
        let pairs = response
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok()?.split(';').next()?.split_once('='))
            .filter(|(k, v)| !k.is_empty() && !v.is_empty())
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        let (reply, _) = self.body(response, 65536)?;
        let msg = String::from_utf8_lossy(&reply);
        if pairs.is_empty()
            || msg.trim_start().starts_with('<')
            || msg.to_ascii_lowercase().contains("failed")
        {
            return Err("login rejected".into());
        }
        let mut cookie = HeaderValue::from_str(&pairs)?;
        cookie.set_sensitive(true);
        Ok(cookie)
    }
    fn request(&self, feed: Feed) -> Result<Response<ureq::Body>> {
        self.request_path(feed.path())
    }
    fn request_path(&self, path: &str) -> Result<Response<ureq::Body>> {
        for _ in 0..2 {
            if self.cookie.borrow().is_none() {
                if self
                    .login_failure
                    .get()
                    .is_some_and(|when| when.elapsed() < Duration::from_secs(600))
                {
                    return Err("login cooldown".into());
                }
                let cookie = self
                    .login()
                    .inspect_err(|_| self.login_failure.set(Some(Instant::now())))?;
                self.login_failure.set(None);
                self.cookie.replace(Some(cookie));
            }
            let cookie = self.cookie.borrow().clone().ok_or("missing session")?;
            self.budget.charge(false)?;
            let response = self
                .client
                .agent()
                .get(self.url(&format!("basicspacedata/query/class/{path}")))
                .config()
                .http_status_as_error(false)
                .build()
                .header("Cookie", cookie)
                .header("Accept-Encoding", "gzip, deflate")
                .call()?;
            if matches!(response.status().as_u16(), 401 | 403) {
                self.cookie.take();
                continue;
            }
            if response.status().as_u16() == 429 {
                self.budget.charge(true)?;
                return Err("rate limited".into());
            }
            return Ok(response);
        }
        self.login_failure.set(Some(Instant::now()));
        Err("unauthorized".into())
    }
    fn query(&self) -> Result<(Vec<u8>, i64)> {
        self.body(self.request(Feed::Cdm)?, Feed::Cdm.limit())
    }
    fn bulk(
        &self,
        db: &mut Connection,
        feed: Feed,
        lease: &Lease,
        export: bool,
        root: Option<&std::path::Path>,
    ) -> Result<Value> {
        let mut capture = root.map(|p| archive::prepare(db, p, feed)).transpose()?;
        let delta = if feed == Feed::Decay && root.is_none() {
            decay::incremental_path(db)?
        } else {
            None
        };
        let response = if export {
            self.request_path(export::PATH)?
        } else if let Some(path) = &delta {
            self.request_path(path)?
        } else {
            self.request(feed)?
        };
        let limit = if export {
            80 * 1024 * 1024
        } else {
            feed.limit()
        };
        let result = Client::consume(response, &Validators::default(), limit, |reader| {
            let mut prefix = vec![];
            reader.take(2048).read_to_end(&mut prefix)?;
            if String::from_utf8_lossy(&prefix)
                .to_ascii_lowercase()
                .contains("rate limit")
            {
                self.budget.charge(true)?;
                return Err("rate limited".into());
            }
            let mut input = prefix.as_slice().chain(reader);
            if let Some(out) = capture.as_mut() {
                let parse = |r: &mut dyn Read| catalogue::Snapshot::read(db, feed, r);
                if feed == Feed::Gp {
                    archive::checked(&mut input, &mut std::io::sink(), parse)
                } else {
                    archive::checked(&mut input, out, parse)
                }
            } else if export || delta.is_some() {
                catalogue::Snapshot::read_special(db, feed, &mut input, export, delta.is_some())
            } else {
                catalogue::Snapshot::read(db, feed, &mut input)
            }
        })?;
        let batch = result.body.ok_or("empty snapshot")?;
        let precision = (feed == Feed::Decay)
            .then(|| decay::Precision::staged(db))
            .transpose()?;
        let mut missing = 0i64;
        let mut report = archive::Snapshot {
            feed,
            lease,
            capture,
            bytes: result.bytes,
            digest: &batch.digest,
        }
        .publish(db, |tx, at| {
            let n = batch.publish(tx, at)?;
            if feed == Feed::Gp {
                missing = tx.query_row(
                    "SELECT count(*) FROM space_track_gp WHERE line1=''",
                    [],
                    |r| r.get(0),
                )?;
            }
            Ok(n)
        })
        .map_err(|e| {
            if e.is::<rusqlite::Error>() {
                e
            } else {
                "snapshot rejected".into()
            }
        })?;
        if feed == Feed::Gp {
            report["tle_unavailable"] = json!(missing)
        }
        if let Some(audit) = batch.audit {
            report["field_audit"] = json!(audit);
        }
        if let Some(precision) = precision {
            report["decay_precision"] = json!(precision);
        }
        Ok(report)
    }
    pub(crate) fn poll(&self, db: &mut Connection, feed: Feed) -> Result<Value> {
        self.poll_with(db, feed, false)
    }
    fn poll_with(&self, db: &mut Connection, feed: Feed, export: bool) -> Result<Value> {
        self.poll_mode(db, feed, export, None)
    }
    fn poll_mode(
        &self,
        db: &mut Connection,
        feed: Feed,
        export: bool,
        root: Option<&std::path::Path>,
    ) -> Result<Value> {
        if export && feed != Feed::Gp {
            return Err("OMM requires GP".into());
        }
        db.execute_batch(include_str!("ledger.sql"))?;
        let lease = match Lease::acquire(
            db,
            Endpoint::Track(feed),
            match feed {
                Feed::Cdm => "Public CDM",
                Feed::Gp => "Space-Track GP",
                Feed::Satcat => "Space-Track SATCAT",
                Feed::Tip => "Space-Track TIP",
                Feed::Decay => "Space-Track Decay",
                Feed::Boxscore => "Space-Track Boxscore",
                Feed::LaunchSite => "Space-Track Launch Sites",
            },
            "space-track",
            USER,
        )? {
            Claim::Skip(status) => return Ok(json!({"status":status,"wire_bytes":0})),
            Claim::Start(l) => l,
        };
        if feed != Feed::Cdm {
            let result = self.bulk(db, feed, &lease, export, root);
            db.execute_batch(
                "DROP TABLE IF EXISTS temp.st_stage; DROP TABLE IF EXISTS temp.st_omm",
            )?;
            return result.or_else(|e| {
                let mut report = lease.fail(db, crate::transport::failure(e.as_ref()))?;
                if let Some(f) = e.downcast_ref::<fault::Location>() {
                    report["location"] = json!(f);
                    if let Some(issues) = &f.decay_issues {
                        report["decay_issues"] = json!(issues);
                    }
                }
                Ok(report)
            });
        }
        let (raw, bytes) = match self.query() {
            Ok(data) => data,
            Err(e) => return lease.fail(db, crate::transport::failure(e.as_ref())),
        };
        let Ok(batch) = cdm::Batch::parse(&raw) else {
            return lease.fail(db, "invalid_cdm");
        };
        let digest = format!("{:x}", Sha256::digest(&raw));
        let capture = root
            .map(|p| -> Result<_> {
                let mut out = archive::prepare(db, p, feed)?;
                archive::checked(&mut raw.as_slice(), &mut out, |r| {
                    Ok(std::io::copy(r, &mut std::io::sink())?)
                })?;
                Ok(out)
            })
            .transpose();
        capture
            .and_then(|capture| {
                archive::Snapshot {
                    feed,
                    lease: &lease,
                    capture,
                    bytes,
                    digest: &digest,
                }
                .publish(db, |tx, _| batch.write(tx))
            })
            .or_else(|e| {
                let reason = if e.is::<rusqlite::Error>() {
                    crate::transport::failure(e.as_ref())
                } else {
                    "snapshot_rejected"
                };
                lease.fail(db, reason)
            })
    }
}
