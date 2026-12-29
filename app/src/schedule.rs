//! Refresh decisions shared by the read-only planner and the transactional claims.
pub(crate) mod catalogue;
pub(crate) mod download;
pub(crate) mod lease;
mod orbits;
mod pipeline;
use crate::{
    Result,
    diagnostics::{self, Settings},
    discos,
    keeptrack::{self, Group},
    public::{self, Source},
    space_track,
    store::{self, Feed},
    sync,
    transport::Validators,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Endpoint {
    Public(Source),
    Environment(Feed),
    KeepTrack(Group),
    Discos(discos::Group),
    Track(space_track::Feed),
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
            Self::Discos(g) => g.id(),
            Self::Track(feed) => feed.id().into(),
        }
    }
    pub(crate) fn plan(self, db: &Connection, now: i64) -> Result<Plan> {
        let id = self.id();
        let floor = match self {
            Self::Public(s) => s.minutes(),
            Self::Track(feed) => feed.minutes(),
            Self::Environment(_) | Self::KeepTrack(_) | Self::Discos(_) => 1440,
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
                Self::Track(_) | Self::Public(_) | Self::KeepTrack(_) | Self::Discos(_) => {
                    policy.minutes.max(floor)
                }
                Self::Environment(_) if policy.minutes > 0 => policy.minutes,
                _ => return Err("invalid refresh interval".into()),
            };
            if matches!(self, Self::Track(space_track::Feed::Decay))
                && let Some(at) = policy.attempt.as_ref()
            {
                p.wait(
                    epoch(db, at)?.saturating_add(86_400_000),
                    if policy.failed {
                        "retry_later"
                    } else {
                        "not_due"
                    },
                );
            }
            if policy.failed {
                retry = Some(policy.attempt.ok_or("missing attempt time")?);
            }
        }
        download::merge(db, &mut p)?;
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
            Self::Discos(group) => {
                if let Some(at) = p.success.as_ref() {
                    p.wait(epoch(db, at)?.saturating_add(period), "not_due")
                }
                if let Some(at) = retry {
                    p.wait(epoch(db, &at)?.saturating_add(60_000), "retry_later")
                }
                let (busy, after) = discos::deadlines(db, group)?;
                p.wait(busy, "running");
                p.wait(after, "retry_later");
            }
            Self::Track(_) | Self::KeepTrack(_) => {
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
    fn execute(self, db: &mut Connection, auth: Authorization, incremental: bool) -> Result<Value> {
        match self {
            Self::Public(s) => {
                public::prepare(db)?;
                if matches!(s, Source::BookCat | Source::BookOmm) {
                    db.execute_batch(crate::spacebook::SCHEMA)?;
                }
                if public::reference::SOURCES.contains(&s) {
                    return public::reference::poll(db, s);
                }
                public::poll(db, s)
            }
            Self::Environment(f) => sync::poll_one(db, f),
            Self::KeepTrack(g) => {
                keeptrack::poll(db, g, auth.keeptrack.ok_or("missing key")?, None)
            }
            Self::Track(feed) => auth.track.ok_or("missing credentials")?.poll(db, feed),
            Self::Discos(g) => discos::poll(
                db,
                g,
                auth.discos.ok_or("missing token")?,
                if incremental { 1 } else { u32::MAX },
            ),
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
    pub(crate) fn next_ms(&self) -> Option<i64> {
        self.next
    }
    fn wait(&mut self, until: i64, reason: &'static str) {
        if self.next.is_some_and(|x| until > x) {
            self.next = Some(until);
            self.status = reason;
        }
    }
    pub(crate) fn row(&self, db: &Connection) -> Result<Value> {
        Ok(
            json!({"id":self.endpoint.id(),"state":self.status,"interval_minutes":self.minutes,
            "last_success_utc":self.success,"next_allowed_utc":self.next.map(|t|store::utc(db,t)).transpose()?}),
        )
    }
}

#[derive(Default, Clone, Copy)]
struct Authorization<'a> {
    pipeline: Option<pipeline::Config<'a>>,
    track: Option<&'a space_track::Session>,
    keeptrack: Option<&'a str>,
    discos: Option<&'a str>,
}
#[derive(Clone, Copy, PartialEq)]
enum Lane {
    All,
    Observations,
    Remaining,
    Catalogue,
    Orbits,
    Alerts,
    Reference,
    Monitor,
}
impl Lane {
    fn accepts(self, e: Endpoint) -> bool {
        if self == Self::Monitor {
            return matches!(
                e,
                Endpoint::Public(
                    Source::Radio | Source::Solar | Source::Manifest | Source::Socrates
                ) | Endpoint::Environment(Feed::Weather | Feed::Orientation)
            );
        }
        if self == Self::Reference {
            return match e {
                Endpoint::Public(s) => public::reference::SOURCES.contains(&s),
                Endpoint::Track(
                    space_track::Feed::Decay
                    | space_track::Feed::LaunchSite
                    | space_track::Feed::Boxscore,
                ) => true,
                _ => false,
            };
        }
        if self == Self::Alerts {
            return matches!(
                e,
                Endpoint::Track(space_track::Feed::Cdm | space_track::Feed::Tip)
            );
        }
        if self == Self::Orbits {
            return matches!(
                e,
                Endpoint::Public(Source::Gp | Source::BookOmm)
                    | Endpoint::Track(space_track::Feed::Gp)
            );
        }
        if self == Self::Catalogue {
            return catalogue::selected(e);
        }
        self == Self::All
            || (self == Self::Observations) == matches!(e,Endpoint::Public(s) if s.observation())
    }
}

struct Cycle {
    stages: Option<Value>,
    scope: String,
    plans: Vec<Plan>,
    rows: Vec<Value>,
    failed: bool,
    at: String,
}
impl Cycle {
    fn read(db: &mut Connection, auth: Authorization, lane: Lane) -> Result<Self> {
        let tx = db.transaction()?;
        let now = store::now_ms()?;
        let mut cycle = Self {
            stages: None,
            scope: match (auth.keeptrack.is_some(), auth.discos.is_some()) {
                (false, false) => "public_environment",
                (true, false) => "public_environment_keeptrack",
                (false, true) => "public_environment_discos",
                (true, true) => "public_environment_keeptrack_discos",
            }
            .to_string(),
            plans: vec![],
            rows: vec![],
            failed: false,
            at: store::utc(&tx, now)?,
        };
        let groups = Group::FEEDS
            .into_iter()
            .chain([Group::Catalogue])
            .filter(|_| lane == Lane::Catalogue || auth.keeptrack.is_some())
            .map(Endpoint::KeepTrack);
        let esa = discos::Group::ALL
            .into_iter()
            .filter(|_| lane == Lane::Catalogue || auth.discos.is_some())
            .map(Endpoint::Discos);
        let track = space_track::Feed::ALL
            .into_iter()
            .filter(|_| {
                matches!(
                    lane,
                    Lane::Catalogue | Lane::Orbits | Lane::Alerts | Lane::Reference
                ) || auth.track.is_some()
            })
            .map(Endpoint::Track);
        if auth.track.is_some() {
            cycle.scope.push_str("_space_track");
        }
        if lane == Lane::Monitor {
            cycle.scope = "monitor".into();
        } else if lane == Lane::Reference {
            cycle.scope = "reference".into();
        } else if lane == Lane::Catalogue {
            cycle.scope = "catalogue".into();
        } else if lane == Lane::Orbits {
            cycle.scope = "orbits".into();
        } else if lane == Lane::Alerts {
            cycle.scope = "alerts".into();
        }
        for endpoint in Endpoint::all()
            .chain(
                [Source::BookCat, Source::BookOmm]
                    .into_iter()
                    .filter(|_| {
                        matches!(lane, Lane::Catalogue | Lane::Orbits) || auth.pipeline.is_some()
                    })
                    .map(Endpoint::Public),
            )
            .chain(
                public::reference::SOURCES
                    .into_iter()
                    .filter(|_| lane == Lane::Reference)
                    .map(Endpoint::Public),
            )
            .chain(groups)
            .chain(esa)
            .chain(track)
            .filter(|e| lane.accepts(*e))
        {
            match endpoint.plan(&tx, now).and_then(|p| Ok((p.row(&tx)?, p))) {
                Ok((mut row, plan)) => {
                    if matches!(
                        lane,
                        Lane::Catalogue | Lane::Orbits | Lane::Alerts | Lane::Reference
                    ) && !catalogue::configured(endpoint, auth)
                    {
                        row["sync_block"] = json!("credentials_missing");
                    } else {
                        cycle.plans.push(plan);
                    }
                    cycle.rows.push(row);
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
                "ok" | "unchanged" | "not_due" | "disabled" | "running" | "partial"
            ) {
                self.failed = true;
            }
            row["result"] = json!({"status":status,"processed":result["processed"],"wire_bytes":result["wire_bytes"]});
            if matches!(p.endpoint, Endpoint::Track(crate::space_track::Feed::Decay)) {
                for key in ["day", "minute", "timestamp", "unknown"] {
                    if let Some(n) = result["decay_precision"][key].as_u64() {
                        row["result"]["decay_precision"][key] = json!(n);
                    }
                }
            }
            if let Some(n) = result["tle_unavailable"].as_u64() {
                row["result"]["tle_unavailable"] = json!(n);
            }
            if matches!(p.endpoint, Endpoint::Track(_) | Endpoint::KeepTrack(_))
                && status == "failed"
                && let Some(reason) = result["reason"].as_str()
                && matches!(
                    reason,
                    "authorization_failed"
                        | "rate_limited"
                        | "redirect_rejected"
                        | "endpoint_not_found"
                        | "upstream_error"
                        | "http_error"
                        | "timeout"
                        | "transport_failed"
                        | "storage_failed"
                        | "storage_full"
                        | "invalid_response"
                        | "budget_exhausted"
                        | "response_too_large"
                        | "snapshot_rejected"
                        | "invalid_cdm"
                )
            {
                row["result"]["reason"] = json!(reason);
                if matches!(p.endpoint, Endpoint::Track(_))
                    && let Some(location) = space_track::safe_location(&result["location"])
                {
                    row["result"]["location"] = location;
                    if matches!(p.endpoint, Endpoint::Track(space_track::Feed::Decay))
                        && reason == "invalid_response"
                        && let Some(issues) = space_track::safe_issues(&result["decay_issues"])
                    {
                        row["result"]["decay_issues"] = issues;
                    }
                }
            }
            if matches!(p.endpoint, Endpoint::Discos(_)) {
                for k in ["staged", "next_resource", "next_page", "received", "reason"] {
                    if let Some(v) = result.get(k) {
                        row["result"][k] = v.clone();
                    }
                }
            }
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
        let mut result = json!({"scope":self.scope,"mode":if live{"once"}else{"preview"},"planned_at_utc":self.at,
            "failed":self.failed,"sources":self.rows});
        if let Some(stages) = &self.stages {
            result["pipeline"] = stages.clone();
        }
        result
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
fn read(path: &Path, auth: Authorization, lane: Lane) -> Result<Cycle> {
    Cycle::read(&mut diagnostics::open(path)?, auth, lane)
}
fn tick(path: &Path, live: bool, auth: Authorization, lane: Lane) -> Result<Cycle> {
    let mut cycle = read(path, auth, lane)?;
    if live {
        let mut writer = None;
        cycle.execute(|endpoint| {
            if writer.is_none() {
                let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                db.busy_timeout(Duration::from_secs(5))?;
                db.execute_batch("PRAGMA trusted_schema=OFF;")?;
                writer = Some(db);
            }
            endpoint.execute(
                writer.as_mut().expect("opened writer"),
                auth,
                lane != Lane::All,
            )
        });
    }
    if let Some(config) = auth.pipeline {
        config.finish(&mut cycle, live);
    }
    Ok(cycle)
}
pub fn run(args: &[String]) -> Result<()> {
    if let [flag, rest @ ..] = args
        && flag == "--monitor"
    {
        let settings = Settings::load()?;
        let mode = Mode::parse(rest, &settings)?;
        return execute_schedule(&settings, mode, Authorization::default(), Lane::Monitor);
    }
    if let [flag, rest @ ..] = args
        && matches!(flag.as_str(), "--orbits" | "--alerts" | "--reference")
    {
        return orbits::run_scoped(
            rest,
            if flag == "--reference" {
                Lane::Reference
            } else if flag == "--alerts" {
                Lane::Alerts
            } else {
                Lane::Orbits
            },
        );
    }
    let settings = Settings::load()?;
    let token = settings
        .get(keeptrack::KEY)
        .filter(|k| !k.trim().is_empty());
    let esa = settings.get(discos::KEY).filter(|k| !k.trim().is_empty());
    let session = space_track::Session::new(&settings);
    let (pipeline, args) = pipeline::Config::parse(args, &settings)?;
    let auth = Authorization {
        pipeline,
        track: session.as_ref(),
        keeptrack: token.as_deref(),
        discos: esa.as_deref(),
    };
    let mode = Mode::parse(&args, &settings)?;
    execute_schedule(&settings, mode, auth, Lane::All)
}
fn execute_schedule(
    settings: &Settings,
    mode: Mode,
    auth: Authorization,
    lane: Lane,
) -> Result<()> {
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
        if matches!(
            lane,
            Lane::Orbits | Lane::Alerts | Lane::Reference | Lane::Monitor
        ) {
            loop {
                std::thread::sleep(refresh(&path, auth, lane, cap));
            }
        }
        let obs_path = path.clone();
        return watch(
            move || refresh(&obs_path, Authorization::default(), Lane::Observations, cap),
            || refresh(&path, auth, Lane::Remaining, cap),
        );
    }
    let cycle = tick(&path, live, auth, lane)?;
    println!("{}", serde_json::to_string_pretty(&cycle.report(live))?);
    if cycle.failed {
        return Err("one or more scheduled sources require attention".into());
    }
    Ok(())
}
fn refresh(path: &Path, auth: Authorization, lane: Lane, cap: Duration) -> Duration {
    match tick(path, true, auth, lane) {
        Ok(cycle) => {
            println!("{}", cycle.report(true));
            read(path, auth, lane)
                .and_then(|c| Ok(c.delay(store::now_ms()?, cap)))
                .unwrap_or(cap)
        }
        Err(_) => {
            eprintln!("schedule read failed");
            cap
        }
    }
}

pub(crate) fn watch(
    mut observations: impl FnMut() -> Duration + Send + 'static,
    mut remaining: impl FnMut() -> Duration,
) -> Result<()> {
    let worker = std::thread::Builder::new()
        .name("observations".into())
        .spawn(move || {
            loop {
                std::thread::sleep(observations());
            }
        })?;
    loop {
        let delay = remaining();
        if worker.is_finished() {
            return Err("observation worker exited".into());
        }
        std::thread::sleep(delay);
    }
}
#[cfg(test)]
mod tests;
