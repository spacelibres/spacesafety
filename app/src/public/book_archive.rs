//! Opt-in single-response Spacebook archive. Normal polling retains only projections.
use super::{Batch, Lease, Source, claim, complete, finish, stage};
pub(super) use crate::archive_capture::Capture;
#[cfg(test)]
use crate::archive_dedupe::digest;
use crate::{
    Result,
    archive_capture::{Checked, Schema, latest},
    archive_dedupe::regular,
    catalogue,
    schedule::Endpoint,
    spacebook, store,
    transport::{Response, Validators},
};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
#[cfg(test)]
use std::fs;
use std::{
    fs::File,
    io::{self, BufWriter, Read, Write},
    path::Path,
};

use crate::feeds::upload;
use tempfile::NamedTempFile;
mod encodings;
pub(super) use encodings::inspect as inspect_omm;
mod extra;
pub(crate) use extra::visit_tle;
mod tle_snapshot;
pub(crate) use tle_snapshot::TleSnapshot;

pub(crate) fn id(source: Source) -> Result<&'static str> {
    match source {
        Source::BookCat => Ok("spacebook-satcat"),
        Source::BookOmm => Ok("spacebook-omm-json"),
        s if s.encoding_only() => Ok(s.key()),
        _ => Err("unsupported archive source".into()),
    }
}

pub(super) fn checked(
    db: &mut Connection,
    source: Source,
    input: &mut dyn Read,
    output: &mut dyn Write,
) -> Result<Batch> {
    let mut writer = BufWriter::with_capacity(65536, output);
    if let Source::BookExtra(feed) = source {
        let batch = extra::parse(feed, input, &mut writer)?;
        writer.flush()?;
        return Ok(batch);
    }
    if source.encoding_only() {
        let batch = encodings::parse(source, input, &mut writer)?;
        writer.flush()?;
        return Ok(batch);
    }
    let mut reader = Checked::new(
        if source == Source::BookCat {
            Schema::BookCat
        } else {
            Schema::BookOmm
        },
        input,
        &mut writer,
    );
    let batch = stage(db, source, &mut reader)?;
    writer.flush()?;
    Ok(batch)
}

fn capture<F>(
    db: &mut Connection,
    source: Source,
    root: &Path,
    lease: &Lease,
    force: bool,
    request: F,
) -> Result<Value>
where
    F: FnOnce(
        &Validators,
        &mut dyn FnMut(&mut dyn Read) -> Result<Batch>,
    ) -> Result<Response<Batch>>,
{
    let mut pending = Capture::new(
        root,
        id(source)?,
        source.format(),
        source.limit(),
        lease.digest.as_deref(),
    )?;
    // Rebuild a lost projection even when the original document is unchanged.
    let restored;
    let lease = if !source.encoding_only()&&lease.digest.is_some() && !db.query_row(
        &format!("SELECT coalesce(rows=(SELECT count(*) FROM {}) AND rows>=?,0) FROM public_sync WHERE feed=?",source.table()?),
        params![source.min_rows() as i64,source.key()],|r|r.get::<_,bool>(0))? {
        restored=Lease{fetch:lease.fetch.clone(),checked:lease.checked,digest:None,validators:Validators::default(),modified:lease.modified.clone()};
        &restored
    }else{lease};
    let empty = Validators::default();
    let validators = if !force && pending.previous.is_some() {
        &lease.validators
    } else {
        &empty
    };
    let response = request(validators, &mut |input| {
        checked(db, source, input, &mut pending)
    })?;
    if response.body.is_none()
        && (pending.previous.is_none()
            || validators.etag.is_none() && validators.modified.is_none())
    {
        return Err("304 without verified capture".into());
    }
    finish(db, source, lease, response, Some(pending))
}

pub(crate) fn once(db_path: &Path, root: &Path, sources: &[Source], force: bool) -> Result<Value> {
    let mut db = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF;")?;
    super::prepare(&db)?;
    db.execute_batch(spacebook::SCHEMA)?;
    let mut rows = json!({});
    let mut failed = false;
    for &source in sources {
        let endpoint = Endpoint::Public(source);
        let plan = endpoint.plan(&db, store::now_ms()?)?;
        let mut row = plan.row(&db)?;
        if plan.status == "due" && !failed {
            if let Some(lease) = claim(&mut db, source, store::now_ms()?)? {
                let result = capture(&mut db, source, root, &lease, force, |v, consume| {
                    source
                        .client()
                        .stream(source.url(), v, source.limit(), consume)
                });
                let report = complete(&mut db, source, lease, result)?;
                failed = report["status"] == "failed";
                row = endpoint.plan(&db, store::now_ms()?)?.row(&db)?;
                row["result"] = report;
            } else {
                row = endpoint.plan(&db, store::now_ms()?)?.row(&db)?;
            }
        } else if plan.status == "retry_later" {
            failed = true
        }
        rows[id(source)?] = row;
    }
    Ok(json!({"rows":rows,"failed":failed}))
}

pub(crate) fn replay(
    path: &Path,
    root: &Path,
    sources: &[Source],
    day: Option<&str>,
) -> Result<Value> {
    if path.try_exists()? || !regular(root, true)? {
        return Err("expected an archive root and a new replay database".into());
    }
    let temp = NamedTempFile::new_in(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let mut db = Connection::open(temp.path())?;
    super::prepare(&db)?;
    db.execute_batch(spacebook::SCHEMA)?;
    let rows = process_files(&mut db, root, sources, day, true)?;
    db.close().map_err(|(_, e)| e)?;
    temp.persist_noclobber(path)?;
    Ok(json!({"offline":true,"rows":rows}))
}

pub(crate) fn verify_archives(root: &Path, sources: &[Source], day: Option<&str>) -> Result<Value> {
    if !regular(root, true)? {
        return Err("invalid archive directory".into());
    }
    let mut db = Connection::open_in_memory()?;
    super::prepare(&db)?;
    db.execute_batch(spacebook::SCHEMA)?;
    let rows = process_files(&mut db, root, sources, day, false)?;
    Ok(json!({"offline":true,"verified":true,"rows":rows}))
}
fn process_files(
    db: &mut Connection,
    root: &Path,
    sources: &[Source],
    day: Option<&str>,
    publish: bool,
) -> Result<Value> {
    let mut rows = json!({});
    for &source in sources {
        let file = latest(&root.join(id(source)?), day, source.format())?
            .ok_or("missing Spacebook archive")?;
        let mut input = File::open(&file)?;
        if input.metadata()?.len() > source.limit() {
            return Err("oversized Spacebook archive".into());
        }
        let batch = checked(db, source, &mut input, &mut io::sink())?;
        if !file
            .file_name()
            .and_then(|v| v.to_str())
            .is_some_and(|v| v.ends_with(&format!("-{}.{}", &batch.digest[..12], source.format())))
        {
            return Err("capture digest mismatch".into());
        }
        if publish {
            let tx = db.transaction()?;
            catalogue::publish(&tx, source, batch.count, None)?;
            tx.commit()?;
        }
        rows[id(source)?] = json!({"rows":batch.count,"sha256":batch.digest,"path":file});
    }
    Ok(rows)
}

#[cfg(test)]
mod tests;
