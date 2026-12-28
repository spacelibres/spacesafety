//! Stream /v4/sats into SQLite TEMP, then atomically replace the current projection.
use super::{Claim, Group, KEY, Lease, database, export};
use crate::{
    Result,
    diagnostics::Settings,
    store,
    transport::{Client, Response},
};
use record::Record;
use rusqlite::{Connection, Transaction};
use serde_json::{Value, json};
use stage::Snapshot;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
mod audit;
mod record;
mod stage;
#[cfg(test)]
mod tests;
const MIN_NUMBERED: i64 = 10_000;

fn replace(tx: &Transaction, at: &str, snapshot: &Snapshot) -> Result<usize> {
    if snapshot.numbered < MIN_NUMBERED {
        return Err("too few numbered objects".into());
    }
    if tx.table_exists(None, "keeptrack_object")? {
        let previous: i64 = tx.query_row(
            "SELECT count(DISTINCT norad_id) FROM keeptrack_object WHERE norad_id>0",
            [],
            |r| r.get(0),
        )?;
        if snapshot.numbered * 10 < previous * 9 {
            return Err("catalogue shrank".into());
        }
        let current:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('keeptrack_object') WHERE name='cospar_id')",[],|r|r.get(0))?;
        if current {
            tx.execute("DELETE FROM keeptrack_object", [])?;
        } else {
            // The original schema keyed only on NORAD. Upgrade only inside the replacement transaction.
            tx.execute_batch("DROP TABLE keeptrack_object")?;
        }
    }
    tx.execute_batch(include_str!("catalogue.sql"))?;
    crate::field_audit::input::extend_projection(
        tx,
        "keeptrack_object",
        &[
            ("mass_raw", "TEXT"),
            ("adcs", "TEXT"),
            ("equipment", "TEXT"),
            ("launch_pad", "TEXT"),
            ("mission", "TEXT"),
            ("payload", "TEXT"),
            ("stable_date", "TEXT"),
            ("status", "TEXT"),
            ("transmitter_frequencies", "TEXT"),
            ("vmag", "REAL"),
        ],
    )?;
    let count = stage::publish(tx, at)?;
    let pending = stage::publish_pending(tx, at)?;
    if snapshot.report["missing_id"] != pending {
        return Err("incomplete pending projection".into());
    }
    if i64::try_from(count)? != snapshot.count {
        return Err("incomplete write".into());
    }
    Ok(count)
}
fn archive(db: &Connection, dir: &Path) -> Result<()> {
    export::write(db, dir, "keeptrack", |writer| {
        writer.write_all(b"[")?;
        let mut q = db.prepare("SELECT item FROM temp.kt_stage ORDER BY rowid")?;
        let mut rows = q.query([])?;
        let mut first = true;
        while let Some(row) = rows.next()? {
            if !first {
                writer.write_all(b",")?
            }
            first = false;
            writer.write_all(row.get_ref(0)?.as_str()?.as_bytes())?;
        }
        writer.write_all(b"]")?;
        Ok(())
    })
}
fn prepare(db: &Connection) -> Result<()> {
    db.execute_batch(
        "PRAGMA temp_store=FILE; PRAGMA temp.cache_size=-2048; PRAGMA cache_size=-4096;",
    )?;
    Ok(())
}
fn refresh(
    db: &mut Connection,
    dir: Option<&Path>,
    fetch: impl FnOnce(&mut Connection) -> Result<Response<Snapshot>>,
) -> Result<Value> {
    db.execute_batch(include_str!("../ledger.sql"))?;
    let lease = match Lease::claim(db, Group::Catalogue)? {
        Claim::Skip(status) => return Ok(json!({"status":status,"wire_bytes":0})),
        Claim::Start(l) => l,
    };
    let result = match prepare(db).and_then(|_| fetch(db)) {
        Ok(Response {
            body: Some(snapshot),
            bytes,
            ..
        }) => {
            match lease.publish(db, bytes, &snapshot.digest, |tx, at| {
                let written = replace(tx, at, &snapshot)?;
                crate::field_audit::input::Input::keeptrack(&snapshot.report)?.save(
                    tx,
                    crate::field_audit::input::KEEP,
                    at,
                    written,
                )?;
                Ok(written)
            }) {
                Ok(mut report) => {
                    report["catalogue"] = snapshot.report;
                    if let Some(dir) = dir {
                        report["archive"] = json!(archive(db, dir).is_ok());
                    }
                    Ok(report)
                }
                Err(_) => lease.fail(db, "snapshot_rejected"),
            }
        }
        Err(e) if e.is::<stage::Duplicate>() => lease.fail(db, "duplicate_identity_conflict"),
        Err(e) => lease.fail(db, crate::transport::failure(e.as_ref())),
        Ok(_) => lease.fail(db, "invalid_response"),
    };
    db.execute_batch("DROP TABLE IF EXISTS temp.kt_stage; DROP TABLE IF EXISTS temp.kt_unlinked")?;
    result
}
fn download(db: &mut Connection, key: &str, archive: bool) -> Result<Response<Snapshot>> {
    Client::with_timeout(Duration::from_secs(180))
        .keeptrack_catalogue(key, |r| Snapshot::read(db, r, archive))
}
pub(super) fn poll(db: &mut Connection, key: &str, dir: Option<&Path>) -> Result<Value> {
    refresh(db, dir, |db| download(db, key, dir.is_some()))
}
#[derive(Default)]
struct Options {
    db: Option<PathBuf>,
    dir: Option<PathBuf>,
    preview: bool,
    legacy: bool,
    object: Option<u32>,
    input: Option<PathBuf>,
}
impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut o = Self::default();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let mut value = || {
                it.next()
                    .filter(|v| !v.is_empty() && !v.starts_with("--"))
                    .ok_or("missing argument")
            };
            match arg.as_str() {
                "--dry-run" if !o.preview => o.preview = true,
                "--legacy-day" if !o.legacy => o.legacy = true,
                "--db" if o.db.is_none() => o.db = Some(value()?.into()),
                "--archive-dir" if o.dir.is_none() => o.dir = Some(value()?.into()),
                "--input" if o.input.is_none() => o.input = Some(value()?.into()),
                "--norad" if o.object.is_none() => {
                    let id = value()?.parse::<u32>()?;
                    if id == 0 {
                        return Err("expected positive NORAD".into());
                    }
                    o.object = Some(id)
                }
                _ => return Err("invalid catalogue option".into()),
            }
        }
        if o.input.is_some() && (!o.preview || o.object.is_some()) {
            return Err("local input requires --dry-run and no object id".into());
        }
        if o.object.is_some() && o.dir.is_some() {
            return Err("single lookup cannot archive".into());
        }
        Ok(o)
    }
}
fn preview(input: Option<&Path>, key: Option<&str>) -> Result<Value> {
    let mut db = Connection::open_in_memory()?;
    prepare(&db)?;
    let snapshot = if let Some(path) = input {
        let mut file = fs::File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() > 64 * 1024 * 1024 {
            return Err("invalid preview input".into());
        }
        Snapshot::read(&mut db, &mut file, false).map_err(|e| {
            if e.is::<stage::Duplicate>() {
                "duplicate_identity_conflict"
            } else {
                "invalid catalogue"
            }
        })?
    } else {
        download(&mut db, key.ok_or("missing KeepTrack key")?, false)
            .map_err(|e| {
                if e.is::<stage::Duplicate>() {
                    "duplicate_identity_conflict"
                } else {
                    "catalogue request or parsing failed"
                }
            })?
            .body
            .ok_or("missing catalogue")?
    };
    Ok(
        json!({"status":"preview","catalogue":snapshot.report,"meets_initial_minimum":snapshot.numbered>=MIN_NUMBERED}),
    )
}
fn single(key: &str, id: u32) -> Result<Value> {
    let body = Client::with_timeout(Duration::from_secs(30))
        .keeptrack_object(id, key)
        .map_err(|_| "KeepTrack object request failed")?
        .body
        .ok_or("missing object")?;
    let v: Value = serde_json::from_slice(&body).map_err(|_| "invalid object")?;
    if v["NAME"].as_str().is_none() && v["TLE_LINE_1"].as_str().is_none() {
        return Err("missing object fields".into());
    }
    let row = Record::parse(&v, Some(id), true)?.ok_or("invalid object")?;
    Ok(json!({"status":"lookup","object":row}))
}
pub(super) fn run(args: &[String]) -> Result<()> {
    let opts = Options::parse(args)?;
    let settings = Settings::load()?;
    let token = settings.get(KEY).filter(|k| !k.trim().is_empty());
    let key = token.as_deref();
    let report = if let Some(id) = opts.object {
        single(key.ok_or("missing KeepTrack key")?, id)?
    } else if opts.preview {
        preview(opts.input.as_deref(), key)?
    } else {
        let key = key.ok_or("missing KeepTrack key")?;
        let marker = opts.legacy && opts.db.is_none() && opts.dir.is_none();
        let mut db = Connection::open(database(opts.db, &settings))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA trusted_schema=OFF")?;
        let result = poll(&mut db, key, opts.dir.as_deref())?;
        if marker && matches!(result["status"].as_str(), Some("ok" | "not_due")) {
            let stamp = store::utc(&db, store::now_ms()?)?;
            fs::create_dir_all(Path::new("data/archive/keeptrack-sats").join(&stamp[..10]))?;
        }
        result
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    if report["archive"] == false
        || matches!(report["status"].as_str(), Some("failed" | "retry_later"))
    {
        return Err("catalogue sync incomplete".into());
    }
    Ok(())
}
