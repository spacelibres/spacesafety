//! DISCOS v2. A checkpoint contains projected records and a page cursor, never HTTP bodies.
use crate::{
    Result,
    diagnostics::Settings,
    schedule::Endpoint,
    store, sync,
    transport::{Client, Validators},
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime};
pub(crate) mod archive;
mod progress;
mod projection;
use progress::{Claim, Job};
pub(crate) use projection::{archive_fragment, check_numbered, nonnegative_integer, object_number};
#[cfg(test)]
mod tests;
pub(crate) const KEY: &str = "SPACE_SAFETY_DISCOS_TOKEN";
const MAX_PAGE: u32 = 200_000;
const TTL: i64 = 120_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Group {
    Objects,
    Launches,
    Fragmentations,
    Vehicles,
    Reference,
    Orbits,
}
impl Group {
    pub const ALL: [Self; 6] = [
        Self::Fragmentations,
        Self::Launches,
        Self::Vehicles,
        Self::Reference,
        Self::Objects,
        Self::Orbits,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Objects => "objects",
            Self::Launches => "launches",
            Self::Fragmentations => "fragmentations",
            Self::Vehicles => "launch-vehicles",
            Self::Reference => "reference",
            Self::Orbits => "orbits",
        }
    }
    pub fn id(self) -> String {
        format!("discos-{}", self.name())
    }
    fn paths(self) -> &'static [&'static str] {
        match self {
            Self::Objects => &["objects"],
            Self::Launches => &["launches"],
            Self::Fragmentations => &["fragmentations"],
            Self::Vehicles => &["launch-vehicles"],
            Self::Reference => &[
                "object-classes",
                "launch-sites",
                "tags",
                "fragmentation-event-types",
                "constellations/families",
                "launch-vehicles/families",
                "inhabitable-spacecraft",
            ],
            Self::Orbits => &["destination-orbits", "initial-orbits"],
        }
    }
}
pub(crate) enum Reply {
    Page(Vec<u8>, i64),
    Denied,
    Limited(i64),
}
pub(crate) fn retry_ms(header: Option<&str>) -> i64 {
    let seconds = header
        .and_then(|v| {
            v.trim().parse::<u64>().ok().or_else(|| {
                httpdate::parse_http_date(v)
                    .ok()?
                    .duration_since(SystemTime::now())
                    .ok()
                    .map(|d| d.as_secs() + 1)
            })
        })
        .unwrap_or(300);
    i64::try_from(seconds.max(60))
        .unwrap_or(i64::MAX)
        .saturating_mul(1000)
}
pub(crate) fn deadlines(db: &Connection, group: Group) -> Result<(i64, i64)> {
    let busy = if db.table_exists(None, "discos_work")? {
        db.query_row(
            "SELECT expires FROM discos_work WHERE source=?",
            [group.id()],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0)
    } else {
        0
    };
    let after = if db.table_exists(None, "discos_pause")? {
        db.query_row("SELECT until_ms FROM discos_pause WHERE id=1", [], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or(0)
    } else {
        0
    };
    Ok((busy, after))
}
fn crawl(
    db: &mut Connection,
    group: Group,
    budget: u32,
    get: impl FnMut(&'static str, u32) -> Result<Reply>,
) -> Result<Value> {
    crawl_mode(db, group, budget, None, get)
}
fn crawl_mode(
    db: &mut Connection,
    group: Group,
    budget: u32,
    root: Option<&std::path::Path>,
    mut get: impl FnMut(&'static str, u32) -> Result<Reply>,
) -> Result<Value> {
    db.execute_batch(include_str!("ledger.sql"))?;
    db.execute_batch(include_str!("discos/work.sql"))?;
    let mut job = match Job::claim(db, group, root)? {
        Claim::Skip(status) => return Ok(json!({"status":status,"wire_bytes":0})),
        Claim::Work(job) => job,
    };
    for n in 1..=budget {
        let resource = job.resource()?;
        let page = job.cursor.page;
        if deadlines(db, group)?.1 > store::now_ms()? {
            return job.fail(db, "throttled", false, 0);
        }
        match get(resource, page) {
            Ok(Reply::Page(body, bytes)) => match job.accept(db, &body, bytes, n == budget) {
                Ok(Some(report)) => return Ok(report),
                Ok(None) => {}
                Err(_) => return job.fail(db, "invalid_or_incomplete_page", true, 0),
            },
            Ok(Reply::Denied) => return job.fail(db, "authorization_failed", false, 3600000),
            Ok(Reply::Limited(delay)) => return job.fail(db, "rate_limited", false, delay),
            Err(_) => return job.fail(db, "request_failed", false, 0),
        }
    }
    Err("empty page budget".into())
}
pub(crate) fn poll(db: &mut Connection, group: Group, key: &str, budget: u32) -> Result<Value> {
    if key.trim().is_empty() || budget == 0 {
        return Err("missing DISCOS credential or page budget".into());
    }
    let client = Client::with_timeout(Duration::from_secs(60));
    crawl(db, group, budget, |resource, page| {
        client.discos(resource, page, key)
    })
}
#[derive(Default)]
struct Options {
    vault: bool,
    only: Option<Group>,
    budget: Option<u32>,
}
impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut o = Self::default();
        let mut args = args.iter();
        while let Some(option) = args.next() {
            if option == "--windows-vault" && !o.vault {
                o.vault = true;
                continue;
            }
            let arg = args.next().ok_or("missing option value")?;
            match option.as_str() {
                "--only" if o.only.is_none() => {
                    o.only = Some(
                        Group::ALL
                            .into_iter()
                            .find(|g| arg == g.name() || *arg == g.id())
                            .ok_or("invalid DISCOS group")?,
                    )
                }
                "--max-pages" if o.budget.is_none() => {
                    let n = arg.parse::<u32>()?;
                    if n == 0 {
                        return Err("positive page budget required".into());
                    }
                    o.budget = Some(n)
                }
                _ => {
                    return Err(
                        "expected sync-discos [--windows-vault] [--only GROUP] [--max-pages N]"
                            .into(),
                    );
                }
            }
        }
        Ok(o)
    }
}
pub fn run(args: &[String]) -> Result<()> {
    let options = Options::parse(args)?;
    let mut settings = Settings::load()?;
    if options.vault {
        crate::schedule::catalogue::load_discos(&mut settings)?;
    }
    let key = settings
        .get(KEY)
        .filter(|k| !k.trim().is_empty())
        .ok_or("missing SPACE_SAFETY_DISCOS_TOKEN")?;
    if [
        "SPACE_SAFETY_DB",
        "SPACE_SAFETY_DATA_DIR",
        "SPACE_SAFETY_BASE_DB",
    ]
    .iter()
    .all(|k| settings.get(k).is_none())
    {
        return Err("set an explicit database for DISCOS".into());
    }
    let mut db = Connection::open_with_flags(
        settings.database(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA cache_size=-4096;")?;
    let mut failed = false;
    let mut result = json!({});
    for group in Group::ALL
        .into_iter()
        .filter(|g| options.only.is_none_or(|only| only == *g))
    {
        let r = poll(&mut db, group, &key, options.budget.unwrap_or(u32::MAX))
            .unwrap_or_else(|_| json!({"status":"local_error"}));
        if !matches!(
            r["status"].as_str(),
            Some("ok" | "partial" | "running" | "disabled" | "not_due")
        ) {
            failed = true;
        }
        result[group.id()] = r;
    }
    println!("{}", serde_json::to_string_pretty(&result)?);
    if failed {
        return Err("DISCOS sync incomplete".into());
    }
    Ok(())
}
