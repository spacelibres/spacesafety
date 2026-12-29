//! Replay local events without touching online leases or retrieving upstream payloads.
use crate::{
    Result, capture,
    diagnostics::Settings,
    discos,
    sources_load::captured,
    space_track::{self, Dataset},
    store, utc,
};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
mod observed;
mod report;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Feed {
    Cdm,
    Tip,
    Decay,
    Frag,
    Boxscore,
    Site,
    Eop,
    Weather,
}
impl Feed {
    const ALL: [Self; 8] = [
        Self::Cdm,
        Self::Tip,
        Self::Decay,
        Self::Frag,
        Self::Boxscore,
        Self::Site,
        Self::Eop,
        Self::Weather,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Cdm => "cdm",
            Self::Tip => "tip",
            Self::Decay => "decay",
            Self::Frag => "frag",
            Self::Boxscore => "boxscore",
            Self::Site => "site",
            Self::Eop => "eop",
            Self::Weather => "weather",
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::Cdm => space_track::Feed::Cdm.id(),
            Self::Tip => space_track::Feed::Tip.id(),
            Self::Decay => space_track::Feed::Decay.id(),
            Self::Frag => "discos-fragmentations",
            Self::Boxscore => space_track::Feed::Boxscore.id(),
            Self::Site => space_track::Feed::LaunchSite.id(),
            Self::Eop => "spacebook-eop",
            Self::Weather => "spacebook-spaceweather",
        }
    }
    fn dataset(self) -> Option<Dataset> {
        Some(match self {
            Self::Tip => Dataset::Tip,
            Self::Decay => Dataset::Decay,
            Self::Boxscore => Dataset::Boxscore,
            Self::Site => Dataset::LaunchSite,
            _ => return None,
        })
    }
    fn schema(self) -> (&'static str, &'static str) {
        match self {
            Self::Cdm => (
                "space_track_cdm_public",
                include_str!("space_track/cdm.sql"),
            ),
            Self::Frag => ("discos_fragmentation", include_str!("discos.sql")),
            Self::Eop => ("earth_orientation", include_str!("environment.sql")),
            Self::Weather => ("space_weather", include_str!("environment.sql")),
            _ => {
                let (schema, table, _) = self.dataset().expect("reference dataset").metadata();
                (table, schema)
            }
        }
    }
    fn table(self) -> &'static str {
        self.schema().0
    }
    fn ddl(self) -> Result<&'static str> {
        let (table, schema) = self.schema();
        let prefix = format!("CREATE TABLE IF NOT EXISTS {table} (");
        schema
            .split(';')
            .map(str::trim)
            .find(|s| s.starts_with(&prefix))
            .ok_or("missing event schema".into())
    }
    fn kvn(self) -> bool {
        matches!(self, Self::Eop | Self::Weather)
    }
}

#[derive(Default)]
struct Options {
    db: Option<PathBuf>,
    root: Option<PathBuf>,
    date: Option<String>,
    only: Option<Feed>,
    check: bool,
    report: bool,
    audit: bool,
}
pub(crate) fn validate_observed(file: impl std::io::Read, eop: bool) -> Result<usize> {
    observed::scan(file, if eop { Feed::Eop } else { Feed::Weather }, None)
}

