//! Refresh decisions shared by the read-only planner and the transactional claims.
use crate::{
    Result,
    diagnostics::{self, Settings},
    keeptrack::{self, Group},
    public::{self, Source},
    store::{self, Feed},
    sync,
    transport::{Client, Validators},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Endpoint {
    Public(Source),
    Environment(Feed),
    KeepTrack(Group),
}

pub(crate) struct Plan {
    endpoint: Endpoint,
    pub minutes: i64,
    pub status: &'static str,
    next: Option<i64>,
    success: Option<String>,
    pub digest: Option<String>,
    pub validators: Validators,
}

struct Policy {
    enabled: bool,
    minutes: i64,
    success: Option<String>,
    attempt: Option<String>,
    failed: bool,
}
impl Policy {
    fn lookup(db: &Connection, id: &str) -> Result<Option<Self>> {
        if !db.table_exists(None, "data_sources")? {
            return Ok(None);
        }
        let sql = "SELECT enabled,refresh_minutes,last_success_at,last_attempt_at,last_error IS NOT NULL FROM data_sources WHERE id=?";
        Ok(db
            .query_row(sql, [id], |r| {
                Ok(Self {
                    enabled: r.get(0)?,
                    minutes: r.get(1)?,
                    success: r.get(2)?,
                    attempt: r.get(3)?,
                    failed: r.get(4)?,
                })
            })
            .optional()?)
    }
}
impl Endpoint {
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        Source::ALL
            .into_iter()
            .map(Self::Public)
            .chain(Feed::ALL.into_iter().map(Self::Environment))
    }
    pub(crate) fn id(self) -> String {
        match self {
            Self::Public(s) => s.id(),
            Self::Environment(f) => f.id().into(),
            Self::KeepTrack(group) => group.id(),
        }
    }
    pub(crate) fn plan(self, db: &Connection, now: i64) -> Result<Plan> {
        let id = self.id();
        let floor = match self {
            Self::Public(s) => s.minutes(),
            Self::Environment(_) | Self::KeepTrack(_) => 1440,
        };
        let mut p = Plan {
            endpoint: self,
            minutes: floor,
            status: "due",
            next: Some(now),
            success: None,
            digest: None,
            validators: Validators::default(),
        };
        let mut retry = None;
        if let Some(policy) = Policy::lookup(db, &id)? {
            p.success = policy.success;
            if !policy.enabled {
                p.next = None;
                p.status = "disabled";
                return Ok(p);
            }
            p.minutes = match self {
                Self::Public(_) | Self::KeepTrack(_) => policy.minutes.max(floor),
                Self::Environment(_) if policy.minutes > 0 => policy.minutes,
                _ => return Err("invalid refresh interval".into()),
            };
            if policy.failed {
                retry = Some(policy.attempt.ok_or("missing attempt time")?);
            }
        }
        let period = p.minutes.saturating_mul(60_000);
        match self {
            Self::Public(s) => {
                let (table, sql) = if s.observation() {
                    (
                        "observation_feed",
                        "SELECT checked_at FROM observation_feed WHERE source=?",
                    )
                } else {
                    (
                        "public_sync",
                        "SELECT checked FROM public_sync WHERE feed=?",
                    )
                };
                if db.table_exists(None, table)?
                    && let Some(at) = db
                        .query_row(sql, [s.key()], |r| r.get::<_, i64>(0))
                        .optional()?
                {
                    let running=db.table_exists(None,"source_fetches")? && db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM source_fetches WHERE source_id=? AND status='running')",
                        [&id],|r|r.get::<_,bool>(0))?;
                    p.wait(
                        at.saturating_add(period),
                        if running {
                            "running"
                        } else if retry.is_some() {
                            "retry_later"
                        } else {
                            "not_due"
                        },
                    );
                }
            }
            Self::KeepTrack(_) => {
                if let Some(at) = p.success.as_ref() {
                    p.wait(epoch(db, at)?.saturating_add(period), "not_due");
                }
                if let Some(at) = retry {
                    p.wait(epoch(db, &at)?.saturating_add(3_600_000), "retry_later");
                }
                if db.table_exists(None, "source_fetches")? {
                    let mut q=db.prepare("SELECT started_at FROM source_fetches WHERE source_id=? AND status='running'")?;
                    for row in q.query_map([&id], |r| r.get::<_, String>(0))? {
                        p.wait(
                            epoch(db, &row?)?.saturating_add(keeptrack::LEASE_MS),
                            "running",
                        );
                    }
                }
            }
            Self::Environment(f) => {
                if let Some(at) = retry {
                    p.wait(epoch(db, &at)?.saturating_add(900_000), "retry_later");
                }
                if db.table_exists(None, "environment_snapshot")? {
                    p.digest = db
                        .query_row(
                            "SELECT sha256 FROM environment_snapshot WHERE source=?",
                            [f.label()],
                            |r| r.get(0),
                        )
                        .optional()?;
                }
                if db.table_exists(None, "source_fetches")? {
                    if let Some((at,validators))=db.query_row(
                        "SELECT finished_at,etag,last_modified FROM source_fetches WHERE source_id=? AND sha256=? AND status IN ('ok','unchanged') ORDER BY julianday(finished_at) DESC,seq DESC LIMIT 1",
                        params![id,p.digest],|r|Ok((r.get::<_,String>(0)?,Validators{etag:r.get(1)?,modified:r.get(2)?}))).optional()?{
                        p.validators=validators;
                        p.wait(epoch(db,&at)?.saturating_add(period),"not_due");
                    }
                    let mut q=db.prepare("SELECT started_at FROM source_fetches WHERE source_id=? AND status='running'")?;
                    for row in q.query_map([&id], |r| r.get::<_, String>(0))? {
                        p.wait(epoch(db, &row?)?.saturating_add(300_000), "running");
                    }
                }
            }
        }
        Ok(p)
    }
    fn execute(self, db: &mut Connection, key: Option<&str>) -> Result<Value> {
        match self {
            Self::Public(s) => {
                public::prepare(db)?;
                let seconds = if s.observation() { 20 } else { 360 };
                public::poll(db, s, &Client::with_timeout(Duration::from_secs(seconds)))
            }
            Self::Environment(f) => sync::poll_one(db, f),
            Self::KeepTrack(g) => keeptrack::poll(db, g, key.ok_or("missing key")?, None),
        }
    }
}
fn epoch(db: &Connection, stamp: &str) -> Result<i64> {
    Ok(db.query_row(
        "SELECT CAST(round((julianday(?)-2440587.5)*86400000) AS INTEGER)",
        [stamp],
        |r| r.get(0),
    )?)
}
impl Plan {
    fn wait(&mut self, until: i64, reason: &'static str) {
        if self.next.is_some_and(|x| until > x) {
            self.next = Some(until);
            self.status = reason;
        }
    }
    fn row(&self, db: &Connection) -> Result<Value> {
        Ok(
            json!({"id":self.endpoint.id(),"state":self.status,"interval_minutes":self.minutes,
            "last_success_utc":self.success,"next_allowed_utc":self.next.map(|t|store::utc(db,t)).transpose()?}),
        )
    }
}

