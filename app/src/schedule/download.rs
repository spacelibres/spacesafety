//! Source catalogue, read-only planning, and explicit archive operations.
use super::{
    Endpoint, Plan, Policy, Settings, Source, diagnostics, discos, epoch, space_track, store,
};
use crate::Result;
pub(crate) mod sweep;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::PathBuf, sync::LazyLock};

#[derive(Serialize, Deserialize, PartialEq, Eq, Copy, Clone)]
#[serde(rename_all = "kebab-case")]
enum Provider {
    SpaceTrack,
    Spacebook,
    Discos,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    #[serde(rename = "3le")]
    Tle,
    Json,
    Csv,
    Kvn,
    Xml,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Spec<'a> {
    id: &'a str,
    upstream: Provider,
    path: &'a str,
    format: Format,
    refresh_minutes: i64,
    authenticated: bool,
    via_proxy: bool,
    purpose: &'a str,
    load: &'a str,
    #[serde(rename = "approxMB")]
    approx_mb: f64,
}

static CATALOGUE: LazyLock<[Spec<'static>; 25]> = LazyLock::new(|| {
    serde_json::from_str(include_str!("downloads.json"))
        .expect("invalid embedded archive catalogue")
});

pub(crate) fn formats() -> impl Iterator<Item = (&'static str, &'static str)> {
    CATALOGUE.iter().map(|s| {
        (
            s.id,
            match s.format {
                Format::Tle => "tle",
                Format::Json => "json",
                Format::Csv => "csv",
                Format::Kvn => "kvn",
                Format::Xml => "xml",
            },
        )
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Extra {
    Tle,
    Xp,
    Details,
    Supplemental,
    CatalogueCsv,
    DetailsCsv,
    Weather,
    Eop,
}
impl Extra {
    const ALL: [Self; 8] = [
        Self::Tle,
        Self::Xp,
        Self::Details,
        Self::Supplemental,
        Self::CatalogueCsv,
        Self::DetailsCsv,
        Self::Weather,
        Self::Eop,
    ];
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Tle => "spacebook-entity-tle",
            Self::Xp => "spacebook-xp-tle",
            Self::Details => "spacebook-satcat-details",
            Self::Supplemental => "spacebook-satcat-supplemental",
            Self::CatalogueCsv => "spacebook-satcat-csv",
            Self::DetailsCsv => "spacebook-satcat-details-csv",
            Self::Weather => "spacebook-spaceweather",
            Self::Eop => "spacebook-eop",
        }
    }
    fn index(self) -> usize {
        CATALOGUE
            .iter()
            .position(|s| {
                s.id == self.id() && s.upstream == Provider::Spacebook && !s.authenticated
            })
            .expect("missing public Spacebook archive specification")
    }
    pub(crate) fn url(self) -> &'static str {
        static URLS: LazyLock<[String; 25]> = LazyLock::new(|| {
            std::array::from_fn(|i| format!("https://www.spacebook.com/{}", CATALOGUE[i].path))
        });
        &URLS[self.index()]
    }
    pub(crate) fn format(self) -> &'static str {
        formats().nth(self.index()).unwrap().1
    }
    pub(crate) fn minutes(self) -> i64 {
        CATALOGUE[self.index()].refresh_minutes
    }
    pub(crate) fn limit_mib(self) -> u64 {
        match self {
            Self::Tle | Self::Xp | Self::Eop | Self::Weather => 12,
            Self::CatalogueCsv | Self::Supplemental => 32,
            Self::DetailsCsv => 64,
            Self::Details => 128,
        }
    }
}
impl Spec<'_> {
    fn endpoint(&self) -> Option<Endpoint> {
        match self.upstream {
            Provider::SpaceTrack => space_track::Feed::ALL
                .into_iter()
                .find(|f| f.id() == self.id)
                .map(Endpoint::Track),
            Provider::Discos => discos::Group::ALL
                .into_iter()
                .find(|g| g.id() == self.id)
                .map(Endpoint::Discos),
            Provider::Spacebook => match self.id {
                "spacebook-omm-json" => Some(Endpoint::Public(Source::BookOmm)),
                "spacebook-satcat" => Some(Endpoint::Public(Source::BookCat)),
                "spacebook-omm-kvn" => Some(Endpoint::Public(Source::BookKvn)),
                "spacebook-omm-xml" => Some(Endpoint::Public(Source::BookXml)),
                id => Extra::ALL
                    .into_iter()
                    .find(|f| f.id() == id)
                    .map(|f| Endpoint::Public(Source::BookExtra(f))),
            },
        }
    }
}

