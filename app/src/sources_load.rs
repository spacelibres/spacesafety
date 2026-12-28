//! Offline, bounded replay of catalogue captures. No download or ledger mutation.
use crate::{Result, diagnostics::Settings, store, utc};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};
pub(crate) mod book;
#[cfg(test)]
mod observed;
mod rows;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Discos,
    Details,
    Satcat,
}
impl Source {
    const ALL: [Self; 3] = [Self::Discos, Self::Details, Self::Satcat];
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Discos => "discos-objects",
            Self::Details => "spacebook-satcat-details",
            Self::Satcat => "space-track-satcat",
        }
    }
    fn tables(self) -> &'static [&'static str] {
        match self {
            Self::Discos => &["discos_objects"],
            Self::Details => &["object_physics", "object_launch_info", "sb_details"],
            Self::Satcat => &["space_track_satcat"],
        }
    }
    fn schema(self) -> &'static str {
        match self {
            Self::Discos => {
                include_str!("discos.sql")
                    .split_once("CREATE TABLE IF NOT EXISTS discos_fragmentation")
                    .unwrap()
                    .0
            }
            Self::Details => include_str!("sources_load/details.sql"),
            Self::Satcat => include_str!("space_track/satcat.sql"),
        }
    }
}

#[derive(Default)]
struct Options {
    sources: Vec<Source>,
    path: Option<PathBuf>,
    check: bool,
    scheduled: bool,
}
impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut o = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--check" if !o.check => o.check = true,
                "--only" if o.sources.is_empty() => {
                    for id in args.next().ok_or("missing source")?.split(',') {
                        let s = Source::ALL
                            .into_iter()
                            .find(|s| s.id() == id.trim())
                            .ok_or("unsupported archive source")?;
                        if o.sources.contains(&s) {
                            return Err("duplicate archive source".into());
                        }
                        o.sources.push(s)
                    }
                }
                "--path" if o.path.is_none() => {
                    o.path = Some(args.next().ok_or("missing capture path")?.into())
                }
                _ => return Err("sources-load [--only SOURCES] [--path FILE] [--check]".into()),
            }
        }
        if o.path.is_some() && o.sources.len() != 1 {
            return Err("--path requires exactly one --only source".into());
        }
        if o.sources.is_empty() {
            o.sources.extend(Source::ALL)
        }
        Ok(o)
    }
}
pub(crate) fn latest(dir: &Path, ext: &str) -> Result<Option<PathBuf>> {
    let mut best = None;
    let days = match fs::read_dir(dir) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    for day in days {
        let day = day?;
        if !day.file_type()?.is_dir() {
            continue;
        }
        for entry in fs::read_dir(day.path())? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_file()
                && path.extension().is_some_and(|s| s == ext)
                && best.as_ref().is_none_or(|p| path > *p)
            {
                best = Some(path)
            }
        }
    }
    Ok(best)
}

pub(crate) fn captured(path: &Path, meta: &fs::Metadata) -> Result<i64> {
    let day = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let clock = path
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.split_once('-'))
        .map(|p| p.0)
        .unwrap_or_default();
    let ms = if day.len() == 10 && clock.len() == 6 && clock.bytes().all(|c| c.is_ascii_digit()) {
        utc::timestamp(&format!(
            "{day}T{}:{}:{}Z",
            &clock[..2],
            &clock[2..4],
            &clock[4..]
        ))?
        .1
    } else {
        meta.modified()?
            .duration_since(UNIX_EPOCH)?
            .as_millis()
            .try_into()?
    };
    if ms > store::now_ms()? {
        return Err("future capture".into());
    }
    Ok(ms)
}

// Build the staging schema from the very same DDL as the live importers.
pub(crate) fn stage(db: &Connection, source: Source, path: &Path) -> Result<(i64, Value)> {
    if path.extension().is_none_or(|s| s != "json") || !fs::symlink_metadata(path)?.is_file() {
        return Err("expected a regular JSON capture".into());
    }
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    if !(1..=512 * 1024 * 1024).contains(&meta.len()) {
        return Err("invalid capture size".into());
    }
    let ms = captured(path, &meta)?;
    for table in source.tables() {
        db.execute_batch(&format!("DROP TABLE IF EXISTS temp.replay_{table}"))?;
    }
    for ddl in source.schema().split(';').map(str::trim) {
        if let Some(rest) = ddl.strip_prefix("CREATE TABLE IF NOT EXISTS ") {
            db.execute_batch(&format!("CREATE TEMP TABLE replay_{rest}"))?;
        }
    }
    let result = rows::read(db, source, &file)?;
    if meta.len() != file.metadata()?.len() || meta.modified()? != file.metadata()?.modified()? {
        return Err("capture changed during import".into());
    }
    Ok((ms, result))
}

