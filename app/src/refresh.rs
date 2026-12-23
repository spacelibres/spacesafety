//! Archive-backed jobs are opt-in and separate from normal projection-only polling.
use crate::{
    Result,
    diagnostics::{self, Settings},
    keeptrack::{self, Group},
    public::Source,
    schedule::{Endpoint, download::sweep},
    store,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
mod jobs;
pub(crate) mod keepalive;

fn aligned(db: &Connection, wide: &Path) -> Result<Option<bool>> {
    if !wide.try_exists()? {
        return Ok(None);
    }
    let w = diagnostics::open(wide)?;
    if !w.table_exists(None, "catalogue_wide")?
        || !db.table_exists(None, "object_classification")?
    {
        return Ok(Some(false));
    }
    let sql = |table: &str| format!("SELECT norad_id FROM {table} ORDER BY norad_id");
    let mut a = db.prepare(&sql("object_classification"))?;
    let mut b = w.prepare(&sql("catalogue_wide"))?;
    let mut left = a.query([])?;
    let mut right = b.query([])?;
    let mut found = false;
    loop {
        match (left.next()?, right.next()?) {
            (Some(l), Some(r)) if l.get::<_, i64>(0)? == r.get::<_, i64>(0)? => found = true,
            (None, None) => return Ok(Some(found)),
            _ => return Ok(Some(false)),
        }
    }
}
#[cfg(test)]
mod tests;

#[derive(Default)]
struct Mode {
    daily: bool,
    preview: bool,
    force: bool,
    watch: bool,
    projected: bool,
}
impl Mode {
    fn parse(daily: bool, args: &[String]) -> Result<Self> {
        let mut o = Self {
            daily,
            ..Default::default()
        };
        let (mut once, mut status) = (false, false);
        for arg in args {
            match arg.as_str() {
                "--projected" if !o.projected => o.projected = true,
                "--dry-run" if !o.preview => o.preview = true,
                "--status" if !status && !daily => status = true,
                "--once" if !once && !daily => once = true,
                "--loop" if !o.watch && !daily => o.watch = true,
                "--force" if daily && !o.force => o.force = true,
                _ => return Err("invalid archive refresh option".into()),
            }
        }
        if (status && (once || o.watch || o.preview)) || (o.watch && (o.preview || once)) {
            return Err("conflicting refresh modes".into());
        }
        o.preview |= status;
        Ok(o)
    }
}

fn counts(db: &Connection, wide: &Path) -> Result<Value> {
    let mut out = json!({});
    for name in [
        "space_track_satcat",
        "satcat",
        "discos_objects",
        "sb_reference",
        "sb_status",
        "sb_details",
        "object_physics",
        "object_launch_info",
        "keeptrack_object",
        "space_track_cdm_public",
        "space_track_tip",
        "space_track_decay",
        "discos_fragmentation",
        "space_weather",
        "earth_orientation",
        "object_classification",
    ] {
        out[name] = if db.table_exists(None, name)? {
            json!(
                db.query_row(&format!("SELECT count(*) FROM {name}"), [], |r| r
                    .get::<_, i64>(0))?
            )
        } else {
            Value::Null
        };
    }
    out["catalogue_wide"] = Value::Null;
    if wide.try_exists()? {
        let w = diagnostics::open(wide)?;
        if w.table_exists(None, "catalogue_wide")? {
            out["catalogue_wide"] =
                json!(w.query_row("SELECT count(*) FROM catalogue_wide", [], |r| {
                    r.get::<_, i64>(0)
                })?);
        }
    }
    Ok(out)
}

fn shrank(before: &Value, after: &Value) -> Vec<String> {
    before
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, v)| {
            v.as_u64()
                .is_some_and(|n| n > after[*k].as_u64().unwrap_or(0))
        })
        .map(|(k, _)| k.clone())
        .collect()
}

fn preview(settings: &Settings, o: &Mode) -> Result<Value> {
    let path = settings.database();
    let db = diagnostics::open(&path)?;
    let downloads = sweep::scheduled(&path, o.force, true)?;
    let mut sources = json!({});
    let has_key = settings
        .get(keeptrack::KEY)
        .is_some_and(|s| !s.trim().is_empty());
    for ep in std::iter::once(Group::Catalogue)
        .chain(Group::FEEDS)
        .map(Endpoint::KeepTrack)
        .chain([Endpoint::Public(Source::Socrates)])
    {
        let mut row = ep.plan(&db, store::now_ms()?)?.row(&db)?;
        if matches!(ep, Endpoint::KeepTrack(_)) && !has_key {
            row["sync_block"] = json!("credentials_missing")
        }
        sources[ep.id()] = row;
    }
    Ok(
        json!({"read_only":true,"daily":o.daily,"projected":o.projected,"force":o.force,"archive":downloads,"additional":sources,"counts":counts(&db,&crate::wide_build::path())?,"pending":jobs::plan(&db,o.force)?,"order":if o.daily{&jobs::ORDER[..jobs::DAILY]}else{&jobs::ORDER[..]}}),
    )
}