// A legacy downloader reaps unfinished work after six hours. Native leases
// continue to use their own expiry, including resumable DISCOS cursors.
const LEGACY_LEASE: i64 = 6 * 3_600_000;

#[derive(Default)]
struct History {
    minutes: i64,
    disabled: bool,
    success: Option<i64>,
    busy: Option<i64>,
    retry: Option<i64>,
}

impl History {
    fn read(db: &Connection, ids: &[&str], floor: i64) -> Result<Self> {
        let mut h = Self {
            minutes: floor,
            ..Self::default()
        };
        let has_fetches = db.table_exists(None, "source_fetches")?;
        for &id in ids {
            if let Some(policy) = Policy::lookup(db, id)? {
                h.disabled |= !policy.enabled;
                h.minutes = h.minutes.max(policy.minutes);
                if let Some(at) = policy.success {
                    h.success = h.success.max(Some(epoch(db, &at)?));
                }
                if policy.failed {
                    let at = policy.attempt.ok_or("missing attempt time")?;
                    h.retry = h.retry.max(Some(epoch(db, &at)?));
                }
            }
            if !has_fetches {
                continue;
            }
            let last:Option<String>=db.query_row("SELECT finished_at FROM source_fetches WHERE source_id=? AND status IN ('ok','unchanged') ORDER BY julianday(finished_at) DESC LIMIT 1",[id],|r|r.get(0)).optional()?;
            if let Some(at) = last {
                h.success = h.success.max(Some(epoch(db, &at)?));
            }
            let mut q = db.prepare(
                "SELECT started_at FROM source_fetches WHERE source_id=? AND status='running'",
            )?;
            for at in q.query_map([id], |r| r.get::<_, String>(0))? {
                h.busy = h
                    .busy
                    .max(Some(epoch(db, &at?)?.saturating_add(LEGACY_LEASE)));
            }
        }
        Ok(h)
    }

    fn deadline(&self, now: i64) -> (&'static str, Option<i64>) {
        if self.disabled {
            return ("disabled", None);
        }
        let period = self.minutes.saturating_mul(60_000);
        let mut result = ("due", now);
        for (state, until) in [
            ("not_due", self.success.map(|t| t.saturating_add(period))),
            ("retry_later", self.retry.map(|t| t.saturating_add(period))),
            ("running", self.busy),
        ] {
            if let Some(t) = until
                && t > result.1
            {
                result = (state, t)
            }
        }
        (result.0, Some(result.1))
    }

    fn row(&self, db: &Connection, id: &str, now: i64) -> Result<Value> {
        let (state, next) = self.deadline(now);
        Ok(
            json!({"id":id,"state":state,"interval_minutes":self.minutes,"last_success_utc":self.success.map(|t|store::utc(db,t)).transpose()?,"next_allowed_utc":next.map(|t|store::utc(db,t)).transpose()?}),
        )
    }
}