fn valid_day(s: &str) -> bool {
    s.len() == 10 && utc::timestamp(&format!("{s}T00:00:00Z")).is_ok()
}
impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        const USAGE: &str = "ingest-events [--db FILE] [--archive-root DIR] [--only FEED] [--date YYYY-MM-DD] [--check | --report | --audit]";
        let mut o = Self::default();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--check" if !o.check => o.check = true,
                "--report" if !o.report => o.report = true,
                "--audit" if !o.audit => o.audit = true,
                "--db" if o.db.is_none() => o.db = Some(it.next().ok_or("missing db")?.into()),
                "--archive-root" if o.root.is_none() => {
                    o.root = Some(it.next().ok_or("missing archive root")?.into())
                }
                "--date" if o.date.is_none() => {
                    o.date = Some(
                        it.next()
                            .filter(|s| valid_day(s))
                            .ok_or("invalid archive date")?
                            .clone(),
                    )
                }
                "--only" if o.only.is_none() => {
                    let key = it.next().ok_or("missing feed")?;
                    o.only = Some(
                        Feed::ALL
                            .into_iter()
                            .find(|s| s.name() == key)
                            .ok_or("unknown event feed")?,
                    );
                }
                _ => return Err(USAGE.into()),
            }
        }
        if o.audit {
            if o.check || o.report || o.date.is_some() || o.only.is_some() {
                return Err("audit covers all stored feeds".into());
            }
            o.report = true;
        } else if o.report && (o.check || o.root.is_some() || o.date.is_some()) {
            return Err("invalid report options".into());
        }
        Ok(o)
    }
    fn selected(&self) -> impl Iterator<Item = Feed> + '_ {
        Feed::ALL
            .into_iter()
            .filter(|s| self.only.is_none_or(|v| *s == v))
    }
    fn latest(&self, feed: Feed) -> Result<Option<PathBuf>> {
        let dir = self
            .root
            .as_deref()
            .unwrap_or(Path::new("data/archive"))
            .join(feed.id());
        if !dir.try_exists()? {
            return Ok(None);
        }
        let ext = if feed.kvn() { "kvn" } else { "json" };
        let mut newest = None;
        for day in fs::read_dir(dir)? {
            let day = day?;
            let label = day.file_name();
            let Some(name) = label.to_str() else { continue };
            if !day.file_type()?.is_dir()
                || !valid_day(name)
                || self.date.as_ref().is_some_and(|d| d != name)
            {
                continue;
            }
            for entry in fs::read_dir(day.path())? {
                let entry = entry?;
                let path = entry.path();
                if entry.file_type()?.is_file()
                    && path.extension().is_some_and(|x| x == ext)
                    && newest.as_ref().is_none_or(|p| path > *p)
                {
                    newest = Some(path)
                }
            }
        }
        Ok(newest)
    }
}
fn prepare_stage(db: &Connection, feed: Feed) -> Result<String> {
    let body = feed.ddl()?.split_once('(').ok_or("invalid schema")?.1;
    db.execute_batch(&format!(
        "DROP TABLE IF EXISTS temp.st_stage; CREATE TEMP TABLE st_stage({body}"
    ))?;
    let count = db
        .prepare("SELECT * FROM temp.st_stage LIMIT 0")?
        .column_count();
    let insert = format!(
        "INSERT INTO temp.st_stage VALUES({}?)",
        "?,".repeat(count - 1)
    );
    Ok(insert)
}
fn stage(db: &Connection, feed: Feed, path: &Path) -> Result<(i64, i64)> {
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || !(1..=512 * 1024 * 1024).contains(&meta.len()) {
        return Err("invalid capture size".into());
    }
    // Older exports use arbitrary names. The containing archive day is more
    // trustworthy than the modification time of a recently copied capture.
    let ms = if path
        .file_name()
        .and_then(|p| p.to_str())
        .and_then(|s| s.split_once('-'))
        .is_some_and(|(t, _)| t.len() == 6 && t.bytes().all(|b| b.is_ascii_digit()))
    {
        captured(path, &meta)?
    } else {
        let day = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|p| p.to_str())
            .ok_or("missing archive date")?;
        let at = utc::timestamp(&format!("{day}T00:00:00Z"))?.1;
        if at > store::now_ms()? {
            return Err("future capture".into());
        }
        at
    };
    let insert = prepare_stage(db, feed)?;
    let dataset = feed.dataset();
    {
        let mut stmt = db.prepare(dataset.map(Dataset::insert_sql).unwrap_or(&insert))?;
        if feed.kvn() {
            observed::read(&file, feed, &mut stmt)?
        } else {
            capture::read(&file, capture::Shape::Either, |row| match feed {
                Feed::Cdm => space_track::archive_cdm(row, &mut stmt),
                Feed::Frag => discos::archive_fragment(row, &mut stmt),
                _ => dataset.ok_or("invalid feed")?.archive_row(row, &mut stmt),
            })?
        }
    }
    let rows = db.query_row("SELECT count(*) FROM temp.st_stage", [], |r| {
        r.get::<_, i64>(0)
    })?;
    if rows == 0
        || meta.len() != file.metadata()?.len()
        || meta.modified()? != file.metadata()?.modified()?
    {
        return Err("empty or changed capture".into());
    }
    let table = feed.table();
    db.execute_batch(&format!("DROP TABLE IF EXISTS temp.replay_{table};ALTER TABLE temp.st_stage RENAME TO replay_{table}"))?;
    Ok((ms, rows))
}

// Run inside the fetch transaction. Never promote the prediction block.
pub(crate) fn merge_observed(
    db: &rusqlite::Transaction,
    eop: bool,
    bytes: &[u8],
    ms: i64,
) -> Result<usize> {
    let feed = if eop { Feed::Eop } else { Feed::Weather };
    let insert = prepare_stage(db, feed)?;
    let count = observed::scan(bytes, feed, Some(&mut db.prepare(&insert)?))?;
    let table = feed.table();
    db.execute_batch(&format!("DROP TABLE IF EXISTS temp.replay_{table};ALTER TABLE temp.st_stage RENAME TO replay_{table}"))?;
    publish(db, feed, ms, false)?;
    db.execute_batch(&format!("DROP TABLE temp.replay_{table}"))?;
    Ok(count)
}

