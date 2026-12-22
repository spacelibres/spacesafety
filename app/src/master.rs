//! Streaming, local catalogue merge. Source tables are read only; the five
//! materialized tables are replaced together, never by separate commits.
use crate::{Result, diagnostics::Settings, store, utc};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
mod identity;
mod inputs;
mod orbits;
mod output;
#[cfg(test)]
mod tests;

#[derive(Default)]
struct Options {
    check: bool,
    report: bool,
    skip: bool,
}
impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut o = Self::default();
        for flag in args {
            match flag.as_str() {
                "--check" if !o.check && !o.report => o.check = true,
                "--report" if !o.report && !o.check => o.report = true,
                "--skip-orbits" if !o.skip => o.skip = true,
                _ => return Err("master-build [--report | --check] [--skip-orbits]".into()),
            }
        }
        Ok(o)
    }
}
pub(crate) fn run(args: &[String]) -> Result<Value> {
    let o = Options::parse(args)?;
    let flags = if o.check || o.report {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let mut db = Connection::open_with_flags(Settings::load()?.database(), flags)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA temp_store=FILE;PRAGMA cache_size=-4096;PRAGMA temp.cache_size=-2048;PRAGMA synchronous=FULL")?;
    let started = std::time::Instant::now();
    let mut result = execute(&mut db, &o, store::now_ms()?)?;
    result["elapsed_ms"] = json!(started.elapsed().as_millis());
    Ok(result)
}

pub(crate) fn scheduled(db: &mut Connection) -> Result<Value> {
    db.execute_batch("PRAGMA temp_store=FILE;PRAGMA cache_size=-4096;PRAGMA temp.cache_size=-2048;PRAGMA synchronous=FULL")?;
    execute(
        db,
        &Options {
            skip: true,
            ..Default::default()
        },
        store::now_ms()?,
    )
}
fn execute(db: &mut Connection, o: &Options, now: i64) -> Result<Value> {
    let write = !o.check && !o.report;
    let tx = db.transaction_with_behavior(if write {
        TransactionBehavior::Immediate
    } else {
        TransactionBehavior::Deferred
    })?;
    if o.report {
        return report(&tx);
    }
    let mut feeds = inputs::Inputs::new(&tx)?;
    let mut orbits = orbits::Orbits::new(&tx)?;
    if write {
        output::prepare(&tx)?
    }
    let result = {
        let mut writer = output::Writer::new(&tx, write, now)?;
        let mut ids = tx.prepare(&feeds.ids)?;
        let mut rows = ids.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let view = feeds.next_view(id)?;
            let (elements, n) = orbits.read(id)?;
            writer.merge(&view, elements.as_ref(), n, o.skip)?;
            if !o.skip
                && elements
                    .as_ref()
                    .and_then(|e| e.motion)
                    .and_then(spacesafety::catalogue::OrbitSummary::from_rev_per_day)
                    .is_none()
                && let Some(snapshot) = orbits.snapshot(id, now)?
            {
                writer.snapshot(id, &snapshot)?;
            }
        }
        writer.finish()?
    };
    drop(feeds);
    drop(orbits);
    if write {
        let actual = report(&tx)?;
        if [
            "objects",
            "claims",
            "elements",
            "conflicts",
            "derived",
            "with_mass",
            "with_area",
            "payloads",
        ]
        .iter()
        .any(|key| actual[*key] != result[*key])
        {
            return Err("incomplete master build".into());
        }
    }
    tx.commit()?;
    Ok(result)
}

fn report(db: &Connection) -> Result<Value> {
    let mut out=db.query_row("SELECT count(*),count(mass_kg),count(cross_section_avg_m2),count(*) FILTER(WHERE object_class='Payload'),
        (SELECT count(*) FROM master_element_set),(SELECT count(*) FROM derived_state),(SELECT count(*) FROM master_conflict),
        (SELECT count(*) FROM object_field_claim) FROM master_object",[],|r|{
            let mut out=json!({"status":"report"});
            for (i,key) in ["objects","with_mass","with_area","payloads","elements","derived","conflicts","claims"].iter().enumerate(){
                out[*key]=json!(r.get::<_,i64>(i)?);
            }
            Ok(out)
        })?;
    let mut kinds=db.prepare("SELECT kind,count(*),count(DISTINCT field) FROM derived_state GROUP BY kind ORDER BY count(*) DESC,kind")?;
    out["derived_kinds"]=json!(kinds.query_map([],|r|Ok(json!({"kind":r.get::<_,String>(0)?,"rows":r.get::<_,i64>(1)?,"fields":r.get::<_,i64>(2)?})))?.collect::<rusqlite::Result<Vec<_>>>()?);
    let mut conflicts=db.prepare("SELECT field,resolution,count(*) FROM master_conflict GROUP BY field,resolution ORDER BY count(*) DESC,field,resolution")?;
    out["conflict_groups"]=json!(conflicts.query_map([],|r|Ok(json!({"field":r.get::<_,String>(0)?,"resolution":r.get::<_,String>(1)?,"rows":r.get::<_,i64>(2)?})))?.collect::<rusqlite::Result<Vec<_>>>()?);
    Ok(out)
}
