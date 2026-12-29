//! Daily, independent KeepTrack snapshots. Never hold the SQLite writer during HTTP.
#[cfg(test)]
use crate::transport::Validators;
use crate::{
    Result,
    diagnostics::Settings,
    public::{self, Source},
    schedule::Endpoint,
    store,
    transport::{Client, Response},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
mod catalogue;
mod data;
mod export;
#[cfg(test)]
mod tests;

pub(crate) const KEY: &str = "SPACE_SAFETY_KEEPTRACK_KEY";
// Largest group needs five sequential requests with a two-minute timeout each.
pub(crate) const LEASE_MS: i64 = 15 * 60_000;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    Conjunctions,
    Reentries,
    Launches,
    Upcoming,
    Metrics,
    Catalogue,
}
impl Group {
    pub const FEEDS: [Self; 5] = [
        Self::Conjunctions,
        Self::Reentries,
        Self::Launches,
        Self::Upcoming,
        Self::Metrics,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Conjunctions => "conjunctions",
            Self::Reentries => "reentries",
            Self::Launches => "launches",
            Self::Upcoming => "upcoming",
            Self::Metrics => "metrics",
            Self::Catalogue => "catalogue",
        }
    }
    pub fn id(self) -> String {
        format!("keeptrack-{}", self.name())
    }
    fn file(self) -> &'static str {
        match self {
            Self::Conjunctions => "socrates",
            Self::Launches => "launch-stats",
            _ => self.name(),
        }
    }
}