fn extra(db: &mut Connection, settings: &Settings) -> Value {
    let mut rows = json!({});
    let mut failed = false;
    let key = settings
        .get(keeptrack::KEY)
        .filter(|s| !s.trim().is_empty());
    for group in std::iter::once(Group::Catalogue).chain(Group::FEEDS) {
        let Some(key) = key.as_deref() else {
            rows[group.id()] = json!({"status":"credentials_missing"});
            continue;
        };
        let r =
            keeptrack::poll(db, group, key, None).unwrap_or_else(|_| json!({"status":"failed"}));
        failed |= matches!(r["status"].as_str(), Some("failed" | "retry_later"));
        rows[group.id()] = r;
    }
    let r = keeptrack::socrates(db, None).unwrap_or_else(|_| json!({"status":"failed"}));
    failed |= matches!(r["status"].as_str(), Some("failed" | "retry_later"));
    rows["socrates"] = r;
    json!({"rows":rows,"failed":failed,"configured_keeptrack":key.is_some()})
}

fn execute(step: &str, settings: &Settings, projected: bool) -> Result<Value> {
    if settings.database() != Settings::load()?.database() {
        return Err("database configuration changed".into());
    }
    match step {
        "load" => crate::sources_load::scheduled(&mut writer(settings)?),
        "book" => {
            crate::sources_load::book::scheduled(&mut writer(settings)?, Path::new("data/archive"))
        }
        "wide" if projected => crate::wide_build::run(&["--projected".into()]),
        "wide" => crate::wide_build::run(&[]),
        "classify" => crate::classify::run(&["--wide".into(), "--apply".into()]),
        "events" => crate::event_import::run(&[]),
        "tle" => crate::space_track::ingest::scheduled(settings),
        "master" => crate::master::run(&["--skip-orbits".into()]),
        _ => Err("unknown refresh step".into()),
    }
}
/// Advance only the Spacebook consumer. Persist derived jobs for the full
/// scheduler without consuming other feeds or executing the derived jobs.
pub(crate) fn catalogue_book(settings: &Settings, live: bool) -> Result<Value> {
    if !live {
        let db = diagnostics::open(&settings.database())?;
        return Ok(json!({"pending":jobs::plan(&db,false)?.contains("book")}));
    }
    let mut db = writer(settings)?;
    let todo = jobs::record_scope(&mut db, false, true)?;
    if !todo.contains("book") {
        return Ok(json!({"pending":false,"failed":false,"state":"unchanged"}));
    }
    let report = jobs::process(&db, false, &jobs::Jobs::from(["book".into()]), |s| {
        execute(s, settings, false)
    })?;
    Ok(json!({"pending":report["failed"],"failed":report["failed"],"step":report["steps"]["book"]}))
}
fn writer(settings: &Settings) -> Result<Connection> {
    let db = Connection::open_with_flags(settings.database(), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA cache_size=-4096;")?;
    Ok(db)
}

fn cycle(settings: &Settings, o: &Mode) -> Result<Value> {
    let wide = crate::wide_build::path();
    let mut db = writer(settings)?;
    let before = counts(&db, &wide)?;
    let downloads = sweep::scheduled(&settings.database(), o.force, false)?;
    let additional = extra(&mut db, settings);
    let pending = jobs::record(&mut db, o.force)?;
    let pipeline = jobs::process(&db, o.daily, &pending, |step| {
        execute(step, settings, o.projected)
    })?;
    let after = counts(&db, &wide)?;
    let alignment = aligned(&db, &wide)?;
    let failed = alignment == Some(false)
        || downloads["failed"] == true
        || additional["failed"] == true
        || pipeline["failed"] == true;
    Ok(
        json!({"daily":o.daily,"projected":o.projected,"archive":downloads,"additional":additional,"pipeline":pipeline,"aligned":alignment,"failed":failed,"before":before,"after":after,"shrank":shrank(&before,&after)}),
    )
}
pub(crate) fn run(daily: bool, args: &[String]) -> Result<()> {
    let o = Mode::parse(daily, args)?;
    let settings = Settings::load()?;
    if o.preview {
        println!("{}", preview(&settings, &o)?);
        return Ok(());
    }
    let path = settings.database();
    let delay = if o.watch {
        let mins = settings
            .get("SPACE_SAFETY_SCHEDULE_INTERVAL_MINUTES")
            .unwrap_or_else(|| "10".into())
            .parse::<u64>()?;
        Duration::from_secs(
            mins.checked_mul(60)
                .filter(|n| *n > 0)
                .ok_or("invalid schedule interval")?,
        )
    } else {
        Duration::ZERO
    };
    let _lease = sweep::acquire(&path, Path::new("data/archive"))?;
    let _watch = if o.watch {
        Some(sweep::lock(Path::new(keepalive::LOCK))?)
    } else {
        None
    };
    let exe = std::env::current_exe()?;
    let started = exe.metadata()?.modified()?;
    loop {
        if o.watch && exe.metadata()?.modified()? != started {
            return Ok(());
        }
        if Settings::load()?.database() != path {
            return Err("database configuration changed".into());
        }
        let report = cycle(&settings, &o)
            .unwrap_or_else(|_| json!({"failed":true,"reason":"local_refresh_failure"}));
        println!("{report}");
        if !o.watch {
            return if report["failed"] == true {
                Err("archive refresh incomplete".into())
            } else {
                Ok(())
            };
        }
        std::thread::sleep(delay);
    }
}