fn publish(db: &Connection, feed: Feed, ms: i64, check: bool) -> Result<Value> {
    let (table, schema) = feed.schema();
    let protected=(feed.kvn() && db.table_exists(Some("main"),"environment_snapshot")? &&
        db.query_row("SELECT EXISTS(SELECT 1 FROM environment_snapshot WHERE source=?)",[if feed==Feed::Eop{store::Feed::Orientation}else{store::Feed::Weather}.label()],|r|r.get::<_,bool>(0))?)
        || (db.table_exists(Some("main"),"data_sources")? && db.query_row("SELECT EXISTS(SELECT 1 FROM data_sources WHERE id=? AND julianday(last_success_at)>=julianday(?/1000.0,'unixepoch'))",params![feed.id(),ms],|r|r.get::<_,bool>(0))?)
        || (db.table_exists(Some("main"),"event_archive_clock")? && db.query_row("SELECT EXISTS(SELECT 1 FROM event_archive_clock WHERE source=? AND captured_ms>?)",params![feed.id(),ms],|r|r.get::<_,bool>(0))?);
    if !check {
        db.execute_batch(feed.ddl()?)?;
        for index in schema
            .split(';')
            .map(str::trim)
            .filter(|s| s.starts_with("CREATE INDEX") && s.contains(&format!(" ON {table}(")))
        {
            db.execute_batch(index)?
        }
    }
    let mut info = db.prepare(&format!("PRAGMA temp.table_info(replay_{table})"))?;
    let columns = info
        .query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(5)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let names = columns
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(",");
    let update = columns
        .iter()
        .filter(|(_, pk)| *pk == 0)
        .map(|(k, _)| format!("{k}=excluded.{k}"))
        .collect::<Vec<_>>()
        .join(",");
    let guard = if feed == Feed::Decay {
        " WHERE (space_track_decay.msg_type IS NOT 'Historical' OR excluded.msg_type='Historical') AND (space_track_decay.decay_epoch='' OR excluded.decay_epoch<>'' OR excluded.msg_type IS NOT space_track_decay.msg_type)"
    } else {
        ""
    };
    let conflict = if protected {
        "NOTHING".to_string()
    } else {
        format!("UPDATE SET {update}{guard}")
    };
    let sql = format!(
        "INSERT INTO main.{table}({names}) SELECT {names} FROM temp.replay_{table} WHERE true ON CONFLICT DO {conflict}"
    );
    if !check {
        db.execute(&sql, [])?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS event_archive_clock(source TEXT PRIMARY KEY,captured_ms INTEGER NOT NULL) WITHOUT ROWID")?;
        db.execute("INSERT INTO event_archive_clock VALUES(?,?) ON CONFLICT(source) DO UPDATE SET captured_ms=max(captured_ms,excluded.captured_ms)",params![feed.id(),ms])?;
    } else if db.table_exists(Some("main"), table)? {
        db.prepare(&sql)?;
    }
    Ok(json!(if protected { "fill_gaps" } else { "merge" }))
}

fn execute(db: &mut Connection, o: &Options, wide: Option<&Path>) -> Result<Value> {
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA temp_store=FILE;PRAGMA cache_size=-4096;PRAGMA temp.cache_size=-2048")?;
    let mut result =
        json!({"mode":if o.report{"report"}else if o.check{"check"}else{"apply"},"feeds":{}});
    let mut staged = vec![];
    if !o.report {
        for feed in o.selected() {
            let Some(path) = o.latest(feed)? else {
                result["feeds"][feed.name()] = json!({"status":"missing"});
                continue;
            };
            let tx = db.transaction()?;
            let (ms, count) =
                stage(&tx, feed, &path).map_err(|e| format!("{}: {e}", feed.name()))?;
            tx.commit()?;
            staged.push((feed, ms));
            result["feeds"][feed.name()] = json!({"status":if o.check{"checked"}else{"imported"},"rows":count,"captured_at":store::utc(db,ms)?});
        }
    }
    if o.selected()
        .any(|f| matches!(f, Feed::Cdm | Feed::Tip | Feed::Decay))
    {
        report::catalogues(db, wide)?;
    }
    let tx = db.transaction_with_behavior(if staged.is_empty() || o.check {
        TransactionBehavior::Deferred
    } else {
        TransactionBehavior::Immediate
    })?;
    for &(feed, ms) in &staged {
        result["feeds"][feed.name()]["policy"] = publish(&tx, feed, ms, o.check)?;
    }
    for feed in o.selected() {
        let incoming = o.check && staged.iter().any(|(f, _)| *f == feed);
        result["feeds"][feed.name()]["summary"] = report::summary(&tx, feed, incoming)?;
    }
    tx.commit()?;
    if o.audit {
        result["mode"] = json!("audit");
        result["audit"] = report::audit(db, o, &result["feeds"])?;
    }
    Ok(result)
}
pub(crate) fn run(args: &[String]) -> Result<Value> {
    let o = Options::parse(args)?;
    let settings = Settings::load()?;
    let path = o.db.clone().unwrap_or_else(|| settings.database());
    let wide = std::env::var_os("SPACE_SAFETY_WIDE_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| "data/catalogue-wide.sqlite".into());
    if !path.try_exists()? && !o.report {
        if o.check {
            return execute(&mut Connection::open_in_memory()?, &o, Some(&wide));
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let temp = tempfile::NamedTempFile::new_in(parent)?;
        let mut db = Connection::open(temp.path())?;
        let result = execute(&mut db, &o, Some(&wide))?;
        drop(db);
        if o.selected()
            .any(|feed| result["feeds"][feed.name()]["status"] == "imported")
        {
            temp.persist_noclobber(path)?;
        }
        return Ok(result);
    }
    let flags = if o.check || o.report {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let mut db = Connection::open_with_flags(path, flags)?;
    execute(&mut db, &o, Some(&wide))
}
