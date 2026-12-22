//! Opt-in single-response Spacebook archive. Normal polling retains only projections.
use super::{Batch, Lease, Source, claim, complete, finish, stage};
use crate::{
    Result,
    archive_dedupe::{digest, regular, valid},
    catalogue,
    feeds::upload,
    schedule::Endpoint,
    spacebook, store,
    transport::{Response, Validators},
};
use rusqlite::{Connection, OpenFlags, params};
use serde::Deserializer;
use serde::de::{MapAccess, Visitor};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Seek, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
mod encodings;
mod extra;

pub(crate) fn id(source: Source) -> Result<&'static str> {
    match source {
        Source::BookCat => Ok("spacebook-satcat"),
        Source::BookOmm => Ok("spacebook-omm-json"),
        s if s.encoding_only() => Ok(s.key()),
        _ => Err("unsupported archive source".into()),
    }
}

// Validate every decoded string, even duplicate keys and Unicode escapes.
// Only flat provider records are accepted, including TLE fields in OMM.
struct Flat(Source);
impl<'de> Visitor<'de> for Flat {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("flat Spacebook row")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> std::result::Result<(), M::Error> {
        use serde::de::Error;
        let mut norad = false;
        let mut version = false;
        while let Some((key, value)) = map.next_entry::<String, Value>()? {
            upload::reject_ocm(&key).map_err(Error::custom)?;
            if key.eq_ignore_ascii_case("ocm") || value.is_array() || value.is_object() {
                return Err(Error::custom("unexpected archive field"));
            }
            if let Some(s) = value.as_str() {
                upload::reject_ocm(s).map_err(Error::custom)?;
            }
            if key
                == if self.0 == Source::BookCat {
                    "noradId"
                } else {
                    "NORAD_CAT_ID"
                }
            {
                norad = value.as_u64().is_some_and(|n| n > 0);
            }
            if key == "CCSDS_OMM_VERS" {
                version = value == "3.0"
            }
        }
        if !norad || self.0 == Source::BookOmm && !version {
            return Err(Error::custom("incorrect Spacebook record"));
        }
        Ok(())
    }
}

// The normal serde parser still checks the full document and inserts rows.
// Delay every object until the closing brace, preserving exact separator bytes.
struct Checked<'a> {
    input: &'a mut dyn Read,
    output: &'a mut dyn Write,
    source: Source,
    object: Vec<u8>,
    quoted: bool,
    escaped: bool,
}
impl Checked<'_> {
    fn inspect(&mut self, bytes: &[u8]) -> Result<()> {
        for &b in bytes {
            if self.object.is_empty() && b != b'{' {
                if !matches!(b, b'[' | b']' | b',' | b' ' | b'\r' | b'\n' | b'\t') {
                    return Err("invalid archive separator".into());
                }
                self.output.write_all(&[b])?;
                continue;
            }
            if self.object.len() >= 65536 {
                return Err("archive row too large".into());
            }
            self.object.push(b);
            if self.escaped {
                self.escaped = false;
                continue;
            }
            if self.quoted && b == b'\\' {
                self.escaped = true;
                continue;
            }
            if b == b'"' {
                self.quoted = !self.quoted;
                continue;
            }
            if self.quoted {
                continue;
            }
            if b == b'}' {
                let mut parser = serde_json::Deserializer::from_slice(&self.object);
                parser.deserialize_map(Flat(self.source))?;
                parser.end()?;
                self.output.write_all(&self.object)?;
                self.object.clear();
            } else if self.object.len() > 1 && matches!(b, b'{' | b'[') {
                return Err("nested archive field".into());
            }
        }
        Ok(())
    }
}
impl Read for Checked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.input.read(buf)?;
        self.inspect(&buf[..n])
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        Ok(n)
    }
}

fn checked(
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
    let mut reader = Checked {
        source,
        input,
        output: &mut writer,
        object: vec![],
        quoted: false,
        escaped: false,
    };
    let batch = stage(db, source, &mut reader)?;
    writer.flush()?;
    Ok(batch)
}

fn latest(base: &Path, day: Option<&str>, ext: &str) -> Result<Option<PathBuf>> {
    if !base.try_exists()? {
        return Ok(None);
    }
    if !regular(base, true)? {
        return Err("invalid archive directory".into());
    }
    let mut best = None;
    for d in fs::read_dir(base)? {
        let d = d?;
        let Ok(label) = d.file_name().into_string() else {
            continue;
        };
        if day.is_some_and(|v| v != label) || !regular(&d.path(), true)? {
            continue;
        }
        for e in fs::read_dir(d.path())? {
            let e = e?;
            if valid(&label, &e.file_name().to_string_lossy(), ext)
                && regular(&e.path(), false)?
                && best.as_ref().is_none_or(|p| e.path() > *p)
            {
                best = Some(e.path())
            }
        }
    }
    Ok(best)
}
fn verify(path: &Path, hash: &str, limit: u64) -> Result<bool> {
    let day = path.parent().ok_or("missing archive directory")?;
    Ok(regular(day, true)?
        && regular(path, false)?
        && fs::metadata(path)?.len() <= limit
        && path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
            n.split_once('.')
                .is_some_and(|(stem, _)| stem.ends_with(&format!("-{}", &hash[..12])))
        })
        && digest(path)?.1 == hash)
}

