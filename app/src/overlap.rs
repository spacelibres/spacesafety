//! Read-only diagnostics for the historical wide and legacy catalogue contracts.
//! Current object membership is reported by catalogue-coverage.
use crate::{Result, diagnostics, wide_build};
use rusqlite::{Connection, types::ValueRef};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use wide_build::schema::{FIELDS, WIDE};
mod contribution;
#[cfg(test)]
mod tests;

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let (path, wide_mode) = match args {
        [s] if s == "--wide" => (wide_build::path(), true),
        [s] if s == "--legacy" => (diagnostics::Settings::load()?.database(), false),
        _ => return Err("expected catalogue-overlap --wide|--legacy".into()),
    };
    let mut db = diagnostics::open(&path)?;
    let tx = db.transaction()?;
    let report = if wide_mode { wide(&tx)? } else { legacy(&tx)? };
    tx.commit()?;
    Ok(report)
}

fn legacy(db: &Connection) -> Result<Value> {
    // NOT IN would drop every object when a single DISCOS row has no number.
    let sql =
        "SELECT norad_id,name,launch_date IS NOT NULL OR owner IS NOT NULL,tle_epoch IS NOT NULL
        FROM main.keeptrack_object k WHERE k.norad_id>0
        AND NOT EXISTS(SELECT 1 FROM main.space_track_satcat WHERE norad_id=k.norad_id)
        AND NOT EXISTS(SELECT 1 FROM main.satcat WHERE norad_id=k.norad_id)
        AND NOT EXISTS(SELECT 1 FROM main.discos_objects WHERE norad_id=k.norad_id)
        ORDER BY k.norad_id";
    let mut stmt = db.prepare(sql)?;
    let mut rows = stmt.query([])?;
    let mut bins = BTreeMap::new();
    let mut categories = BTreeMap::new();
    let mut names = BTreeMap::new();
    let (mut total, mut epochs, mut objects) = (0u64, 0u64, 0u64);
    let mut last = 0i64;
    while let Some(r) = rows.next()? {
        let n: i64 = r.get(0)?;
        let name: Option<String> = r.get(1)?;
        let category = match (r.get::<_, bool>(2)?, name.as_deref()) {
            (true, _) => "launch_or_owner",
            (_, None) => "no_name_launch_owner",
            (_, Some("UNKNOWN" | "TBA - TO BE ASSIGNED" | "UNKNOWN OBJECT")) => "placeholder",
            _ => "name_only",
        };
        total += 1;
        objects += u64::from(n != last);
        last = n;
        epochs += u64::from(r.get::<_, bool>(3)?);
        *bins.entry(n / 10000 * 10000).or_insert(0u64) += 1;
        *categories.entry(category).or_insert(0u64) += 1;
        *names.entry(name).or_insert(0u64) += 1;
    }
    let mut names = names.into_iter().collect::<Vec<_>>();
    names.sort_by_key(|v| std::cmp::Reverse(v.1));
    names.truncate(8);
    Ok(
        json!({"basis":"legacy_satcat","rows":total,"objects":objects,"with_tle_epoch":epochs,"categories":categories,"top_names":names,"ranges":bins}),
    )
}

fn sample(v: ValueRef<'_>) -> Result<Value> {
    Ok(match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => json!(n),
        ValueRef::Real(n) if n.is_finite() => json!(n),
        ValueRef::Text(b) => json!(
            std::str::from_utf8(b)?
                .chars()
                .take(128)
                .collect::<String>()
        ),
        _ => return Err("invalid wide cell".into()),
    })
}

fn wide(db: &Connection) -> Result<Value> {
    let columns = FIELDS
        .iter()
        .flat_map(|k| WIDE.map(|s| format!("{k}__{s}")))
        .collect::<Vec<_>>();
    let mut stmt = db.prepare(&format!(
        "SELECT norad_id,{} FROM main.catalogue_wide ORDER BY norad_id",
        columns.join(",")
    ))?;
    let mut rows = stmt.query([])?;
    let mut counts = BTreeMap::new();
    let mut only = BTreeMap::new();
    let mut examples = BTreeMap::new();
    for s in WIDE {
        counts.insert(s, 0u64);
    }
    for &s in &WIDE[..4] {
        only.insert(s, 0u64);
        examples.insert(s, Vec::new());
    }
    let mut histogram = [0u64; 5];
    let mut kt_columns = BTreeMap::new();
    let (mut kt_samples, mut unexplained) = (Vec::new(), Vec::new());
    let (mut explained, mut other) = (0u64, 0u64);
    let mut contribution = contribution::Stats::default();
    let mut last = 0i64;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        if id <= last {
            return Err("invalid or duplicate wide identifier".into());
        }
        last = id;
        let mut present = [false; 5];
        let mut values = [[ValueRef::Null; 5]; 26];
        for (i, fields) in values.iter_mut().enumerate() {
            for (j, v) in fields.iter_mut().enumerate() {
                *v = r.get_ref(1 + i * WIDE.len() + j)?;
                present[j] |= !matches!(v, ValueRef::Null);
            }
        }
        for (s, yes) in WIDE.into_iter().zip(present) {
            *counts.get_mut(s).unwrap() += u64::from(yes);
        }
        let n = present[..4].iter().filter(|v| **v).count();
        histogram[n] += 1;
        let analyst = !matches!(values[0][4], ValueRef::Null);
        other += u64::from(analyst && n > 0);
        contribution.add(id, &values)?;
        if n != 1 {
            continue;
        }
        let j = present.iter().position(|v| *v).unwrap();
        let site = WIDE[j];
        let count = only.get_mut(site).unwrap();
        *count += 1;
        if *count <= 5 {
            let mut row = json!({"norad_id":id});
            for i in 0..6 {
                row[FIELDS[i]] = sample(values[i][j])?;
            }
            examples.get_mut(site).unwrap().push(row);
        }
        if site != "keeptrack" {
            continue;
        }
        explained += u64::from(analyst);
        let mut row = json!({"norad_id":id});
        for (key, field) in FIELDS.into_iter().zip(values) {
            if !matches!(field[j], ValueRef::Null) {
                *kt_columns.entry(key).or_insert(0u64) += 1;
                if *count <= 12 {
                    row[key] = sample(field[j])?;
                }
            }
        }
        if *count <= 12 {
            kt_samples.push(row);
        }
        if !analyst && unexplained.len() < 20 {
            let mut row = json!({"norad_id":id});
            for (i, key) in FIELDS.iter().enumerate() {
                if matches!(*key, "name" | "manufacturer" | "mass_kg" | "diameter_m") {
                    row[*key] = sample(values[i][j])?;
                }
            }
            unexplained.push(row);
        }
    }
    Ok(
        json!({"basis":"historical_wide","objects":histogram.iter().sum::<u64>(),"sources":counts,"source_count":histogram,
        "exclusive":only,"samples":examples,"analysts_with_primary":other,
        "keeptrack_only":{"fields":kt_columns,"samples":kt_samples,"with_analyst_name":explained,
        "without_analyst_name":only["keeptrack"]-explained,"unexplained_samples":unexplained},"contribution":contribution.report()}),
    )
}