use crate::schedule::lease::{Claim, Lease};
impl Lease {
    fn claim(db: &mut Connection, group: Group) -> Result<Claim> {
        Self::acquire(
            db,
            Endpoint::KeepTrack(group),
            group.name(),
            "keeptrack",
            KEY,
        )
    }
    fn finish(
        &self,
        db: &mut Connection,
        batch: &data::Batch,
        bytes: i64,
        digest: &str,
    ) -> Result<Value> {
        self.publish(db, bytes, digest, |tx, at| {
            tx.execute_batch(include_str!("keeptrack.sql"))?;
            batch.replace(tx, at)
        })
    }
}
fn refresh(
    db: &mut Connection,
    group: Group,
    archive: Option<&Path>,
    mut request: impl FnMut(&'static str) -> Result<Response<Vec<u8>>>,
) -> Result<Value> {
    db.execute_batch(include_str!("ledger.sql"))?;
    let lease = match Lease::claim(db, group)? {
        Claim::Skip(status) => return Ok(json!({"status":status,"wire_bytes":0})),
        Claim::Start(lease) => lease,
    };
    let mut bytes = 0i64;
    let mut hash = Sha256::new();
    let mut reason = "invalid_response";
    let batch = group.collect(|path| {
        let response =
            request(path).inspect_err(|e| reason = crate::transport::failure(e.as_ref()))?;
        let body = response.body.ok_or("missing body")?;
        bytes = bytes.checked_add(response.bytes).ok_or("length overflow")?;
        hash.update((body.len() as u64).to_be_bytes());
        hash.update(&body);
        Ok(body)
    });
    let Ok(batch) = batch else {
        return lease.fail(db, reason);
    };
    let digest = format!("{:x}", hash.finalize());
    let Ok(mut report) = lease.finish(db, &batch, bytes, &digest) else {
        return lease.fail(db, "snapshot_rejected");
    };
    if let data::Batch::Metrics(ref metrics) = batch {
        report["metrics"] = json!(metrics);
    }
    if let Some(dir) = archive {
        report["archive"] = json!(
            export::write(db, dir, group.file(), |writer| {
                serde_json::to_writer(writer, &batch)?;
                Ok(())
            })
            .is_ok()
        );
    }
    Ok(report)
}
pub(crate) fn poll(
    db: &mut Connection,
    group: Group,
    key: &str,
    archive: Option<&Path>,
) -> Result<Value> {
    if key.trim().is_empty() {
        return Err("missing KeepTrack credential".into());
    }
    if group == Group::Catalogue {
        return catalogue::poll(db, key, archive);
    }
    let client = Client::with_timeout(Duration::from_secs(120));
    refresh(db, group, archive, |path| client.keeptrack(path, key))
}

#[derive(Default)]
struct Options {
    vault: bool,
    watch: bool,
    db: Option<PathBuf>,
    only: Option<Group>,
    archive: Option<PathBuf>,
}
impl Options {
    fn parse(args: &[String], full: bool) -> Result<Self> {
        let mut out = Self::default();
        let mut it = args.iter();
        while let Some(flag) = it.next() {
            match flag.as_str() {
                "--windows-vault" if !full && !out.vault => {
                    out.vault = true;
                    continue;
                }
                "--watch" if !full && !out.watch => {
                    out.watch = true;
                    continue;
                }
                _ => {}
            }
            let value = it
                .next()
                .filter(|v| !v.is_empty() && !v.starts_with("--"))
                .ok_or("missing option value")?;
            match flag.as_str() {
                "--db" if out.db.is_none() => out.db = Some(value.into()),
                "--archive-dir" if out.archive.is_none() => out.archive = Some(value.into()),
                "--only" if !full && out.only.is_none() => {
                    out.only = Some(
                        Group::FEEDS
                            .into_iter()
                            .find(|g| g.name() == value)
                            .ok_or("unknown KeepTrack feed")?,
                    )
                }
                _ => return Err("invalid sync options".into()),
            }
        }
        if out.watch && out.archive.is_some() {
            return Err("watch does not archive".into());
        }
        Ok(out)
    }
}
pub(crate) fn socrates(db: &mut Connection, archive: Option<&Path>) -> Result<Value> {
    let plan = Endpoint::Public(Source::Socrates).plan(db, store::now_ms()?)?;
    let mut result = if plan.status == "due" {
        public::prepare(db)?;
        public::poll(db, Source::Socrates)?
    } else {
        json!({"status":plan.status,"wire_bytes":0})
    };
    let success = matches!(
        result["status"].as_str(),
        Some("ok" | "unchanged" | "not_due")
    );
    if !success {
        let latest = Endpoint::Public(Source::Socrates)
            .plan(db, store::now_ms()?)?
            .row(db)?;
        result["next_allowed_utc"] = latest["next_allowed_utc"].clone();
        result["last_success_utc"] = latest["last_success_utc"].clone();
        result["retained"] = json!(false);
    }
    if success || db.table_exists(None, "socrates_event")? {
        let summary=db.query_row("SELECT count(*),count(max_prob),min(min_range_km),count(CASE WHEN min_range_km<1 THEN 1 END),count(CASE WHEN julianday(tca)>julianday('now') THEN 1 END) FROM socrates_event",[],|r|Ok(json!({
            "rows":r.get::<_,i64>(0)?,"with_max_prob":r.get::<_,i64>(1)?,"closest_km":r.get::<_,Option<f64>>(2)?,"under_1km":r.get::<_,i64>(3)?,"future":r.get::<_,i64>(4)?
        })))?;
        if summary["rows"] == 0 {
            if !success {
                return Ok(result);
            }
            return Err("no SOCRATES snapshot".into());
        }
        result["snapshot"] = summary;
        if !success {
            result["retained"] = json!(true);
            return Ok(result);
        }
        if let Some(dir) = archive {
            result["archive"] = json!(export::socrates(db, dir).is_ok());
        }
    }
    Ok(result)
}
pub(crate) fn run(cmd: &str, args: &[String]) -> Result<()> {
    if cmd == "sync-keeptrack" {
        return catalogue::run(args);
    }
    let full = cmd == "sync-socrates";
    let opts = Options::parse(args, full)?;
    let mut settings = Settings::load()?;
    if opts.vault {
        crate::schedule::catalogue::load_keeptrack(&mut settings)?;
    }
    let key = settings.get(KEY).filter(|k| !k.trim().is_empty());
    if !full && key.is_none() {
        return Err("KeepTrack not configured: SPACE_SAFETY_KEEPTRACK_KEY".into());
    }
    let path = database(opts.db.clone(), &settings);
    loop {
        let result = run_round(&path, &opts, full, key.as_deref());
        if !opts.watch {
            return result;
        }
        if result.is_err() {
            eprintln!("KeepTrack snapshot check incomplete; retaining previous data");
        }
        std::thread::sleep(Duration::from_secs(900));
    }
}
fn run_round(path: &Path, opts: &Options, full: bool, key: Option<&str>) -> Result<()> {
    let mut db = Connection::open(path)?;

    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF;")?;
    let mut rows = json!({});
    if full {
        rows["socrates"] = socrates(&mut db, opts.archive.as_deref())?;
    } else if let Some(key) = key {
        for group in Group::FEEDS
            .into_iter()
            .filter(|g| opts.only.is_none_or(|chosen| chosen == *g))
        {
            rows[group.name()] = poll(&mut db, group, key, opts.archive.as_deref())
                .unwrap_or_else(|_| json!({"status":"local_error"}));
        }
    }
    println!("{}", serde_json::to_string_pretty(&rows)?);
    if rows.as_object().unwrap().values().any(|r| {
        r["archive"] == false
            || !matches!(
                r["status"].as_str(),
                Some("ok" | "unchanged" | "not_due" | "running" | "disabled")
            )
    }) {
        return Err("sync incomplete".into());
    }
    Ok(())
}
fn database(path: Option<PathBuf>, settings: &Settings) -> PathBuf {
    path.unwrap_or_else(|| {
        if [
            "SPACE_SAFETY_BASE_DB",
            "SPACE_SAFETY_DATA_DIR",
            "SPACE_SAFETY_DB",
        ]
        .iter()
        .any(|name| settings.get(name).is_some())
        {
            settings.database()
        } else {
            PathBuf::from("data/catalogue.sqlite")
        }
    })
}
