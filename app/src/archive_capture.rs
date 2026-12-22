//! Validated, transaction-bound archive publication shared by providers.
use crate::{
    Result,
    archive_dedupe::{digest, regular, valid},
    feeds::upload,
    store,
};
use rusqlite::{Connection, params};
use serde::Deserializer;
use serde::de::{MapAccess, Visitor};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Schema {
    BookCat,
    BookOmm,
    Track,
}
// Validate every decoded string, even duplicate keys and Unicode escapes.
// Only flat provider records are accepted, including TLE fields in OMM.
struct Flat(Schema);
impl<'de> Visitor<'de> for Flat {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("flat provider row")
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
                == if self.0 == Schema::BookCat {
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
        if self.0 != Schema::Track && (!norad || self.0 == Schema::BookOmm && !version) {
            return Err(Error::custom("incorrect Spacebook record"));
        }
        Ok(())
    }
}

// The normal serde parser still checks the full document and inserts rows.
// Delay every object until the closing brace, preserving exact separator bytes.
pub(crate) struct Checked<'a> {
    input: &'a mut dyn Read,
    output: &'a mut dyn Write,
    source: Schema,
    object: Vec<u8>,
    quoted: bool,
    escaped: bool,
}
impl<'a> Checked<'a> {
    pub(crate) fn new(source: Schema, input: &'a mut dyn Read, output: &'a mut dyn Write) -> Self {
        Self {
            source,
            input,
            output,
            object: vec![],
            quoted: false,
            escaped: false,
        }
    }
    pub(crate) fn inspect(&mut self, bytes: &[u8]) -> Result<()> {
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

pub(crate) fn latest(base: &Path, day: Option<&str>, ext: &str) -> Result<Option<PathBuf>> {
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
pub(crate) struct Capture {
    base: PathBuf,
    ext: &'static str,
    limit: u64,
    pub(crate) previous: Option<PathBuf>,
    compare: Option<File>,
    file: Option<NamedTempFile>,
    written: u64,
}
impl Capture {
    pub(crate) fn new(
        root: &Path,
        id: &str,
        ext: &'static str,
        limit: u64,
        prior: Option<&str>,
    ) -> Result<Self> {
        let base = root.join(id);
        for dir in [root, &base] {
            if !dir.try_exists()? {
                fs::create_dir_all(dir)?
            }
            if !regular(dir, true)? {
                return Err("invalid archive directory".into());
            }
        }
        let mut previous = None;
        if let Some(hash) = prior
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && let Some(path) = latest(&base, None, ext)?
            && verify(&path, hash, limit)?
        {
            previous = Some(path)
        }
        let compare = previous.as_ref().map(File::open).transpose()?;
        Ok(Self {
            base,
            ext,
            limit,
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
    pub(crate) fn publish(
        mut self,
        tx: &Connection,
        source: &str,
        fetch: &str,
        hash: &str,
    ) -> Result<Published> {
        let owned:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM source_fetches WHERE id=? AND source_id=? AND status='running')",params![fetch,source],|r|r.get(0))?;
        if !owned || !regular(&self.base, true)? {
            return Err("expired archive lease".into());
        }
        let published = if let Some(old) = self.previous.as_ref()
            && verify(old, hash, self.limit)?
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
                self.ext
            ));
            if latest(&self.base, None, self.ext)?.is_some_and(|p| p >= path) {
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
            params![path, fetch],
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
pub(crate) struct Published {
    path: PathBuf,
    rollback: bool,
}
impl Published {
    pub(crate) fn commit(mut self, report: &mut Value) {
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
