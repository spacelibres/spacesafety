//! Snapshot audit. No values or individual identifiers in output.
use super::{
    Result,
    report::{Fields, tables},
};
use crate::diagnostics;
use rusqlite::{Connection, Rows};
use serde_json::{Value, json};
use spacesafety::catalogue::{
    CATALOGUE_FIELDS, Heights, LeoStatus, SatcatEntry,
    fusion::{self, Record},
};
use std::collections::BTreeMap;
mod contributions;
pub(crate) mod elements;
pub(crate) mod hbr;
mod pairs;
pub(crate) mod pending;
mod scan;
mod stats;
pub(crate) mod supplement;
#[cfg(test)]
mod tests;

fn next_status(rows: &mut Rows<'_>) -> Result<Option<(u32, LeoStatus)>> {
    let Some(r) = rows.next()? else {
        return Ok(None);
    };
    let text = |i: usize| -> rusqlite::Result<&str> {
        Ok(r.get_ref(i)?
            .as_str_or_null()
            .map_err(|_| rusqlite::Error::InvalidQuery)?
            .unwrap_or_default())
    };
    let heights = r
        .get::<_, Option<f64>>(4)?
        .zip(r.get::<_, Option<f64>>(5)?)
        .map(|(perigee_km, apogee_km)| Heights {
            perigee_km,
            apogee_km,
        });
    let entry = SatcatEntry {
        center: text(1)?,
        orbit_type: text(2)?,
        decay_date: text(3)?,
        heights,
        ..Default::default()
    };
    Ok(Some((r.get(0)?, entry.leo_status())))
}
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
    let mut inventory = json!({});
    let links = super::query::links::candidates(db, None)?;
    let defs = tables();
    let mut linked = 0u64;
    let mut linked_leo = 0u64;
    let mut reasons = BTreeMap::new();
    let mut plans = scan::plan(db, &mut inventory)?;
    let mut columns = BTreeMap::<_, Vec<_>>::new();
    for plan in &plans {
        for f in &plan.fields {
            columns
                .entry(f.key)
                .or_default()
                .push((f.provider(), f.projection.unwrap().0));
        }
    }
    let mut streams = plans
        .iter_mut()
        .map(scan::Plan::start)
        .collect::<Result<Vec<_>>>()?;
    let has_satcat = db.table_exists(None, "ct_satcat")?;
    let mut sat=db.prepare(if has_satcat{
        "SELECT norad,center,orbit_type,decay,perigee,apogee FROM main.ct_satcat WHERE typeof(norad)='integer' AND norad BETWEEN 1 AND 999999999 ORDER BY norad"
    }else{"SELECT NULL WHERE 0"})?;
    let mut sat_rows = sat.query([])?;
    let mut head = next_status(&mut sat_rows)?;
    let mut all = stats::Group::new(compare);
    let mut leo = stats::Group::new(compare);
    let mut membership = BTreeMap::new();
    let mut outside = BTreeMap::new();
    let preferences = BTreeMap::new();
    let mut last = 0;
    while let Some(id) = streams
        .iter()
        .filter_map(|s| s.head.as_ref().map(|x| x.0))
        .chain(head.map(|x| x.0))
        .min()
    {
        if id <= last {
            return Err("duplicate SATCAT or unordered identifier".into());
        }
        last = id;
        let status = if let Some((n, status)) = head
            && n == id
        {
            head = next_status(&mut sat_rows)?;
            status.code()
        } else {
            "no_satcat"
        };
        let mut records = Vec::new();
        for stream in &mut streams {
            stream.collect_id(id, &mut records)?;
        }
        if records.is_empty() {
            *outside.entry(status).or_insert(0_u64) += 1;
            continue;
        }
        *membership.entry(status).or_insert(0_u64) += 1;
        if pending.is_some() && !links.contains_key(&id) {
            continue;
        }
        let mut object = fusion::fuse(id, records, &preferences)?;
        if let Some(key) = links.get(&id) {
            let (combined, attached) = super::query::links::attach(
                db,
                object,
                key,
                &preferences,
                &defs["keeptrack_object"],
            )?;
            object = combined;
            if attached {
                if let Some(keys) = pending.as_deref_mut() {
                    keys.insert(key.clone());
                }
                linked += 1;
                linked_leo += u64::from(status == LeoStatus::Included.code());
            }
        }
        if pending.is_some() {
            continue;
        }
        if let Some(report) = visit.as_deref_mut() {
            report(&object, status)?;
            continue;
        }
        for (site, reason) in &object.quarantine {
            *reasons
                .entry(site.to_string())
                .or_insert_with(BTreeMap::new)
                .entry(reason.to_string())
                .or_insert(0u64) += 1;
        }
        let views = object.enrichment();
        all.add(&object, &columns, &views);
        if status == LeoStatus::Included.code() {
            leo.add(&object, &columns, &views);
        }
    }
    if pending.is_some() {
        return Ok(Value::Null);
    }
    if let Some(raw) = inventory["keeptrack_object"]["unlinked_rows"].as_u64() {
        inventory["keeptrack_object"]["linked_by_cospar"] = json!(linked);
        inventory["keeptrack_object"]["linked_leo"] = json!(linked_leo);
        inventory["keeptrack_object"]["unlinked_rows"] =
            json!(raw.checked_sub(linked).ok_or("invalid identity count")?);
    }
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