fn publish(db: &Connection, source: Source, ms: i64, check: bool) -> Result<()> {
    if !check {
        db.execute_batch(source.schema())?;
        for table in source.tables() {
            crate::field_audit::input::extend_projection(db, table, extra_columns(table))?;
        }
    }
    publish_tables(db, source.tables(), ms, check)
}
fn extra_columns(table: &str) -> &'static [(&'static str, &'static str)] {
    match table {
        "space_track_satcat" => crate::field_audit::input::TRACK_EXTRA,
        "discos_objects" => crate::field_audit::input::DISCOS_EXTRA,
        _ => &[],
    }
}
fn publish_tables(db: &Connection, tables: &[&str], ms: i64, check: bool) -> Result<()> {
    for table in tables {
        let count: i64 = db.query_row(
            &format!("SELECT count(*) FROM temp.replay_{table}"),
            [],
            |r| r.get(0),
        )?;
        if db.table_exists(Some("main"), table)? {
            let (old,newer):(i64,bool)=db.query_row(&format!("SELECT count(*),coalesce(max(julianday(updated_at))>julianday(?1/1000.0,'unixepoch'),0) FROM main.{table}"),[ms],|r|Ok((r.get(0)?,r.get(1)?)))?;
            if newer {
                return Err("newer local snapshot".into());
            }
            if *table == "discos_objects" {
                let numbered = db.query_row(
                    "SELECT count(norad_id) FROM temp.replay_discos_objects",
                    [],
                    |r| r.get(0),
                )?;
                crate::discos::check_numbered(db, numbered)?;
            }
            if count * 10 < old * 9 {
                return Err("excessive catalogue loss".into());
            }
        }
        let stmt = db.prepare(&format!("SELECT * FROM temp.replay_{table} LIMIT 0"))?;
        let mut names = stmt.column_names();
        if check && !extra_columns(table).is_empty() && db.table_exists(Some("main"), table)? {
            let existing = db.prepare(&format!("SELECT * FROM main.{table} LIMIT 0"))?;
            let live = existing.column_names();
            names.retain(|n| {
                live.contains(n) || !extra_columns(table).iter().any(|(column, _)| column == n)
            });
        }
        let cols = names
            .strip_suffix(&["updated_at"])
            .ok_or("unexpected schema")?
            .join(",");
        let sql = format!(
            "INSERT INTO main.{table}({cols},updated_at) SELECT {cols},? FROM temp.replay_{table}"
        );
        if !check {
            db.execute(&format!("DELETE FROM main.{table}"), [])?;
            db.execute(&sql, [store::utc(db, ms)?])?;
        } else if db.table_exists(Some("main"), table)? {
            db.prepare(&sql)?;
        }
    }
    Ok(())
}

fn execute(db: &mut Connection, o: &Options, root: &Path) -> Result<Value> {
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA temp_store=FILE;PRAGMA cache_size=-4096;PRAGMA temp.cache_size=-2048")?;
    let mut report = json!({"check":o.check,"sources":{}});
    let mut staged = Vec::new();
    for &source in &o.sources {
        let id = source.id();
        let file = match &o.path {
            Some(p) => Some(p.clone()),
            None => latest(&root.join(id), "json")?,
        };
        let Some(path) = file else {
            report["sources"][id] = json!({"status":"missing"});
            continue;
        };
        if o.scheduled && current(db, source, &path)? {
            report["sources"][id] = json!({"status":"already_projected"});
            continue;
        }
        let tx = db.transaction()?;
        let (ms, mut row) = stage(&tx, source, &path).map_err(|e| format!("{id}: {e}"))?;
        tx.commit()?;
        row["captured_at"] = json!(store::utc(db, ms)?);
        row["status"] = json!(if o.check { "checked" } else { "imported" });
        report["sources"][id] = row;
        staged.push((source, ms));
    }
    if !staged.is_empty() {
        let tx = db.transaction_with_behavior(if o.check {
            TransactionBehavior::Deferred
        } else {
            TransactionBehavior::Immediate
        })?;
        for (s, ms) in staged {
            publish(&tx, s, ms, o.check).map_err(|e| format!("{}: {e}", s.id()))?
        }
        tx.commit()?;
    }
    Ok(report)
}
fn current(db: &Connection, source: Source, path: &Path) -> Result<bool> {
    let ms = captured(path, &fs::metadata(path)?)?;
    for table in source.tables() {
        if !db.table_exists(Some("main"),table)? || !db.query_row(&format!("SELECT coalesce(max(julianday(updated_at))>=julianday(?1/1000.0,'unixepoch'),0) FROM main.{table}"),[ms],|r|r.get::<_,bool>(0))?{return Ok(false)}
    }
    Ok(true)
}
pub(crate) fn scheduled(db: &mut Connection) -> Result<Value> {
    let mut opts = Options::parse(&[])?;
    opts.sources.retain(|source| *source != Source::Details);
    opts.scheduled = true;
    execute(db, &opts, Path::new("data/archive"))
}
pub(crate) fn run(args: &[String]) -> Result<Value> {
    let o = Options::parse(args)?;
    let flags = if o.check {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let mut db = Connection::open_with_flags(Settings::load()?.database(), flags)?;
    execute(&mut db, &o, Path::new("data/archive"))
}