struct Cycle {
    plans: Vec<Plan>,
    rows: Vec<Value>,
    failed: bool,
    at: String,
}
impl Cycle {
    fn read(db: &mut Connection, authorized: bool) -> Result<Self> {
        let tx = db.transaction()?;
        let now = store::now_ms()?;
        let mut cycle = Self {
            plans: vec![],
            rows: vec![],
            failed: false,
            at: store::utc(&tx, now)?,
        };
        let groups = Group::FEEDS
            .into_iter()
            .chain([Group::Catalogue])
            .filter(|_| authorized)
            .map(Endpoint::KeepTrack);
        for endpoint in Endpoint::all().chain(groups) {
            match endpoint.plan(&tx, now).and_then(|p| Ok((p.row(&tx)?, p))) {
                Ok((row, plan)) => {
                    cycle.rows.push(row);
                    cycle.plans.push(plan);
                }
                Err(_) => {
                    cycle.failed = true;
                    cycle
                        .rows
                        .push(json!({"id":endpoint.id(),"state":"invalid_ledger"}));
                }
            }
        }
        tx.commit()?;
        Ok(cycle)
    }
    fn execute(&mut self, mut poll: impl FnMut(Endpoint) -> Result<Value>) {
        for p in &self.plans {
            let row = self
                .rows
                .iter_mut()
                .find(|r| r["id"] == p.endpoint.id())
                .expect("plan row");
            if p.status == "retry_later" {
                self.failed = true;
            }
            if p.status != "due" {
                continue;
            }
            let result = poll(p.endpoint).unwrap_or_else(|_| json!({"status":"local_error"}));
            let status = result["status"].as_str().unwrap_or("local_error");
            if !matches!(
                status,
                "ok" | "unchanged" | "not_due" | "disabled" | "running"
            ) {
                self.failed = true;
            }
            row["result"] = json!({"status":status,"processed":result["processed"],"wire_bytes":result["wire_bytes"]});
        }
    }
    fn delay(&self, now: i64, cap: Duration) -> Duration {
        self.plans
            .iter()
            .filter_map(|p| p.next)
            .min()
            .map(|t| Duration::from_millis(t.saturating_sub(now).max(5_000) as u64).min(cap))
            .unwrap_or(cap)
    }
    fn report(&self, live: bool) -> Value {
        json!({"scope":if self.rows.len()>8{"public_environment_keeptrack"}else{"public_environment"},"mode":if live{"once"}else{"preview"},"planned_at_utc":self.at,
            "failed":self.failed,"sources":self.rows})
    }
}

