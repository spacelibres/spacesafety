use super::{attach_omm, stage};
use crate::Result;
use rusqlite::Connection;
use serde::de::{DeserializeSeed, Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::{
    fmt, fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

pub(super) fn latest(root: &Path, source: &str, ext: &str) -> Result<Option<PathBuf>> {
    let days = match fs::read_dir(root.join(source)) {
        Ok(days) => days,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut best = None;
    for day in days {
        let day = day?;
        if !day.file_type()?.is_dir() {
            continue;
        }
        for entry in fs::read_dir(day.path())? {
            let entry = entry?;
            if entry.file_type()?.is_file() && entry.path().extension().is_some_and(|s| s == ext) {
                let candidate = (entry.metadata()?.modified()?, entry.path());
                if best.as_ref().is_none_or(|b| *b < candidate) {
                    best = Some(candidate)
                }
            }
        }
    }
    Ok(best.map(|(_, p)| p))
}

const MAX: u64 = 80 * 1024 * 1024;
fn input(path: &Path) -> Result<BufReader<std::io::Take<fs::File>>> {
    let file = fs::File::open(path)?;
    if file.metadata()?.len() > MAX {
        return Err("oversized archive".into());
    }
    Ok(BufReader::new(file.take(MAX + 1)))
}

pub(super) fn read_tle(db: &Connection, path: &Path) -> Result<()> {
    let mut reader = input(path)?;
    let mut title: Option<String> = None;
    let mut first: Option<String> = None;
    let mut count = 0;
    loop {
        let mut line = String::new();
        if reader.by_ref().take(4097).read_line(&mut line)? == 0 {
            break;
        }
        if line.len() > 4096 {
            return Err("oversized TLE line".into());
        }
        let s = line.trim_end_matches(['\r', '\n']);
        if s.trim().is_empty() {
            continue;
        }
        if let Some(a) = first.take() {
            stage(db, title.take().unwrap_or_default().as_str(), &a, s)?;
            count += 1;
        } else if s.starts_with("1 ") {
            first = Some(s.to_owned());
        } else if s.starts_with("2 ") || title.is_some() {
            return Err("unpaired TLE".into());
        } else {
            title = Some(s.trim().to_owned())
        }
    }
    if first.is_some() || title.is_some() || count == 0 || reader.get_ref().limit() == 0 {
        return Err("incomplete GP archive".into());
    }
    Ok(())
}

struct Rows<'a>(&'a Connection);
impl<'de> DeserializeSeed<'de> for Rows<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, de: D) -> std::result::Result<(), D::Error> {
        de.deserialize_seq(self)
    }
}
impl<'de> Visitor<'de> for Rows<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("OMM array or envelope")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(), A::Error> {
        while let Some(raw) = seq.next_element::<Box<serde_json::value::RawValue>>()? {
            if raw.get().len() > 65536 {
                return Err(Error::custom("oversized OMM"));
            }
            let row = serde_json::from_str(raw.get()).map_err(|_| Error::custom("invalid OMM"))?;
            attach_omm(self.0, row).map_err(|_| Error::custom("invalid OMM in archive"))?;
        }
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<(), A::Error> {
        let mut found = false;
        while let Some(key) = map.next_key::<String>()? {
            if matches!(key.as_str(), "data" | "value") {
                if found {
                    return Err(Error::custom("ambiguous OMM envelope"));
                }
                map.next_value_seed(Rows(self.0))?;
                found = true;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        if !found {
            return Err(Error::custom("missing OMM array"));
        }
        Ok(())
    }
}
pub(super) fn read_omm(db: &Connection, path: &Path) -> Result<()> {
    let mut reader = input(path)?;
    let mut parser = serde_json::Deserializer::from_reader(&mut reader);
    (&mut parser)
        .deserialize_any(Rows(db))
        .map_err(|_| "invalid OMM archive")?;
    parser.end()?;
    if reader.get_ref().limit() == 0 {
        return Err("oversized archive".into());
    }
    Ok(())
}