pub(super) fn merge(db: &Connection, p: &mut Plan) -> Result<()> {
    let aliases: &[&str] = match p.endpoint {
        Endpoint::Public(Source::BookExtra(f)) => &[f.id()],
        Endpoint::Public(Source::BookKvn) => &["spacebook-omm-kvn"],
        Endpoint::Public(Source::BookXml) => &["spacebook-omm-xml"],
        Endpoint::Public(Source::BookCat) => &["spacebook-satcat"],
        Endpoint::Public(Source::BookOmm) => &["spacebook-omm-json", "spacebook-omm"],
        Endpoint::Track(space_track::Feed::Gp) => &["space-track"],
        Endpoint::Track(_) | Endpoint::Discos(_) => &[],
        _ => return Ok(()),
    };
    let mut legacy = History::read(db, aliases, p.minutes)?;
    // Direct ingest commits policy and capture together. Older archive crawls
    // may have a capture without a matching registry update.
    if db.table_exists(None, "source_fetches")? {
        let id = p.endpoint.id();
        let registered = Policy::lookup(db, &id)?.is_some();
        let last:Option<String>=db.query_row(
 "SELECT finished_at FROM source_fetches WHERE source_id=?1 AND status IN ('ok','unchanged')
 AND (path IS NOT NULL OR NOT ?2) ORDER BY julianday(finished_at) DESC LIMIT 1",
 rusqlite::params![id,registered],|r|r.get(0)).optional()?;
        if let Some(at) = last {
            legacy.success = legacy.success.max(Some(epoch(db, &at)?))
        }
        if matches!(p.endpoint, Endpoint::Discos(_)) {
            let work: Option<String> = if db.table_exists(None, "discos_work")? {
                db.query_row("SELECT fetch FROM discos_work WHERE source=?", [&id], |r| {
                    r.get(0)
                })
                .optional()?
            } else {
                None
            };
            let mut q=db.prepare("SELECT started_at FROM source_fetches WHERE source_id=? AND status='running' AND id IS NOT ?")?;
            for at in q.query_map(rusqlite::params![id, work], |r| r.get::<_, String>(0))? {
                legacy.busy = legacy
                    .busy
                    .max(Some(epoch(db, &at?)?.saturating_add(LEGACY_LEASE)));
            }
        }
    }
    p.minutes = legacy.minutes;
    if let Some(t) = legacy.success
        && p.success
            .as_deref()
            .map(|at| epoch(db, at))
            .transpose()?
            .is_none_or(|at| t > at)
    {
        p.success = Some(store::utc(db, t)?)
    }
    let (state, next) = legacy.deadline(p.next.ok_or("missing schedule time")?);
    if let Some(at) = next {
        p.wait(at, state)
    } else {
        p.status = state;
        p.next = None
    }
    Ok(())
}

