//! Snapshot audit. No values or individual identifiers in output.
use super::Result;
use crate::diagnostics;
use rusqlite::Connection;
use serde_json::{Value, json};
use spacesafety::catalogue::{
    CATALOGUE_FIELDS, LeoStatus,
    fusion::{self, Record},
};
use std::collections::BTreeMap;
mod contributions;
pub(crate) mod elements;
pub(crate) mod hbr;
mod pairs;
pub(crate) mod pending;

mod stats;
pub(crate) mod supplement;
#[cfg(test)]
mod tests;

pub(crate) fn run() -> Result<Value> {
    read(None)
}
pub(crate) fn compare(leo: bool) -> Result<Value> {
    read(Some(leo))
}
fn read(scope: Option<bool>) -> Result<Value> {
    let mut db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    let tx = db.transaction()?;
    let result = match scope {
        None => audit(&tx)?,
        Some(leo) => pairs::report(&tx, leo)?,
    };
    tx.commit()?;
    Ok(result)
}
fn audit(db: &Connection) -> Result<Value> {
    scan_objects(db, None, None, false)
}
type Visitor<'a> = dyn FnMut(&fusion::Object, &str) -> Result<()> + 'a;
fn scan_objects(
    db: &Connection,
    mut visit: Option<&mut Visitor<'_>>,
    mut pending: Option<&mut std::collections::BTreeSet<String>>,
    compare: bool,
) -> Result<Value> {
    use spacesafety_catalogue::{Options, Scope, scan_snapshot};
    use std::ops::ControlFlow::Continue;
    let mut all = stats::Group::new(compare);
    let mut leo = stats::Group::new(compare);
    let mut reasons = BTreeMap::new();
    let options = Options {
        scope: if pending.is_some() {
            Scope::Linked
        } else {
            Scope::All
        },
        elements: false,
    };
    let summary = scan_snapshot(db, options, |entry| {
        if let Some(keys) = pending.as_deref_mut() {
            if let Some(key) = entry.linked_cospar {
                keys.insert(key.to_owned());
            }
            return Ok(Continue(()));
        }
        let object = entry.object;
        let status = entry
            .classification
            .map(LeoStatus::code)
            .unwrap_or("no_satcat");
        if let Some(report) = visit.as_deref_mut() {
            report(object, status)?;
            return Ok(Continue(()));
        }
        for (site, reason) in &object.quarantine {
            *reasons
                .entry(site.to_string())
                .or_insert_with(BTreeMap::new)
                .entry(reason.to_string())
                .or_insert(0u64) += 1;
        }
        let views = object.enrichment();
        all.add(object, entry.columns, &views);
        if status == LeoStatus::Included.code() {
            leo.add(object, entry.columns, &views);
        }

        Ok(Continue(()))
    })?;
    if pending.is_some() {
        return Ok(Value::Null);
    }
    let inventory = summary.tables;
    let membership = summary.membership;
    let outside = summary.satcat_only;
    let has_satcat = summary.satcat_present;
    if visit.is_some() {
        return Ok(inventory);
    }
    all.finish();
    leo.finish();
    let unprojected = CATALOGUE_FIELDS
        .iter()
        .filter(|f| f.projection.is_none())
        .map(|f| json!({"feed":f.feed,"path":f.path,"key":f.key}))
        .collect::<Vec<_>>();
    let shared_projections=CATALOGUE_FIELDS.iter().filter(|f|f.projection.is_none()).filter_map(|f|{
        let target=f.detail_equivalent()?;
        Some(json!({"feed":f.feed,"path":f.path,"key":f.key,"target_feed":target.feed,"target_path":target.path,"projection":target.projection?}))
    }).collect::<Vec<_>>();
    Ok(
        json!({"shared_projections":shared_projections,"all":all,"leo":leo,"satcat_present":has_satcat,"membership":membership,
        "satcat_only":outside,"quarantine_reasons":reasons,"tables":inventory,"unprojected":unprojected}),
    )
}
