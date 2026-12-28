//! Streaming read-only source comparison, with bounded detail retention.
use crate::{Result, diagnostics};
use rusqlite::{Connection, OptionalExtension, Transaction};
use serde_json::{Value, json};
use spacesafety_catalogue::{
    Options, fusion,
    query::{
        self,
        elements::{Evidence, Reader},
    },
    scan_snapshot,
};
use spacesafety_gp::{
    agreement::{self, Comparison, Context, Input, Verdict},
    chrono::{DateTime, Utc},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::ControlFlow,
};
mod arcs;
mod book_tle;
mod historical;
mod summary;
#[cfg(test)]
mod tests;

#[derive(Default)]
struct Selection {
    tle: bool,
    operator_arcs: bool,
    ids: Option<Vec<u32>>,
    sample: Option<usize>,
    verbose: bool,
    leo: bool,
}
impl Selection {
    fn parse(args: &[String]) -> Result<Self> {
        let mut out = Self::default();
        let mut args = args.iter();
        while let Some(s) = args.next() {
            let free = out.ids.is_none() && out.sample.is_none();
            match s.as_str() {
                "--spacebook-tle" if !out.tle => out.tle = true,
                "--verbose" if !out.verbose => out.verbose = true,
                "--operator-arcs" if !out.operator_arcs => out.operator_arcs = true,
                "--leo" if !out.leo && out.ids.is_none() => out.leo = true,
                "--all" if free => out.sample = Some(usize::MAX),
                "--sample" if free => {
                    let count = args.next().ok_or("missing sample")?.parse()?;
                    if count == 0 {
                        return Err("positive sample size required".into());
                    }
                    out.sample = Some(count);
                }
                "--norad" if free && !out.leo => {
                    let mut ids = Vec::new();
                    let mut seen = BTreeSet::new();
                    for x in args.next().ok_or("missing ids")?.split(',') {
                        let n = x.trim().parse::<u32>()?;
                        if !(1..=999999999).contains(&n) || !seen.insert(n) {
                            return Err("expected distinct NORAD numbers".into());
                        }
                        ids.push(n);
                    }
                    out.ids = Some(ids);
                }
                _ => {
                    return Err(
                        "expected sources-compare [--spacebook-tle] [--operator-arcs] [--norad IDs | [--leo] [--all | --sample N]] [--verbose]"
                            .into(),
                    );
                }
            }
        }
        Ok(out)
    }
}