// Compare with the verified previous body. Allocate a temporary file only at
// the first difference, copying the equal prefix from the existing file.
pub(super) struct Capture {
    base: PathBuf,
    previous: Option<PathBuf>,
    compare: Option<File>,
    file: Option<NamedTempFile>,
    written: u64,
}
impl Capture {
    fn new(root: &Path, source: Source, lease: &Lease) -> Result<Self> {
        let base = root.join(id(source)?);
        for dir in [root, &base] {
            if !dir.try_exists()? {
                fs::create_dir_all(dir)?
            }
            if !regular(dir, true)? {
                return Err("invalid archive directory".into());
            }
        }
        let mut previous = None;
        if let Some(hash) = lease.digest.as_deref()
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && let Some(path) = latest(&base, None, source.format())?
            && verify(&path, hash, source.limit())?
        {
            previous = Some(path)
        }
        let compare = previous.as_ref().map(File::open).transpose()?;
        Ok(Self {
            base,
            previous,
            compare,
            file: None,
            written: 0,
        })
    }
    fn materialize(&mut self) -> io::Result<&mut NamedTempFile> {
        if self.file.is_none() {
            let mut file = NamedTempFile::new_in(&self.base)?;
            if let Some(mut old) = self.compare.take() {
                old.rewind()?;
                if io::copy(&mut old.take(self.written), &mut file)? != self.written {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
            }
            self.file = Some(file)
        }
        Ok(self.file.as_mut().unwrap())
    }
    pub(super) fn publish(
        mut self,
        tx: &Connection,
        source: Source,
        lease: &Lease,
        hash: &str,
    ) -> Result<Published> {
        let owned:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM source_fetches WHERE id=? AND source_id=? AND status='running')",params![lease.fetch,source.id()],|r|r.get(0))?;
        if !owned || !regular(&self.base, true)? {
            return Err("expired archive lease".into());
        }
        let published = if let Some(old) = self.previous.as_ref()
            && verify(old, hash, source.limit())?
        {
            Published {
                path: old.clone(),
                rollback: false,
            }
        } else {
            let at = store::utc(tx, store::now_ms()?)?;
            let day = self.base.join(&at[..10]);
            if !day.try_exists()? {
                fs::create_dir(&day)?
            }
            if !regular(&day, true)? {
                return Err("unsafe capture directory".into());
            }
            let path = day.join(format!(
                "{}-{}.{}",
                at[11..19].replace(':', ""),
                &hash[..12],
                source.format()
            ));
            if latest(&self.base, None, source.format())?.is_some_and(|p| p >= path) {
                return Err("archive clock conflict".into());
            }
            let file = self.materialize()?;
            file.as_file().sync_all()?;
            if digest(file.path())?.1 != hash {
                return Err("capture verification failed".into());
            }
            self.file.take().unwrap().persist_noclobber(&path)?;
            Published {
                path,
                rollback: true,
            }
        };
        let path = published
            .path
            .to_str()
            .ok_or("invalid capture path")?
            .replace('\\', "/");
        tx.execute(
            "UPDATE source_fetches SET path=? WHERE id=?",
            params![path, lease.fetch],
        )?;
        Ok(published)
    }
}
impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut equal = false;
        if let Some(old) = self.compare.as_mut() {
            let mut block = [0u8; 65536];
            if buf.len() > block.len() {
                return self.write(&buf[..block.len()]);
            }
            let chunk = &mut block[..buf.len()];
            equal = old.read_exact(chunk).is_ok() && chunk == buf;
        }
        if !equal {
            self.materialize()?.write_all(buf)?
        }
        self.written += buf.len() as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub(super) struct Published {
    path: PathBuf,
    rollback: bool,
}
impl Published {
    pub(super) fn commit(mut self, report: &mut Value) {
        report["archive"] = json!(self.path);
        report["archive_created"] = json!(self.rollback);
        self.rollback = false;
    }
}
impl Drop for Published {
    fn drop(&mut self) {
        if self.rollback {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn capture<F>(
    db: &mut Connection,
    source: Source,
    root: &Path,
    lease: &Lease,
    request: F,
) -> Result<Value>
where
    F: FnOnce(
        &Validators,
        &mut dyn FnMut(&mut dyn Read) -> Result<Batch>,
    ) -> Result<Response<Batch>>,
{
    let mut pending = Capture::new(root, source, lease)?;
    // Rebuild a lost projection even when the original document is unchanged.
    let restored;
    let lease = if !source.encoding_only()&&lease.digest.is_some() && !db.query_row(
        &format!("SELECT coalesce(rows=(SELECT count(*) FROM {}) AND rows>=?,0) FROM public_sync WHERE feed=?",source.table()?),
        params![source.min_rows() as i64,source.key()],|r|r.get::<_,bool>(0))? {
        restored=Lease{fetch:lease.fetch.clone(),checked:lease.checked,digest:None,validators:Validators::default(),modified:lease.modified.clone()};
        &restored
    }else{lease};
    let empty = Validators::default();
    let validators = if pending.previous.is_some() {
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

pub(crate) fn once(db_path: &Path, root: &Path, sources: &[Source]) -> Result<Value> {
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
                let result = capture(&mut db, source, root, &lease, |v, consume| {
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
