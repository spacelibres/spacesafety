//! Optional offline export. Reports never require a second copy of the catalogue.
use crate::{Result, diagnostics};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
mod copy;
pub(crate) mod preferences;
mod report;
mod schema;
#[cfg(test)]
mod tests;

fn integrity(db: &Connection) -> Result<()> {
    let result: String = db.query_row("PRAGMA main.integrity_check", [], |r| r.get(0))?;
    if result != "ok" {
        return Err("SQLite integrity check failed".into());
    }
    Ok(())
}

pub(crate) fn run(args: &[String], build: bool) -> Result<Value> {
    let (mut source, mut out, mut legacy, mut verify) = (None, None, false, false);
    let mut prefs = None;
    let mut base_only = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str(){
            "--preferences" if !build && prefs.is_none() && !legacy && !base_only=>prefs=Some(path(&mut it)?),
            "--base-only" if !build && prefs.is_none() && !legacy && !base_only=>base_only=true,
            "--legacy" if !legacy && prefs.is_none() && !base_only=>legacy=true,
            "--verify-only" if build && !verify=>verify=true,
            "--out" if build && out.is_none()=>out=Some(path(&mut it)?),
            "--source" if build && source.is_none()=>source=Some(path(&mut it)?),
            "--db" if !build && source.is_none()=>source=Some(path(&mut it)?),
            _=>return Err("usage: catalogue-report [--db PATH] [--legacy | --preferences PATH | --base-only] | catalogue-build [--source PATH] [--out PATH] [--legacy] [--verify-only]".into())
        }
    }
    let default = PathBuf::from("data/catalogue.sqlite");
    let auto = source.is_none() && !base_only;
    let src = match source {
        Some(p) => p,
        None if legacy && !build => default.clone(),
        None => diagnostics::Settings::load()?.database(),
    };
    let db = diagnostics::open(&src)?;
    let tx = db.unchecked_transaction()?;
    let result = if build {
        export(&tx, &out.unwrap_or(default), legacy, verify)?
    } else {
        integrity(&tx)?;
        if legacy {
            report::legacy(&tx)?
        } else {
            let wide = match prefs {
                Some(path) => {
                    let db = diagnostics::open(&path)?;
                    if !db.table_exists(Some("main"), "wide_override")? {
                        return Err("missing wide_override".into());
                    }
                    Some(db)
                }
                None if auto => crate::catalogue_object::preferences()?,
                None => None,
            };
            report::union(&tx, wide.as_ref())?
        }
    };
    Ok(result)
}

fn path<'a>(it: &mut impl Iterator<Item = &'a String>) -> Result<PathBuf> {
    Ok(it
        .next()
        .filter(|p| !p.is_empty() && !p.starts_with("--"))
        .ok_or("missing path")?
        .into())
}

fn vacant(out: &Path) -> Result<()> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = out.as_os_str().to_owned();
        name.push(suffix);
        if Path::new(&name).try_exists()? {
            return Err("destination or SQLite sidecar exists".into());
        }
    }
    Ok(())
}
fn export(src: &Connection, out: &Path, legacy: bool, verify: bool) -> Result<Value> {
    let plan = schema::plan(src, legacy)?;
    let temp = if verify {
        None
    } else {
        vacant(out)?;
        let tmp = tempfile::NamedTempFile::new_in(out.parent().unwrap_or(Path::new(".")))?;
        copy::create(src, tmp.path(), &plan)?;
        Some(tmp)
    };
    let dest = diagnostics::open(temp.as_ref().map_or(out, |t| t.path()))?;
    let tx = dest.unchecked_transaction()?;
    let rows = copy::verify(src, &tx, &plan)?;
    drop(tx);
    drop(dest);
    if let Some(tmp) = temp {
        tmp.as_file().sync_all()?;
        vacant(out)?;
        tmp.persist_noclobber(out)?;
    }
    Ok(json!({"legacy":legacy,"verify_only":verify,"integrity":"ok","rows":rows}))
}
