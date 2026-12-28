//! Offline replay of independent provider snapshots. No fetch, quota or scheduler changes.
use crate::{
    Result, diagnostics::Settings, feeds::upload, public::book_archive::TleSnapshot,
    schedule::download::Extra, store,
};
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use spacesafety_catalogue::{fusion, scan_snapshot};
use spacesafety_gp::{
    Elements, MeanElements, Orbit,
    chrono::{DateTime, Duration, Utc},
    tle::Record,
};
use std::{
    collections::BTreeMap,
    ops::ControlFlow,
    path::{Path, PathBuf},
};
mod publish;
#[cfg(test)]
mod tests;

#[derive(serde::Serialize)]
struct SourceReport {
    pairs: usize,
    archived_utc: DateTime<Utc>,
    sha256: String,
    stale: usize,
    future: usize,
    missing_identity: usize,
    invalid_gp: usize,
    #[serde(flatten)]
    decisions: Decisions,
}
#[derive(Default, serde::Serialize)]
struct Decisions {
    created: usize,
    updated: usize,
    unchanged: usize,
    older: usize,
    unconfirmed: usize,
    conflict: usize,
    decayed: usize,
    ambiguous: usize,
}
impl SourceReport {
    fn validate(&self) -> Result<usize> {
        let d = &self.decisions;
        let writes = d.created + d.updated;
        let skipped = self.stale
            + self.future
            + self.missing_identity
            + self.invalid_gp
            + d.unchanged
            + d.older
            + d.unconfirmed
            + d.conflict
            + d.decayed
            + d.ambiguous;
        if writes + skipped != self.pairs {
            return Err("unaccounted source records".into());
        }
        Ok(writes)
    }
}
type Reports = BTreeMap<&'static str, SourceReport>;

struct Command {
    feeds: Vec<Extra>,
    apply: bool,
    days: u32,
}
impl Command {
    fn parse(args: &[String]) -> Result<Self> {
        let mut args = args.iter();
        let (mut offline, mut apply, mut feeds, mut days) = (false, false, vec![], None);
        const USAGE: &str =
            "expected sources-refresh --no-download --only SOURCES [--max-age DAYS] [--apply]";
        while let Some(k) = args.next() {
            match k.as_str() {
                "--no-download" if !offline => offline = true,
                "--apply" if !apply => apply = true,
                "--max-age" if days.is_none() => {
                    let n = args.next().ok_or("missing max age")?.parse::<u32>()?;
                    if !(1..=365).contains(&n) {
                        return Err("expected 1..365 days".into());
                    }
                    days = Some(n);
                }
                "--only" if feeds.is_empty() => {
                    for id in args.next().ok_or("missing sources")?.split(',') {
                        let f = [Extra::Tle, Extra::Xp]
                            .into_iter()
                            .find(|f| f.id() == id.trim())
                            .ok_or("expected Spacebook entity or XP TLE")?;
                        if feeds.contains(&f) {
                            return Err("duplicate source".into());
                        }
                        feeds.push(f)
                    }
                }
                _ => return Err(USAGE.into()),
            }
        }
        if !offline || feeds.is_empty() {
            return Err("select offline archives with --no-download --only SOURCES".into());
        }
        Ok(Self {
            apply,
            feeds,
            days: days.unwrap_or(30),
        })
    }
    fn execute(&self, db: &mut Connection, root: &Path, split: bool) -> Result<Value> {
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA temp_store=FILE;PRAGMA cache_size=-4096;PRAGMA temp.cache_size=-2048;")?;
        let now =
            DateTime::<Utc>::from_timestamp_millis(store::now_ms()?).ok_or("invalid clock")?;
        let mut results = BTreeMap::new();
        {
            let tx = db.transaction()?;
            init(&tx)?;
            for &feed in &self.feeds {
                let snapshot = TleSnapshot::open(root, feed)?;
                let mut input = Input::new(&tx, feed, now, self.days, snapshot.archived)?;
                let (pairs, digest) = snapshot.visit(|a, b, r| input.add(a, b, r))?;
                results.insert(feed.id(), input.report(pairs, &digest));
            }
            tx.commit()?;
        }
        let tx = db.transaction_with_behavior(if self.apply {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        })?;
        identities(&tx)?;
        let created = publish::plan(&tx, split, &mut results)?;
        let planned = results
            .values()
            .try_fold(0usize, |sum, r| r.validate().map(|n| sum + n))?;
        let writes = publish::save(&tx, split, self.apply, now)?;
        if writes as usize != planned {
            return Err("refresh write count mismatch".into());
        }
        tx.commit()?;
        Ok(
            json!({"mode":if self.apply{"applied"}else{"preview"},"sources":results,"new_objects":created,"trajectory_writes":writes,"split":split,"as_of":now,"max_age_days":self.days}),
        )
    }
}