fn shared(db: &Connection) -> Result<Vec<u32>> {
    let mut sets = Vec::new();
    for (table, key, label) in [
        ("space_track_omm", "norad_id", "'space-track'"),
        ("sb_omm", "norad", "'spacebook-omm'"),
        ("ct_gp", "norad", "'celestrak'"),
        ("object_sources", "norad_id", "source_id"),
    ] {
        if db.table_exists(None, table)? {
            let table=if table=="ct_gp" && db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='view' AND name='ct_all_gp')",[],|r|r.get(0))?{"ct_all_gp"}else{table};
            sets.push(format!(
                "SELECT {key} AS n,{label} AS provider FROM main.{table}"
            ));
        }
    }
    if historical::has_selected(db)? {
        sets.push("SELECT o.norad_id,'operator_ephemeris' FROM main.objects o JOIN main.catalog c ON c.object_id=o.id WHERE c.state_source='operator_ephemeris'".into());
    }
    if sets.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT n FROM ({}) WHERE n BETWEEN 1 AND 999999999 GROUP BY n HAVING COUNT(DISTINCT provider)>1 ORDER BY n",
        sets.join(" UNION ALL ")
    );
    Ok(db
        .prepare(&sql)?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

#[derive(Default)]
struct Sources {
    arc: Option<arcs::Trace>,
    items: BTreeMap<String, Input>,
    rejected: BTreeMap<String, &'static str>,
}
impl Sources {
    fn evidence(&mut self, name: &str, e: Evidence) {
        if let Some(g) = e.elements {
            self.items.insert(name.into(), Input::Elements(g));
        } else if !matches!(e.state, "no_match" | "missing_table") {
            self.reject(name, e.state)
        }
    }
    fn reject(&mut self, name: &str, why: &'static str) {
        self.rejected.insert(name.into(), why);
        self.items.insert(name.into(), Input::Unavailable);
    }
    fn inputs(&self) -> Vec<(&str, Input)> {
        self.items.iter().map(|(n, x)| (n.as_str(), *x)).collect()
    }
}

fn process(
    db: &Transaction<'_>,
    reader: &mut Reader<'_>,
    id: u32,
    object: Option<&fusion::Object>,
    extra: Option<&book_tle::Archives>,
    files: crate::feeds::FileStore,
    out: &mut summary::Summary,
) -> Result<()> {
    let mut sources = Sources::default();
    let (context, decay) = historical::context(db, id)?;
    if decay || object.is_some_and(|o| o.value("decay_date").is_some()) {
        sources.rejected.insert("object".into(), "decay_reported");
    } else {
        if let Some(o) = object {
            let gp = reader.read(o)?;
            sources.evidence("space-track", gp.track);
            sources.evidence("spacebook-omm", gp.spacebook);
            sources.evidence("celestrak", reader.public_reference(o)?);
        }
        if let Some(archives) = extra {
            archives.append(id, object, &mut sources);
        }
        historical::append(db, id, object, &mut sources, files, out.arcs.is_some())?;
    }
    if let Some(arcs) = &mut out.arcs {
        arcs.add(id, &mut sources);
    }
    let mut report = agreement::compare(id.into(), &sources.inputs(), context)
        .map_err(|_| "invalid source comparison")?;
    for entry in &mut report.entries {
        if let Some(reason) = sources.rejected.get(&entry.source_id) {
            entry.status = reason;
        }
    }
    out.add(report, sources.rejected.get("object").copied());
    Ok(())
}

fn audit(tx: &Transaction<'_>, opt: Selection) -> Result<Value> {
    let files = if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='orbits')",
        [],
        |row| row.get(0),
    )? {
        crate::feeds::FileStore::Orbits
    } else {
        crate::feeds::FileStore::Main
    };
    let shared_ids = shared(tx)?;
    let mut all = if opt.operator_arcs {
        arcs::selected(tx)?.into_iter().collect::<Vec<_>>()
    } else {
        shared_ids.clone()
    };
    if opt.leo {
        let ids = spacesafety_catalogue::leo_ids(tx)?;
        all.retain(|n| ids.contains(n));
    }
    let shared_count = if opt.operator_arcs {
        all.iter()
            .filter(|n| shared_ids.binary_search(n).is_ok())
            .count()
    } else {
        all.len()
    };
    let stride = all.len().div_ceil(opt.sample.unwrap_or(2000)).max(1);
    let ids = opt
        .ids
        .unwrap_or_else(|| all.iter().copied().step_by(stride).collect());
    if ids.is_empty() {
        return Err("no shared objects in the local source snapshot".into());
    }
    let archives = opt
        .tle
        .then(|| book_tle::Archives::open(std::path::Path::new("data/archive"), &ids))
        .transpose()?;
    let mut reader = Reader::new(tx)?;
    let mut out = summary::Summary::new(opt.verbose);
    if opt.operator_arcs {
        out.arcs = Some(arcs::Summary::default());
    }
    if ids.len() > 256
        && (tx.table_exists(None, "space_track_satcat")?
            || tx.table_exists(None, "sb_catalogue")?)
    {
        let mut remaining = ids.iter().copied().collect::<BTreeSet<_>>();
        let options = Options {
            scope: if opt.leo {
                spacesafety_catalogue::Scope::Leo
            } else {
                spacesafety_catalogue::Scope::All
            },
            ..Default::default()
        };
        scan_snapshot(tx, options, |entry| {
            let id = entry.object.norad_id;
            if remaining.remove(&id) {
                process(
                    tx,
                    &mut reader,
                    id,
                    Some(entry.object),
                    archives.as_ref(),
                    files,
                    &mut out,
                )?;
            }
            Ok(if remaining.is_empty() {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            })
        })?;
        for id in remaining {
            process(
                tx,
                &mut reader,
                id,
                None,
                archives.as_ref(),
                files,
                &mut out,
            )?;
        }
    } else {
        for &id in &ids {
            let object = query::identity(tx, id)?;
            process(
                tx,
                &mut reader,
                id,
                object.as_ref(),
                archives.as_ref(),
                files,
                &mut out,
            )?;
        }
    }
    let arcs = out.arcs.take();
    let mut result = out.finish(shared_count);
    if let Some(archives) = archives {
        result["spacebook_tle"] = archives.report();
    }
    if let Some(arcs) = arcs {
        result["operator_arcs"] = serde_json::to_value(arcs)?;
        result["operator_arcs"]["candidates"] = json!(all.len());
    }
    result["scope"] = json!(if opt.leo { "leo" } else { "all" });
    Ok(result)
}

fn open_snapshot(settings: &diagnostics::Settings) -> Result<Connection> {
    let base = settings.database();
    let db = diagnostics::open(&base)?;
    let dir = settings.get("SPACE_SAFETY_DATA_DIR");
    if dir.is_some() || settings.get("SPACE_SAFETY_BASE_DB").is_some() {
        let path = settings
            .get("SPACE_SAFETY_ORBIT_DB")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(dir.as_deref().unwrap_or("data"))
                    .join("spacesafety-orbits.sqlite")
            })
            .canonicalize()
            .map_err(|_| "orbit store not attached: cannot resolve configured path")?;
        if path == base.canonicalize()? || !path.is_file() {
            return Err("expected distinct orbit database".into());
        }
        db.execute(
            "ATTACH DATABASE ?1 AS orbits",
            [path.to_str().ok_or("invalid orbit path")?],
        )?;
        if !db.is_readonly("orbits")? || !db.table_exists(Some("orbits"), "trajectory_files")? {
            return Err("expected read-only trajectory store".into());
        }
        // SQLite resolves a missing unqualified base table against attached
        // schemas. A misplaced base file must never supply identities or ACLs.
        if db.query_row("SELECT EXISTS(SELECT 1 FROM orbits.sqlite_schema WHERE type IN ('view','table') AND lower(name) IN
            ('objects','trajectories','catalog','object_sources','itc_origins','space_track_satcat','sb_catalogue','ct_satcat','satcat','space_track_gp','space_track_omm','sb_omm','ct_gp','ct_all_gp'))",[],|r| r.get::<_,bool>(0))?{
            return Err("unexpected base tables in orbit store".into())
        }
        db.prepare("SELECT trajectory_id,file_text FROM orbits.trajectory_files LIMIT 0")?;
    }
    Ok(db)
}

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let opt = Selection::parse(args)?;
    let mut db = open_snapshot(&diagnostics::Settings::load()?)?;
    let tx = db.transaction()?;
    let result = audit(&tx, opt)?;
    tx.commit()?;
    Ok(result)
}