enum Mode {
    Preview,
    Once,
    Loop(Duration),
}
impl Mode {
    fn parse(args: &[String], settings: &Settings) -> Result<Self> {
        let args = args.iter().map(String::as_str).collect::<Vec<_>>();
        match args.as_slice() {
            ["--status"] | ["--dry-run"] | ["--once", "--dry-run"] | ["--dry-run", "--once"] => {
                Ok(Self::Preview)
            }
            ["--once"] => Ok(Self::Once),
            ["--loop"] => {
                let n = settings
                    .get("SPACE_SAFETY_SCHEDULE_INTERVAL_MINUTES")
                    .unwrap_or_else(|| "10".into())
                    .parse::<u64>()?;
                if !(1..=1440).contains(&n) {
                    return Err("interval must be 1..1440 minutes".into());
                }
                Ok(Self::Loop(Duration::from_secs(n * 60)))
            }
            _ => Err("expected data-schedule --status | --once [--dry-run] | --loop".into()),
        }
    }
}
fn read(path: &Path, key: Option<&str>) -> Result<Cycle> {
    Cycle::read(&mut diagnostics::open(path)?, key.is_some())
}
fn tick(path: &Path, live: bool, key: Option<&str>) -> Result<Cycle> {
    let mut cycle = read(path, key)?;
    if live {
        let mut writer = None;
        cycle.execute(|endpoint| {
            if writer.is_none() {
                let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                db.busy_timeout(Duration::from_secs(5))?;
                db.execute_batch("PRAGMA trusted_schema=OFF;")?;
                writer = Some(db);
            }
            endpoint.execute(writer.as_mut().expect("opened writer"), key)
        });
    }
    Ok(cycle)
}
pub fn run(args: &[String]) -> Result<()> {
    let settings = Settings::load()?;
    let token = settings
        .get(keeptrack::KEY)
        .filter(|k| !k.trim().is_empty());
    let key = token.as_deref();
    let mode = Mode::parse(args, &settings)?;
    let live = !matches!(mode, Mode::Preview);
    let path = settings.database();
    if live
        && [
            "SPACE_SAFETY_DB",
            "SPACE_SAFETY_BASE_DB",
            "SPACE_SAFETY_DATA_DIR",
        ]
        .iter()
        .all(|k| settings.get(k).is_none())
    {
        return Err("set an explicit database for scheduled refresh".into());
    }
    if let Mode::Loop(cap) = mode {
        drop(diagnostics::open(&path)?);
        loop {
            let delay = match tick(&path, true, key) {
                Ok(cycle) => {
                    println!("{}", cycle.report(true));
                    // Re-read claims after HTTP, including changes from other workers.
                    read(&path, key)
                        .and_then(|c| Ok(c.delay(store::now_ms()?, cap)))
                        .unwrap_or(cap)
                }
                Err(_) => {
                    eprintln!("schedule read failed");
                    cap
                }
            };
            std::thread::sleep(delay);
        }
    }
    let cycle = tick(&path, live, key)?;
    println!("{}", serde_json::to_string_pretty(&cycle.report(live))?);
    if cycle.failed {
        return Err("one or more scheduled sources require attention".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests;
