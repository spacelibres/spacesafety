//! Bounded review queue. Never sends source data to a reference service.
use super::*;
use serde::Serialize;
use std::{
    cmp::Reverse,
    path::{Path, PathBuf},
};
mod input;
#[cfg(test)]
mod tests;

const TARGETS: [&str; 4] = ["manufacturer", "bus", "mass_kg", "shape"];
fn documented(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    [
        "STARLINK",
        "ONEWEB",
        "IRIDIUM",
        "GLOBALSTAR",
        "PLANET",
        "SKYSAT",
        "FLOCK",
        "SPIRE",
        "LEMUR",
        "ICEYE",
        "HAWK",
        "BLACKSKY",
        "WORLDVIEW",
        "GEOEYE",
        "SENTINEL",
        "LANDSAT",
        "TERRA",
        "AQUA",
        "NOAA",
        "GOES",
        "METEOSAT",
        "HST",
        "HUBBLE",
        "ISS",
        "TIANGONG",
        "GALILEO",
        "GLONASS",
        "BEIDOU",
        "GPS",
        "TDRS",
        "MOLNIYA",
    ]
    .iter()
    .any(|p| name.contains(p))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    norad_id: u32,
    name: Option<String>,
    cospar_id: Option<String>,
    object_class: String,
    country: Option<String>,
    launch_date: Option<String>,
    missing: Vec<&'static str>,
}
#[derive(Default)]
struct Options {
    wide: bool,
    any_name: bool,
    db: Option<PathBuf>,
    out: Option<PathBuf>,
    limit: usize,
    fields: Vec<&'static str>,
}
impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut opt = Self {
            limit: 200,
            ..Default::default()
        };
        let mut args = args.iter();
        let mut seen = std::collections::BTreeSet::new();
        while let Some(flag) = args.next() {
            if !seen.insert(flag.as_str()) {
                return Err("duplicate option".into());
            }
            let mut next = || {
                args.next()
                    .filter(|s| !s.is_empty() && !s.starts_with("--"))
                    .ok_or("missing option value")
            };
            match flag.as_str() {
                "--wide" => opt.wide = true,
                "--leo" => {}
                "--any-name" => opt.any_name = true,
                "--db" => opt.db = Some(next()?.into()),
                "--out" => opt.out = Some(next()?.into()),
                "--limit" => opt.limit = next()?.parse()?,
                "--fields" => {
                    for k in next()?.split(',') {
                        let key = CATALOGUE_FIELDS
                            .iter()
                            .find(|f| f.key == k && f.projection.is_some())
                            .ok_or("unknown projected field")?
                            .key;
                        if opt.fields.contains(&key) {
                            return Err("duplicate field".into());
                        }
                        opt.fields.push(key);
                    }
                }
                _ => return Err("unknown supplement-candidates option".into()),
            }
        }
        if opt.db.is_some() && !seen.contains("--leo") {
            opt.wide = true
        }
        if opt.limit > 10000
            || (opt.wide && (seen.contains("--leo") || !opt.fields.is_empty() || opt.any_name))
        {
            return Err("expected [--wide | --leo [--fields keys] [--any-name]] [--db path] [--limit 0..10000] [--out new.json]".into());
        }
        Ok(opt)
    }
}

#[derive(Default, Serialize)]
struct Queue {
    payloads: u64,
    debris: u64,
    conflicting_decay: u64,
    by_field: BTreeMap<&'static str, u64>,
    with_gaps: u64,
    eligible: u64,
    #[serde(skip)]
    ranked: BTreeMap<(i64, Reverse<i64>, u32), Candidate>,
}
impl Queue {
    fn push(
        &mut self,
        c: Candidate,
        date_query: &mut rusqlite::Statement<'_>,
        opt: &Options,
        now: i64,
    ) -> Result<()> {
        self.payloads += 1;
        if c.missing.is_empty() {
            return Ok(());
        }
        self.with_gaps += 1;
        for &key in &c.missing {
            *self.by_field.entry(key).or_default() += 1
        }
        if !opt.any_name && !c.name.as_deref().is_some_and(documented) {
            return Ok(());
        }
        self.eligible += 1;
        if opt.limit == 0 {
            return Ok(());
        }
        let date: Option<i64> = date_query.query_row([&c.launch_date], |r| r.get(0))?;
        let score = date.map_or(i64::MAX, |seconds| {
            let age = now - seconds * 1000;
            const MONTH: i64 = 30_440 * 86_400;
            if age < 3 * MONTH {
                1_000_000 * MONTH + 10 * (3 * MONTH - age)
            } else if age > 60 * MONTH {
                100_000 * MONTH + 10 * (age - 60 * MONTH)
            } else {
                (age - 18 * MONTH).abs()
            }
        });
        self.ranked
            .insert((score, Reverse(date.unwrap_or(i64::MIN)), c.norad_id), c);
        if self.ranked.len() > opt.limit {
            self.ranked.pop_last();
        }
        Ok(())
    }
}
fn export(path: &Path, rows: &[Candidate]) -> Result<()> {
    if path.extension().and_then(|s| s.to_str()) != Some("json") {
        return Err("expected new .json output".into());
    }
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut temp, rows)?;
    temp.persist_noclobber(path)?;
    Ok(())
}
pub(crate) fn run(args: &[String]) -> Result<Value> {
    let opt = Options::parse(args)?;
    let path = match &opt.db {
        Some(p) => p.clone(),
        None if opt.wide => crate::wide_build::path(),
        None => diagnostics::Settings::load()?.database(),
    };
    let mut db = diagnostics::open(&path)?;
    let tx = db.transaction()?;
    let mut queue = Queue::default();
    let now = crate::store::now_ms()?;
    let tables = if opt.wide {
        input::wide(&tx, &mut queue, &opt, now)?;
        Value::Null
    } else {
        input::leo(&tx, &mut queue, &opt, now)?
    };
    tx.commit()?;
    let rows = std::mem::take(&mut queue.ranked)
        .into_values()
        .collect::<Vec<_>>();
    if let Some(path) = &opt.out {
        export(path, &rows)?
    }
    Ok(
        json!({"scope":if opt.wide{"historical_wide"}else{"union_leo"},"tables":tables,"counts":queue,"selected":rows,
        "targets":if opt.fields.is_empty(){&TARGETS[..]}else{&opt.fields},"any_name":opt.any_name,
        "mass_group":!opt.wide && opt.fields.is_empty()}),
    )
}