fn init(db: &Connection) -> Result<()> {
    db.execute_batch("DROP TABLE IF EXISTS temp.incoming;DROP TABLE IF EXISTS temp.anchors;DROP TABLE IF EXISTS temp.pending_source;
    CREATE TEMP TABLE incoming(n INTEGER,source TEXT,cospar TEXT,epoch TEXT,body TEXT,incl REAL,raan REAL,ecc REAL,arg REAL,anomaly REAL,motion REAL,bstar REAL,captured TEXT,PRIMARY KEY(n,source)) WITHOUT ROWID;
    CREATE TEMP TABLE anchors(n INTEGER PRIMARY KEY,cospar TEXT,name TEXT,radius REAL,payload INTEGER,excluded TEXT);
    CREATE TEMP TABLE pending_source(n INTEGER,source TEXT,obj TEXT,owner TEXT,tid TEXT,create_obj INTEGER,PRIMARY KEY(n,source)) WITHOUT ROWID;")?;
    Ok(())
}

struct Input<'a> {
    insert: rusqlite::Statement<'a>,
    feed: Extra,
    now: DateTime<Utc>,
    cutoff: DateTime<Utc>,
    captured: DateTime<Utc>,
    stale: usize,
    future: usize,
    missing: usize,
    invalid: usize,
}
impl<'a> Input<'a> {
    fn new(
        db: &'a Connection,
        feed: Extra,
        now: DateTime<Utc>,
        days: u32,
        captured: DateTime<Utc>,
    ) -> Result<Self> {
        Ok(Self {
            insert: db.prepare("INSERT INTO incoming VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)")?,
            feed,
            now,
            cutoff: now - Duration::days(days.into()),
            captured,
            stale: 0,
            future: 0,
            missing: 0,
            invalid: 0,
        })
    }
    fn add(&mut self, a: &str, b: &str, r: Record<'_>) -> Result<()> {
        if r.epoch > self.now {
            self.future += 1;
            return Ok(());
        }
        if r.epoch < self.cutoff {
            self.stale += 1;
            return Ok(());
        }
        let Some(cospar) = r.cospar_id.filter(|s| fusion::complete_cospar(s)) else {
            self.missing += 1;
            return Ok(());
        };
        let bstar = if self.feed == Extra::Tle {
            let Some(g) = Elements::from_tle(None, a.as_bytes(), b.as_bytes())
                .ok()
                .map(|e| MeanElements {
                    epoch: r.epoch,
                    ..MeanElements::from(&e)
                })
                .filter(|g| {
                    g.norad_id == u64::from(r.norad_id)
                        && g.ephemeris_type == 0
                        && Orbit::from_gp(g).is_ok()
                })
            else {
                self.invalid += 1;
                return Ok(());
            };
            Some(g.bstar)
        } else {
            None
        };
        self.insert.execute(params![
            r.norad_id,
            self.feed.id(),
            cospar,
            r.epoch
                .to_rfc3339_opts(spacesafety_gp::chrono::SecondsFormat::Micros, true),
            format!("{a}\n{b}"),
            r.inclination_deg,
            r.raan_deg,
            r.eccentricity,
            r.arg_perigee_deg,
            r.mean_anomaly_deg,
            r.mean_motion_rev_per_day,
            bstar,
            self.captured
                .to_rfc3339_opts(spacesafety_gp::chrono::SecondsFormat::Secs, true)
        ])?;
        Ok(())
    }
    fn report(&self, pairs: usize, digest: &str) -> SourceReport {
        SourceReport {
            pairs,
            archived_utc: self.captured,
            sha256: digest.to_owned(),
            stale: self.stale,
            future: self.future,
            missing_identity: self.missing,
            invalid_gp: self.invalid,
            decisions: Decisions::default(),
        }
    }
}

fn identities(tx: &Transaction) -> Result<()> {
    let mut insert=tx.prepare("INSERT INTO anchors SELECT ?1,?2,?3,?4,?5,?6 WHERE EXISTS(SELECT 1 FROM incoming WHERE n=?1)")?;
    scan_snapshot(tx, Default::default(), |entry| {
        let o = entry.object;
        let name = o
            .value("name")
            .filter(|s| {
                s.len() <= 200
                    && !s.chars().any(char::is_control)
                    && !s.trim().is_empty()
                    && upload::reject_ocm(s).is_ok()
            })
            .map(str::to_owned)
            .unwrap_or_else(|| format!("NORAD-{}", o.norad_id));
        let radius = match o.value("rcs_size") {
            Some("LARGE") => 5.,
            Some("SMALL") => 0.5,
            Some("VERY SMALL") => 0.2,
            _ => 1.5,
        };
        let skip = if o.quarantine.contains_key("spacebook") {
            Some("conflict")
        } else if o.value("decay_date").is_some() {
            Some("decayed")
        } else {
            None
        };
        insert.execute(params![
            o.norad_id,
            o.value("cospar_id").filter(|s| fusion::complete_cospar(s)),
            name,
            radius,
            o.value("object_type") == Some("PAYLOAD"),
            skip
        ])?;
        Ok(ControlFlow::Continue(()))
    })?;
    Ok(())
}

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let cmd = Command::parse(args)?;
    let settings = Settings::load()?;
    let base = settings.database().canonicalize()?;
    let flags = if cmd.apply {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let mut db = Connection::open_with_flags(&base, flags)?;
    let dir = settings.get("SPACE_SAFETY_DATA_DIR");
    let split = dir.is_some() || settings.get("SPACE_SAFETY_BASE_DB").is_some();
    if split {
        let path = settings
            .get("SPACE_SAFETY_ORBIT_DB")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(dir.as_deref().unwrap_or("data")).join("spacesafety-orbits.sqlite")
            })
            .canonicalize()?;
        if path == base || !path.is_file() {
            return Err("expected separate orbit file".into());
        }
        db.execute(
            "ATTACH DATABASE ? AS orbits",
            [path.to_str().ok_or("invalid orbit path")?],
        )?;
        if db.is_readonly("orbits")? == cmd.apply || db.table_exists(Some("orbits"), "objects")? {
            return Err("invalid orbit store".into());
        }
        if cmd.apply {
            for schema in ["main", "orbits"] {
                let mode: String =
                    db.query_row(&format!("PRAGMA {schema}.journal_mode"), [], |r| r.get(0))?;
                if !matches!(mode.as_str(), "delete" | "truncate" | "persist") {
                    return Err(
                        "atomic split writes require rollback journals on both files".into(),
                    );
                }
            }
        }
    }
    cmd.execute(&mut db, Path::new("data/archive"), split)
}