#[derive(Clone, Default)]
struct Options {
    sweep: bool,
    prune: bool,
    looping: bool,
    force: bool,
    concurrency: Option<usize>,
    list: bool,
    status: bool,
    once: bool,
    replay: bool,
    verify: bool,
    max_pages: Option<u32>,
    root: Option<PathBuf>,
    day: Option<String>,
    db: Option<PathBuf>,
    only: BTreeSet<String>,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut o = Self::default();
        let mut it = args.iter();
        while let Some(flag) = it.next() {
            match flag.as_str() {
                "--sweep" if !o.sweep => o.sweep = true,
                "--prune" if !o.prune => o.prune = true,
                "--loop" if !o.looping => o.looping = true,
                "--force" if !o.force => o.force = true,
                "--concurrency" if o.concurrency.is_none() => {
                    o.concurrency = Some(
                        it.next()
                            .ok_or("missing concurrency")?
                            .parse::<usize>()
                            .ok()
                            .filter(|n| *n > 0)
                            .ok_or("positive concurrency required")?,
                    )
                }
                "--max-pages" if o.max_pages.is_none() => {
                    o.max_pages = Some(
                        it.next()
                            .ok_or("missing page budget")?
                            .parse::<u32>()
                            .ok()
                            .filter(|v| *v > 0)
                            .ok_or("positive page budget required")?,
                    )
                }
                "--list" if !o.list => o.list = true,
                "--once" if !o.once => o.once = true,
                "--replay" if !o.replay => o.replay = true,
                "--verify" if !o.verify => o.verify = true,
                "--root" if o.root.is_none() => {
                    o.root = Some(
                        it.next()
                            .filter(|s| !s.trim().is_empty() && !s.starts_with('-'))
                            .ok_or("expected archive root")?
                            .into(),
                    )
                }
                "--day" if o.day.is_none() => {
                    let day = it.next().ok_or("expected archive date")?;
                    if day.len() != 10 {
                        return Err("expected YYYY-MM-DD".into());
                    }
                    crate::utc::timestamp(&format!("{day}T00:00:00Z"))?;
                    o.day = Some(day.clone());
                }
                "--status" if !o.status => o.status = true,
                "--db" if o.db.is_none() => {
                    o.db = Some(
                        it.next()
                            .filter(|s| !s.trim().is_empty() && !s.starts_with('-'))
                            .ok_or("expected database path")?
                            .into(),
                    )
                }
                "--only" if o.only.is_empty() => {
                    for id in it
                        .next()
                        .ok_or("expected download IDs")?
                        .split(',')
                        .map(str::trim)
                    {
                        if !CATALOGUE.iter().any(|s| s.id == id) || !o.only.insert(id.to_owned()) {
                            return Err("unknown or duplicate download ID".into());
                        }
                    }
                }
                _ => return Err("unexpected sources-download option".into()),
            }
        }
        // The npm alias supplies --sweep even when listing the catalogue.
        if (o.list || o.status) && o.sweep {
            o.sweep = false;
            o.prune = false;
        }
        if o.looping {
            o.sweep = true;
        }
        if !o.sweep && (o.force || o.prune || o.concurrency.is_some()) {
            return Err("--prune, --force and --concurrency require --sweep".into());
        }
        if [o.list, o.status, o.once, o.replay, o.verify, o.sweep]
            .iter()
            .filter(|b| **b)
            .count()
            != 1
            || (o.list || o.verify) && o.db.is_some()
            || !o.replay && !o.verify && o.day.is_some()
            || o.replay && o.db.is_none()
            || !(o.once || o.replay || o.verify || o.sweep) && o.root.is_some()
        {
            return Err(
                "expected --list, --status, --sweep, --loop, --once/--verify --only IDs or --replay --only IDs --db NEW"
                    .into(),
            );
        }
        if (o.once || o.replay || o.verify)
            && (o.only.is_empty()
                || o.specs().any(|spec| {
                    !((o.once || o.verify)
                        && matches!(
                            spec.endpoint(),
                            Some(
                                Endpoint::Public(
                                    Source::BookKvn | Source::BookXml | Source::BookExtra(_)
                                ) | Endpoint::Track(_)
                                    | Endpoint::Discos(_)
                            )
                        )
                        || matches!(
                            spec.endpoint(),
                            Some(Endpoint::Public(Source::BookCat | Source::BookOmm))
                        ))
                }))
        {
            return Err("select supported archive sources explicitly".into());
        }
        if (o.once || o.verify)
            && o.specs()
                .any(|s| Some(s.upstream) != o.specs().next().map(|v| v.upstream))
        {
            return Err("select one archive provider".into());
        }
        if o.max_pages.is_some()
            && (!(o.once || o.sweep) || !o.specs().any(|s| s.upstream == Provider::Discos))
        {
            return Err("--max-pages requires DISCOS --once".into());
        }
        Ok(o)
    }
    fn specs(&self) -> impl Iterator<Item = &'static Spec<'static>> + '_ {
        CATALOGUE
            .iter()
            .filter(|s| self.only.is_empty() || self.only.contains(s.id))
    }
    fn list(&self) -> Value {
        let items: Vec<_> = self.specs().collect();
        let mb = items.iter().map(|s| s.approx_mb).sum::<f64>();
        json!({"count":items.len(),"estimated_mb":(mb*1000.).round()/1000.,"downloads":items})
    }
}

#[derive(Default)]
struct Access {
    track: bool,
    discos: bool,
    budget: Option<Value>,
}

