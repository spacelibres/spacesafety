use super::{Feed, Session, Settings, export, omm};
use crate::{Result, feeds::upload, store, utc};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::{Value, json};
use spacesafety_gp::{Elements, MeanElements, Orbit};
use std::{path::Path, time::Duration};
mod archive;
mod publish;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) fn test_archive(root: &Path) -> Result<()> {
    let mut db = tests::database(false)?;
    let result = execute(
        &mut db,
        &Options {
            check: true,
            ..Default::default()
        },
        false,
        root,
        None,
    )?;
    assert_eq!(result["source"], "archive");
    assert_eq!(result["tle"], 2);
    Ok(())
}

#[derive(Default)]
struct Options {
    check: bool,
    online: bool,
    snapshot: bool,
    offline: bool,
    limit: Option<u32>,
}
impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut opts = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--check" if !opts.check && !opts.online => opts.check = true,
                "--online" if !opts.online && !opts.check => opts.online = true,
                "--limit" if opts.limit.is_none() => {
                    opts.limit = Some(
                        args.next()
                            .ok_or("missing limit")?
                            .parse::<u32>()
                            .ok()
                            .filter(|n| *n > 0)
                            .ok_or("invalid limit")?,
                    )
                }
                _ => return Err("ingest-tle [--check | --online] [--limit N]".into()),
            }
        }
        Ok(opts)
    }
}

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let opts = Options::parse(args)?;
    let settings = Settings::load()?;
    opened(&settings, opts)
}
pub(crate) fn scheduled(settings: &Settings) -> Result<Value> {
    opened(
        settings,
        Options {
            offline: true,
            ..Default::default()
        },
    )
}
pub(crate) fn snapshot(settings: &Settings) -> Result<Value> {
    opened(
        settings,
        Options {
            snapshot: true,
            ..Default::default()
        },
    )
}
fn opened(settings: &Settings, opts: Options) -> Result<Value> {
    let flags = if opts.check {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let mut db = Connection::open_with_flags(settings.database(), flags)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=FILE; PRAGMA cache_size=-4096; PRAGMA temp.cache_size=-2048")?;
    let dir = settings.get("SPACE_SAFETY_DATA_DIR");
    let split = dir.is_some() || settings.get("SPACE_SAFETY_BASE_DB").is_some();
    if split {
        let path = settings
            .get("SPACE_SAFETY_ORBIT_DB")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(dir.as_deref().unwrap_or("data")).join("spacesafety-orbits.sqlite")
            });
        let path = path.canonicalize()?;
        db.execute(
            "ATTACH DATABASE ?1 AS orbits",
            [path.to_str().ok_or("invalid orbit path")?],
        )?;
        if db.is_readonly("orbits")? != opts.check {
            return Err("unexpected orbit database mode".into());
        }
    }
    execute(
        &mut db,
        &opts,
        split,
        Path::new("data/archive"),
        if opts.snapshot || opts.offline {
            None
        } else {
            Session::new(settings)
        }
        .as_ref(),
    )
}

