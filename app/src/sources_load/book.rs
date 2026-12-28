//! Offline, coherent Spacebook reference snapshot. Original dates remain source text.
use super::*;
use crate::capture::{self, Shape};
use rusqlite::{params_from_iter, types::Value as Cell};
use spacesafety::catalogue::CATALOGUE_FIELDS;

const DDL: &str = include_str!("reference.sql");
const CSV: &str = "spacebook-satcat-csv";
const STATUS: &str = "spacebook-satcat-supplemental";
fn file(root: &Path, feed: &str, ext: &str) -> Result<PathBuf> {
    latest(&root.join(feed), ext)?.ok_or_else(|| format!("missing {feed}").into())
}
fn import(db: &Connection, path: &Path, feed: &str, table: &str) -> Result<(i64, i64)> {
    let f = fs::File::open(path)?;
    let meta = f.metadata()?;
    if !meta.is_file() || meta.len() > 128 * 1024 * 1024 {
        return Err("invalid catalogue size".into());
    }
    let ms = captured(path, &meta)?;
    let fields = CATALOGUE_FIELDS
        .iter()
        .filter(|v| v.feed == feed)
        .collect::<Vec<_>>();
    let names = fields.iter().map(|v| v.key).collect::<Vec<_>>().join(",");
    let mut stmt = db.prepare(&format!(
        "INSERT INTO temp.replay_{table}({names},updated_at) VALUES({}'')",
        "?,".repeat(fields.len())
    ))?;
    let mut count = 0;
    if feed == CSV {
        let mut reader = csv::ReaderBuilder::new()
            .trim(csv::Trim::All)
            .from_reader(&f);
        let headers = reader.headers()?;
        let indices = fields
            .iter()
            .map(|v| {
                headers
                    .iter()
                    .position(|h| h == v.path)
                    .ok_or("missing catalogue header")
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if indices.len() != headers.len() {
            return Err("unexpected catalogue header".into());
        }
        for record in reader.records() {
            let row = record?;
            let mut cells = Vec::with_capacity(indices.len());
            for (&index, field) in indices.iter().zip(&fields) {
                let v = &row[index];
                cells.push(match field.key {
                    "norad_id" => Cell::Integer(v.parse::<u32>()?.into()),
                    "comspoc_id" if v.is_empty() => return Err("empty COMSPOC ID".into()),
                    _ if v.is_empty() => Cell::Null,
                    _ => Cell::Text(v.into()),
                })
            }
            stmt.execute(params_from_iter(cells))?;
            count += 1;
        }
    } else {
        capture::read(&f, Shape::Array, |row| {
            if row["id"].as_str().is_none_or(|s| s.trim().is_empty()) {
                return Err("missing status id".into());
            }
            let mut cells = Vec::with_capacity(fields.len());
            for field in &fields {
                cells.push(match &row[field.path] {
                    Value::Null => Cell::Null,
                    Value::Bool(v) if field.key.starts_with("has_") => Cell::Integer((*v).into()),
                    Value::String(v) if !field.key.starts_with("has_") => Cell::Text(v.clone()),
                    _ => return Err("invalid status scalar".into()),
                })
            }
            stmt.execute(params_from_iter(cells))?;
            count += 1;
            Ok(())
        })?;
    }
    if count == 0 || f.metadata()?.modified()? != meta.modified()? {
        return Err("empty or changed catalogue".into());
    }
    Ok((ms, count))
}

pub(super) fn execute(db: &mut Connection, root: &Path, check: bool) -> Result<Value> {
    replay(
        db,
        &file(root, Source::Details.id(), "json")?,
        &file(root, CSV, "csv")?,
        &file(root, STATUS, "json")?,
        check,
    )
}

pub(crate) fn consumer(feed: &str) -> Option<String> {
    (matches!(feed, CSV | STATUS) || feed == Source::Details.id()).then(|| format!("book:{feed}"))
}

/// Resolve only inside the configured archive. Never open a ledger-supplied path.
/// A recorded digest without its file must stay pending for the next retry.
fn input(db: &Connection, root: &Path, feed: &str, ext: &str) -> Result<Option<PathBuf>> {
    use rusqlite::OptionalExtension;
    let path = latest(&root.join(feed), ext)?;
    if db.table_exists(Some("main"), "refresh_seen")?
        && let Some(expected) = db
            .query_row(
                "SELECT digest FROM main.refresh_seen WHERE source=?",
                [consumer(feed).ok_or("unknown book feed")?],
                |r| r.get::<_, String>(0),
            )
            .optional()?
    {
        let file = path
            .as_deref()
            .ok_or("missing scheduled Spacebook capture")?;
        if fs::metadata(file)?.len() > 512 * 1024 * 1024
            || crate::archive_dedupe::digest(file)?.1 != expected
        {
            return Err("Spacebook capture does not match scheduled digest".into());
        }
    }
    Ok(path)
}

pub(crate) fn scheduled(db: &mut Connection, root: &Path) -> Result<Value> {
    let details = input(db, root, Source::Details.id(), "json")?;
    let csv = input(db, root, CSV, "csv")?;
    let status = input(db, root, STATUS, "json")?;
    let managed = csv.is_some()
        || status.is_some()
        || db.table_exists(Some("main"), "sb_reference")?
        || db.table_exists(Some("main"), "sb_status")?;
    if !managed {
        let Some(path) = details else {
            return Ok(json!({"mode":"no_inputs"}));
        };
        let opts = Options {
            sources: vec![Source::Details],
            path: Some(path),
            scheduled: true,
            check: false,
        };
        let result = super::execute(db, &opts, root)?;
        return Ok(json!({"mode":"details_only","result":result}));
    }
    let (Some(details), Some(csv), Some(status)) = (details, csv, status) else {
        return Err("incomplete Spacebook archive set".into());
    };
    let mut result = replay(db, &details, &csv, &status, false)?;
    result["mode"] = json!("joint");
    Ok(result)
}

fn replay(
    db: &mut Connection,
    details_path: &Path,
    csv_path: &Path,
    status_path: &Path,
    check: bool,
) -> Result<Value> {
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA temp_store=FILE;PRAGMA cache_size=-4096;PRAGMA temp.cache_size=-2048")?;
    let stage_tx = db.transaction()?;
    let (details_at, details) = stage(&stage_tx, Source::Details, details_path)?;
    if details["skippedNoNorad"] != 0 {
        return Err("missing detail identifier".into());
    }
    stage_tx.execute_batch(
        "DROP TABLE IF EXISTS temp.replay_sb_reference;DROP TABLE IF EXISTS temp.replay_sb_status",
    )?;
    stage_tx
        .execute_batch(&DDL.replace("CREATE TABLE IF NOT EXISTS ", "CREATE TEMP TABLE replay_"))?;
    let (csv_at, refs) = import(&stage_tx, csv_path, CSV, "sb_reference")?;
    let (status_at, status) = import(&stage_tx, status_path, STATUS, "sb_status")?;
    let unmatched:i64=stage_tx.query_row("SELECT count(*) FROM temp.replay_sb_reference r LEFT JOIN temp.replay_sb_status s ON s.spacebook_id=r.comspoc_id WHERE s.spacebook_id IS NULL",[],|r|r.get(0))?;
    let conflicts:i64=stage_tx.query_row("SELECT count(*) FROM temp.replay_sb_details d LEFT JOIN temp.replay_sb_reference r USING(norad_id) WHERE r.comspoc_id IS NULL OR d.spacebook_id IS NOT r.comspoc_id OR (r.cospar_id IS NOT NULL AND d.cospar_id IS NOT NULL AND r.cospar_id<>d.cospar_id)",[],|r|r.get(0))?;
    // The status feed refreshes faster than the numbered reference. Both
    // identifiers are unique by schema. Never publish if any reference lacks
    // its status. Surplus IDs stay source-only until a later reference.
    let pending_status = status - refs;
    if pending_status < 0
        || (pending_status > 0 && status_at < csv_at)
        || unmatched != 0
        || conflicts != 0
    {
        return Err(format!("identity mismatch: references {refs}, statuses {status}, unmatched {unmatched}, conflicting details {conflicts}").into());
    }
    stage_tx.commit()?;
    let tx = db.transaction_with_behavior(if check {
        TransactionBehavior::Deferred
    } else {
        TransactionBehavior::Immediate
    })?;
    if !check {
        tx.execute_batch(DDL)?;
    }
    publish(&tx, Source::Details, details_at, check)?;
    publish_tables(&tx, &["sb_reference"], csv_at, check)?;
    if !check {
        tx.execute_batch("CREATE INDEX IF NOT EXISTS main.sb_reference_cospar_idx ON sb_reference(cospar_id) WHERE cospar_id IS NOT NULL")?;
    }
    publish_tables(&tx, &["sb_status"], status_at, check)?;
    tx.commit()?;
    Ok(
        json!({"check":check,"reference":refs,"status":status,"pending_status":pending_status,"details":details,"unmatched":unmatched,"conflicts":conflicts}),
    )
}

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let check = match args {
        [a] if a == "--check" => true,
        [a] if a == "--apply" => false,
        _ => return Err("expected catalogue-spacebook --check | --apply".into()),
    };
    let mut db = Connection::open_with_flags(
        Settings::load()?.database(),
        if check {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        },
    )?;
    execute(&mut db, Path::new("data/archive"), check)
}

#[test]
fn snapshot_is_atomic_and_preserves_flags() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut db = Connection::open_in_memory()?;
    let save = |feed: &str, ext: &str, body: &str| -> Result<()> {
        let dir = root.join(feed).join("2025-01-01");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join(format!("010000-sample.{ext}")), body)?;
        Ok(())
    };
    let names = CATALOGUE_FIELDS
        .iter()
        .filter(|f| f.feed == CSV)
        .map(|f| f.path)
        .collect::<Vec<_>>()
        .join(",");
    let row = "SAT,A,42,P,A,XX,1999,S,,90,0,400,300,EA,ORB,uid,SMALL";
    save(CSV, "csv", &format!("{names}\n{row}"))?;
    let details = r#"[{"id":"uid","noradId":42,"intlId":"A","discosMsg":{"comspocDerivedMessage":{"adoptedMass":20}},"jMcDowellMsg":{"satcat":"00042","totalMass":30,"massFlag":"?","orbitQuality":"X"}}]"#;
    save(Source::Details.id(), "json", details)?;
    let status = r#"[{"id":"uid","hasCovariancePlotly":false,"status":"test"}]"#;
    save(STATUS, "json", status)?;
    execute(&mut db, root, true)?;
    assert!(!db.table_exists(Some("main"), "sb_status")?);
    let first = execute(&mut db, root, false)?;
    assert_eq!(first, execute(&mut db, root, false)?);
    let verify = |db: &Connection| -> Result<bool> {
        Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM sb_details d JOIN sb_reference r USING(norad_id) JOIN sb_status s ON s.spacebook_id=r.comspoc_id JOIN object_physics p USING(norad_id) WHERE d.gcat_satcat='00042' AND d.total_mass_kg=30 AND d.gcat_mass_flag='?' AND d.gcat_orbit_quality='X' AND p.adopted_mass_kg=20 AND r.inclination_deg='0' AND s.has_covariance_plot=0 AND s.has_sp_covariance_plot IS NULL)",[],|r|r.get(0))?)
    };
    assert!(verify(&db)?);
    crate::catalogue::assert_identity_index(&db, "sb_reference", "cospar_id")?;
    let surplus = r#"[{"id":"uid","hasCovariancePlotly":false},{"id":"later","status":"new"}]"#;
    save(STATUS, "json", surplus)?;
    assert_eq!(execute(&mut db, root, false)?["pending_status"], 1);
    assert_eq!(
        db.query_row("SELECT count(*) FROM sb_status", [], |r| r.get::<_, u32>(0))?,
        2
    );
    let newer = root.join(CSV).join("2025-01-01/020000-reference.csv");
    fs::write(&newer, format!("{names}\n{row}"))?;
    assert!(execute(&mut db, root, false).is_err());
    fs::remove_file(newer)?;
    save(STATUS, "json", &surplus.replace("later", "uid"))?;
    assert!(execute(&mut db, root, false).is_err());
    db.execute("DELETE FROM sb_status WHERE spacebook_id='later'", [])?;
    save(STATUS, "json", &status.replace("uid", "wrong"))?;
    assert!(execute(&mut db, root, false).is_err());
    save(STATUS, "json", status)?;
    save(CSV, "csv", &format!("{names}\n{row}\n{row}"))?;
    assert!(execute(&mut db, root, false).is_err());
    save(CSV, "csv", &format!("{names}\n{row}"))?;
    save(
        Source::Details.id(),
        "json",
        &details.replace("uid", "wrong"),
    )?;
    assert!(execute(&mut db, root, false).is_err());
    save(Source::Details.id(), "json", &details.replace(":20", ":21"))?;
    db.execute_batch(
        "CREATE TRIGGER reject BEFORE INSERT ON sb_status BEGIN SELECT RAISE(ABORT,'reject'); END;",
    )?;
    assert!(execute(&mut db, root, false).is_err());
    assert!(verify(&db)?);
    Ok(())
}