fn status(db: &Connection, now: i64, o: &Options, access: &Access) -> Result<Value> {
    let mut rows = vec![];
    let mut due = vec![];
    let mut eligible = vec![];
    let mut invalid = vec![];
    for s in o.specs() {
        let endpoint = s.endpoint();
        let result = match endpoint {
            Some(e) => e.plan(db, now).and_then(|p| p.row(db)),
            None => {
                History::read(db, &[s.id], s.refresh_minutes).and_then(|h| h.row(db, s.id, now))
            }
        };
        let mut row = result.unwrap_or_else(|_| {
            invalid.push(s.id);
            json!({"state":"invalid_ledger","next_allowed_utc":null})
        });
        row["sync_id"] = json!(endpoint.map(Endpoint::id));
        row["id"] = json!(s.id);
        row["catalogue_minutes"] = json!(s.refresh_minutes);
        let block = match s.upstream {
            Provider::Spacebook if endpoint.is_none() => Some("archive_only"),
            Provider::SpaceTrack if !access.track => Some("credentials_missing"),
            Provider::SpaceTrack
                if access
                    .budget
                    .as_ref()
                    .is_some_and(|b| b["exhausted"] == true) =>
            {
                Some("budget_exhausted")
            }
            Provider::Discos if !access.discos => Some("credentials_missing"),
            _ => None,
        };
        row["sync_block"] = json!(block);
        if row["state"] == "due" {
            due.push(s.id);
            if block.is_none() {
                eligible.push(s.id)
            }
        }
        rows.push(row)
    }
    Ok(
        json!({"read_only":true,"at_utc":store::utc(db,now)?,"count":rows.len(),"rows":rows,"due":due,"eligible":eligible,"invalid":invalid,"space_track_budget":access.budget}),
    )
}

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let o = Options::parse(args)?;
    if o.sweep || o.once {
        return sweep::run(o);
    }
    if o.replay || o.verify {
        return archive(&o);
    }
    if o.list {
        return Ok(o.list());
    }
    inspect(&o)
}
fn archive(o: &Options) -> Result<Value> {
    use crate::public::book_archive;
    if o.specs().any(|s| s.upstream == Provider::Discos) {
        let groups: Vec<_> = o
            .specs()
            .filter_map(|s| match s.endpoint() {
                Some(Endpoint::Discos(g)) => Some(g),
                _ => None,
            })
            .collect();
        let root = o
            .root
            .as_deref()
            .unwrap_or(std::path::Path::new("data/archive"));
        if o.verify {
            return discos::archive::verify(root, &groups, o.day.as_deref());
        }
        return discos::archive::once(
            root,
            &groups,
            o.db.as_deref(),
            o.max_pages.unwrap_or(u32::MAX),
        );
    }
    if o.specs().any(|s| s.upstream == Provider::SpaceTrack) {
        let feeds: Vec<_> = o
            .specs()
            .filter_map(|s| match s.endpoint() {
                Some(Endpoint::Track(f)) => Some(f),
                _ => None,
            })
            .collect();
        let root = o
            .root
            .as_deref()
            .unwrap_or(std::path::Path::new("data/archive"));
        if o.verify {
            return space_track::archive::verify(root, &feeds, o.day.as_deref());
        }
        return space_track::archive::once(root, &feeds, o.db.as_deref());
    }
    let sources: Vec<_> = o
        .specs()
        .map(|s| match s.endpoint() {
            Some(Endpoint::Public(source)) => source,
            _ => unreachable!(),
        })
        .collect();
    let root = o
        .root
        .as_deref()
        .unwrap_or(std::path::Path::new("data/archive"));
    if o.verify {
        return book_archive::verify_archives(root, &sources, o.day.as_deref());
    }
    if o.replay {
        return book_archive::replay(o.db.as_deref().unwrap(), root, &sources, o.day.as_deref());
    }
    let path = match o.db.as_ref() {
        Some(path) => path.clone(),
        None => Settings::load()?.database(),
    };
    book_archive::once(&path, root, &sources, o.force)
}
fn inspect(o: &Options) -> Result<Value> {
    let config = Settings::load()?;
    let mut db = diagnostics::open(&o.db.clone().unwrap_or_else(|| config.database()))?;
    let tx = db.transaction()?;
    let now = store::now_ms()?;
    let track = o.specs().any(|s| s.upstream == Provider::SpaceTrack);
    let access = Access {
        track: track && space_track::configured(&config),
        discos: config
            .get(discos::KEY)
            .is_some_and(|v| !v.trim().is_empty()),
        budget: track
            .then(|| diagnostics::budget::status(&config, &store::utc(&tx, now)?))
            .transpose()?,
    };
    status(&tx, now, o, &access)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Result<Connection> {
        let db = Connection::open_in_memory()?;
        crate::public::prepare(&db)?;
        Ok(db)
    }
    fn options(args: &[&str]) -> Result<Options> {
        Options::parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }
    fn one(db: &Connection, id: &str, now: i64) -> Result<Value> {
        Ok(status(
            db,
            now,
            &options(&["--status", "--only", id])?,
            &Access::default(),
        )?["rows"][0]
            .take())
    }
    #[test]
    fn catalogue_matches_formats_and_direct_sources() -> Result<()> {
        let list = options(&["--list"])?.list();
        assert_eq!(list["count"], 25);
        assert_eq!(list["estimated_mb"], 573.155);
        assert_eq!(
            formats().map(|(id, _)| id).collect::<BTreeSet<_>>().len(),
            25
        );
        assert_eq!(CATALOGUE.iter().filter_map(Spec::endpoint).count(), 25);
        for item in CATALOGUE.iter() {
            assert!(
                item.id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'-' || b.is_ascii_digit())
            );
            assert!(!item.path.to_ascii_lowercase().contains("ocm"));
            assert!(
                !item.path.contains("..")
                    && !item.path.contains(':')
                    && !item.path.starts_with('/')
            );
            assert_eq!(item.authenticated, item.upstream != Provider::Spacebook);
            assert!(item.approx_mb > 0. && item.refresh_minutes > 0);
            if item.upstream != Provider::Spacebook {
                assert_eq!(item.endpoint().unwrap().id(), item.id)
            }
        }
        assert_eq!(
            options(&["--only", "space-track-gp, space-track-tip", "--list"])?.list()["count"],
            2
        );
        for args in [
            vec![],
            vec!["--list", "--status"],
            vec!["--force"],
            vec!["--list", "--db", "x"],
            vec!["--status", "--only", "space-track-gp,ocm"],
            vec!["--list", "--only", "space-track-tip,space-track-tip"],
            vec!["--status", "--only", ""],
        ] {
            assert!(options(&args).is_err())
        }
        Ok(())
    }
    #[test]
    fn read_only_and_access_separate_from_cadence() -> Result<()> {
        let db = db()?;
        db.execute_batch("PRAGMA query_only=ON")?;
        let count = db.total_changes();
        let o = options(&["--status"])?;
        let a = status(&db, 1, &o, &Access::default())?;
        assert_eq!(a["due"].as_array().unwrap().len(), 25);
        assert_eq!(a["eligible"].as_array().unwrap().len(), 12);
        let mut access = Access {
            track: true,
            discos: true,
            budget: Some(json!({"exhausted":true})),
        };
        let b = status(&db, 1, &o, &access)?;
        assert_eq!(b["eligible"].as_array().unwrap().len(), 18);
        assert_eq!(b["rows"][0]["sync_block"], "budget_exhausted");
        access.budget = Some(json!({"exhausted":false}));
        let c = status(&db, 1, &o, &access)?;
        assert_eq!(c["eligible"].as_array().unwrap().len(), 25);
        assert_eq!(db.total_changes(), count);
        Ok(())
    }
    #[test]
    fn legacy_success_and_304_constrain_native_claims() -> Result<()> {
        let db = db()?;
        db.execute_batch("INSERT INTO data_sources(id,label,kind,format,refresh_minutes,last_success_at,created_at,updated_at)
 VALUES ('spacebook-omm','','','',120,'1970-01-01T00:00:01Z','','');
 INSERT INTO source_fetches(id,source_id,started_at,finished_at,status,seq) VALUES
 ('1','spacebook-omm-json','','1970-01-01T00:00:02.345Z','unchanged',1),
 ('2','space-track','','1970-01-01T00:00:02.345Z','ok',2),
 ('3','space-track-tip','','1970-01-01T00:00:02.345Z','ok',3);")?;
        for (e, minutes) in [
            (Endpoint::Public(Source::BookOmm), 240),
            (Endpoint::Track(space_track::Feed::Gp), 120),
            (Endpoint::Track(space_track::Feed::Tip), 360),
        ] {
            let end = 2345 + minutes * 60_000;
            let p = e.plan(&db, end - 1)?;
            assert_eq!(p.status, "not_due");
            assert_eq!(p.next, Some(end));
            assert_eq!(e.plan(&db, end)?.status, "due");
        }
        db.execute_batch("UPDATE data_sources SET refresh_minutes=480;")?;
        assert_eq!(
            one(&db, "spacebook-omm-json", 20_000_000)?["interval_minutes"],
            480
        );
        db.execute_batch("UPDATE data_sources SET enabled=0;")?;
        assert_eq!(
            one(&db, "spacebook-omm-json", 40_000_000)?["state"],
            "disabled"
        );
        Ok(())
    }
    #[test]
    fn running_and_expired_legacy_records_preserve_discos_cursor() -> Result<()> {
        let db = db()?;
        db.execute_batch(
            "INSERT INTO source_fetches(id,source_id,started_at,status,seq) VALUES
 ('1','spacebook-satcat','1970-01-01T00:00:01Z','running',1),
 ('2','discos-objects','1970-01-01T00:00:01Z','running',2);
 CREATE TABLE discos_work(source TEXT,fetch TEXT,expires INTEGER);",
        )?;
        for id in ["spacebook-satcat", "discos-objects"] {
            assert_eq!(one(&db, id, LEGACY_LEASE + 999)?["state"], "running");
            assert_eq!(one(&db, id, LEGACY_LEASE + 1000)?["state"], "due");
        }
        db.execute_batch("INSERT INTO discos_work VALUES('discos-objects','2',2000)")?;
        assert_eq!(one(&db, "discos-objects", 1999)?["state"], "running");
        assert_eq!(one(&db, "discos-objects", 2000)?["state"], "due");
        Ok(())
    }
    #[test]
    fn native_deadlines_and_failed_legacy_attempts_are_private() -> Result<()> {
        let db = db()?;
        db.execute_batch("INSERT INTO public_sync(feed,checked) VALUES('spacebook-omm',1000);
 INSERT INTO data_sources(id,label,kind,format,last_attempt_at,last_error,created_at,updated_at) VALUES
 ('space-track-decay','','','','1970-01-01 00:00:01','hidden','',''),
 ('spacebook-omm-xml','','','','1970-01-01 00:00:01','hidden','',''),
 ('spacebook-eop','','','','bad','hidden','','');")?;
        assert_eq!(
            one(&db, "spacebook-omm-json", 14_400_999)?["state"],
            "not_due"
        );
        for id in ["spacebook-omm-xml", "space-track-decay"] {
            assert_eq!(one(&db, id, 86_400_999)?["state"], "retry_later");
            assert_eq!(one(&db, id, 86_401_000)?["state"], "due");
        }
        let a = status(&db, 5000, &options(&["--status"])?, &Access::default())?;
        assert_eq!(a["invalid"], json!(["spacebook-eop"]));
        assert!(!a.to_string().contains("hidden"));
        Ok(())
    }
    #[test]
    fn archive_selection_before_db_or_transport() {
        for args in [
            vec!["--once"],
            vec!["--verify"],
            vec!["--once", "--only", "discos-objects,space-track-gp"],
            vec!["--verify", "--only", "discos-orbits", "--max-pages", "2"],
            vec!["--once", "--only", "discos-objects", "--max-pages", "0"],
            vec!["--once", "--only", "spacebook-satcat", "--max-pages", "1"],
            vec!["--replay", "--only", "discos-objects", "--db", "new.sqlite"],
            vec![
                "--verify",
                "--only",
                "spacebook-eop",
                "--db",
                "wrong.sqlite",
            ],
            vec!["--replay", "--only", "space-track-gp", "--db", "new.sqlite"],
            vec!["--once", "--only", "spacebook-eop,space-track-gp"],
            vec!["--once", "--only", "spacebook-satcat", "--force"],
            vec!["--replay", "--only", "spacebook-satcat"],
            vec![
                "--replay",
                "--only",
                "spacebook-satcat",
                "--db",
                "test.sqlite",
                "--day",
                "2026-02-29",
            ],
            vec!["--list", "--root", "data"],
        ] {
            assert!(options(&args).is_err())
        }
        assert!(
            options(&[
                "--once",
                "--only",
                "discos-orbits,discos-reference",
                "--max-pages",
                "2"
            ])
            .is_ok()
        );
        for f in space_track::Feed::ALL {
            for mode in ["--once", "--verify"] {
                assert!(options(&[mode, "--only", f.id()]).is_ok());
            }
        }
        assert!(options(&["--once", "--only", "spacebook-satcat,spacebook-omm-json"]).is_ok());
        assert!(
            options(&[
                "--replay",
                "--only",
                "spacebook-omm-json",
                "--db",
                "new.sqlite",
                "--day",
                "2026-02-28"
            ])
            .is_ok()
        );
    }
    #[test]
    fn missing_db_is_not_created() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("missing.sqlite");
        assert!(
            run(&[
                "--status".into(),
                "--db".into(),
                path.to_string_lossy().into_owned()
            ])
            .is_err()
        );
        assert!(!path.exists());
        Ok(())
    }
}