fn execute(
    db: &mut Connection,
    opts: &Options,
    split: bool,
    root: &Path,
    session: Option<&Session>,
) -> Result<Value> {
    db.execute_batch("DROP TABLE IF EXISTS temp.chosen;DROP TABLE IF EXISTS temp.omm_targets;DROP TABLE IF EXISTS temp.pairs;DROP TABLE IF EXISTS temp.pending;DROP TABLE IF EXISTS temp.prior;")?;
    let files = if split {
        "orbits.trajectory_files"
    } else {
        "main.trajectory_files"
    };
    db.prepare("SELECT name,value FROM main.stream_seq LIMIT 0")?;
    db.prepare("SELECT id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,seq,has_covariance FROM main.trajectories LIMIT 0")?;
    db.prepare(&format!(
        "SELECT file_text,trajectory_id FROM {files} LIMIT 0"
    ))?;
    db.execute_batch("CREATE TEMP TABLE chosen(id TEXT PRIMARY KEY,owner TEXT NOT NULL,norad INTEGER NOT NULL CHECK(norad BETWEEN 1 AND 999999999));
    CREATE INDEX temp.chosen_norad ON chosen(norad);
    CREATE TEMP TABLE omm_targets(norad INTEGER PRIMARY KEY,raw TEXT);
    CREATE TEMP TABLE pairs(norad INTEGER PRIMARY KEY,epoch INTEGER,title TEXT,a TEXT,b TEXT,kvn TEXT,omm_epoch INTEGER)")?;
    let targets=db.execute("INSERT INTO chosen SELECT id,operator_id,norad_id FROM main.objects WHERE norad_id IS NOT NULL ORDER BY rowid LIMIT ?1",
        [opts.limit.map(i64::from).unwrap_or(-1)])?;
    if targets == 0 {
        return Err("no catalogue targets".into());
    }
    db.execute(
        "INSERT INTO omm_targets(norad) SELECT DISTINCT norad FROM chosen",
        [],
    )?;
    if opts.snapshot && !db.table_exists(Some("main"), "space_track_gp")? {
        return Err("missing local GP snapshot".into());
    }
    let archive = if opts.online || opts.snapshot {
        None
    } else {
        archive::latest(root, "space-track-gp", "tle")?
    };
    let live =
        opts.online || (archive.is_none() && !db.table_exists(Some("main"), "space_track_gp")?);
    if live {
        if opts.check || opts.offline {
            return Err("no local GP input for offline check".into());
        }
        let report = session
            .ok_or("Space-Track not configured")?
            .poll_with(db, Feed::Gp, true)?;
        if report["status"] != "ok" {
            return Err("GP not refreshed; see export-omm --check".into());
        }
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Deferred)?;
    let source = if let Some(path) = archive {
        archive::read_tle(&tx, &path)?;
        if let Some(path) = archive::latest(root, "spacebook-omm-json", "json")? {
            archive::read_omm(&tx, &path)?;
        }
        "archive"
    } else {
        let mut query=tx.prepare("SELECT g.norad_id,g.name,g.line1,g.line2,t.raw FROM temp.omm_targets t JOIN main.space_track_gp g ON g.norad_id=t.norad WHERE g.line1<>'' OR g.line2<>''")?;
        let mut rows = query.query([])?;
        while let Some(r) = rows.next()? {
            let id = stage(
                &tx,
                r.get_ref(1)?.as_str()?,
                r.get_ref(2)?.as_str()?,
                r.get_ref(3)?.as_str()?,
            )?;
            if id != r.get::<_, i64>(0)? {
                return Err("GP identifier mismatch".into());
            }
            if let Some(raw) = r.get::<_, Option<String>>(4)? {
                attach_omm(&tx, serde_json::from_str(&raw)?)?;
            }
        }
        if live { "online" } else { "snapshot" }
    };
    let mut report = publish::apply(&tx, files, opts.check)?;
    report["source"] = json!(source);
    report["targets"] = json!(targets);
    if opts.check {
        tx.rollback()?
    } else {
        tx.commit()?
    }
    Ok(report)
}

fn stage(db: &Connection, title: &str, a: &str, b: &str) -> Result<i64> {
    if title.len() > 1024
        || title.chars().any(char::is_control)
        || ![a, b]
            .iter()
            .all(|s| s.is_ascii() && s.len() == 69 && !s.chars().any(char::is_control))
    {
        return Err("invalid TLE lines".into());
    }
    for line in [title, a, b] {
        upload::reject_ocm(line)?;
    }
    let e = Elements::from_tle(None, a.as_bytes(), b.as_bytes()).map_err(|_| "invalid TLE")?;
    Orbit::new(&e).map_err(|_| "invalid orbit")?;
    let id = i64::try_from(e.norad_id)?;
    if id == 0 {
        return Err("invalid NORAD".into());
    }
    let epoch = MeanElements::from(&e).epoch.timestamp_millis();
    db.prepare("INSERT INTO temp.pairs(norad,epoch,title,a,b)
        SELECT ?1,?2,?3,?4,?5 WHERE EXISTS(SELECT 1 FROM temp.omm_targets WHERE norad=?1)
        ON CONFLICT(norad) DO UPDATE SET epoch=excluded.epoch,title=excluded.title,a=excluded.a,b=excluded.b
        WHERE excluded.epoch>=pairs.epoch")?.execute(params![id,epoch,title,a,b])?;
    Ok(id)
}

fn attach_omm(db: &Connection, mut row: Value) -> Result<()> {
    use rusqlite::OptionalExtension;
    for (key, value) in row.as_object().ok_or("expected OMM record")? {
        upload::reject_ocm(key)?;
        if value.is_array() || value.is_object() {
            return Err("nested OMM field".into());
        }
        if let Some(s) = value.as_str() {
            upload::reject_ocm(s)?;
        }
    }
    let rec = omm::Record::parse(&row).map_err(|_| "invalid archived OMM")?;
    let id = i64::try_from(rec.elements.norad_id)?;
    let Some((a, b)) = db
        .prepare("SELECT a,b FROM temp.pairs WHERE norad=?1")?
        .query_row([id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .optional()?
    else {
        return Ok(());
    };
    row["TLE_LINE1"] = json!(a);
    row["TLE_LINE2"] = json!(b);
    if rec.lines(&row).is_none() {
        return Ok(());
    }
    let mut out = Vec::new();
    export::write_kvn(&row, &mut out)?;
    let body = String::from_utf8(out)?;
    upload::reject_ocm(&body)?;
    let epoch = rec.elements.epoch.timestamp_millis();
    db.prepare("UPDATE temp.pairs SET kvn=?1,omm_epoch=?2 WHERE norad=?3 AND (omm_epoch IS NULL OR omm_epoch<=?2)")?.execute(params![body,epoch,id])?;
    Ok(())
}
