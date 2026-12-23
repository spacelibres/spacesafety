//! Read only registered catalogue columns. No schema migrations or raw feeds.
use crate::{Result, diagnostics, wide_build};
use rusqlite::{Connection, types::ValueRef};
use serde_json::{Value, json};
use spacesafety::catalogue::{
    CATALOGUE_FIELDS, CatalogueField,
    fusion::{self, Record},
};
use std::collections::{BTreeMap, BTreeSet};

fn text(value: ValueRef<'_>) -> Result<Option<String>> {
    Ok(match value {
        ValueRef::Null => None,
        ValueRef::Integer(n) => Some(n.to_string()),
        ValueRef::Real(n) if n.is_finite() => Some(n.to_string()),
        ValueRef::Text(s) if s.len() <= 1024 * 1024 => Some(std::str::from_utf8(s)?.to_owned()),
        _ => return Err("invalid catalogue cell".into()),
    })
}
type Fields = Vec<&'static CatalogueField>;
fn tables() -> BTreeMap<&'static str, Fields> {
    let mut out = BTreeMap::<_, Fields>::new();
    for f in CATALOGUE_FIELDS {
        if let Some((table, _)) = f.projection {
            out.entry(table).or_default().push(f);
        }
    }
    out
}

fn read(
    db: &Connection,
    id: u32,
    columns: &BTreeMap<&'static str, Fields>,
) -> Result<(Vec<Record>, Value)> {
    let mut rows = Vec::new();
    let mut inventory = json!({});
    for (&table, defs) in columns {
        if !db.table_exists(None, table)? {
            inventory[table] = json!({"state":"missing_table"});
            continue;
        }
        let query = db.prepare(&format!("SELECT * FROM main.{table} LIMIT 0"))?;
        let available = query.column_names();
        let (fields, missing): (Fields, Fields) = defs
            .iter()
            .copied()
            .partition(|f| available.contains(&f.projection.unwrap().1));
        let mut names = fields
            .iter()
            .map(|f| f.projection.unwrap().1)
            .collect::<Vec<_>>();
        let stamp = ["updated_at", "fetched_at"]
            .into_iter()
            .find(|c| available.contains(c))
            .unwrap_or("NULL");
        names.push(stamp);
        let filter = match table {
            "sb_status" if !db.table_exists(None, "sb_reference")? => {
                inventory[table] = json!({"state":"missing_reference"});
                continue;
            }
            "sb_status" => {
                "spacebook_id IN (SELECT comspoc_id FROM main.sb_reference WHERE norad_id=?)"
            }
            "sb_catalogue" => "norad=?",
            _ => "norad_id=?",
        };
        let sql = format!(
            "SELECT {} FROM main.{table} WHERE {filter} ORDER BY rowid LIMIT 65",
            names.join(",")
        );
        let mut stmt = db.prepare(&sql)?;
        let mut cursor = stmt.query([id])?;
        let mut count = 0;
        while let Some(row) = cursor.next()? {
            count += 1;
            if count > 64 {
                return Err("excessive duplicate catalogue rows".into());
            }
            let mut values = BTreeMap::new();
            for (i, f) in fields.iter().enumerate() {
                if let Some(s) = text(row.get_ref(i)?)? {
                    values.insert(f.key, s);
                }
            }
            rows.push(Record {
                table,
                values,
                observed_at: text(row.get_ref(fields.len())?)?,
            });
        }
        inventory[table] = json!({"state":if count==0{"no_match"}else{"observed"},"rows":count,"missing_columns":missing.iter().map(|f|f.projection.unwrap().1).collect::<Vec<_>>()});
    }
    Ok((rows, inventory))
}

// Translate only equivalent fields. Legacy mass/HBR/area slots may mix meanings.
fn preference(key: &str, source: &str) -> Option<&'static str> {
    match (source, key) {
        ("spacetrack", _) => Some("space_track_satcat"),
        ("discos", "decay_date") | ("keeptrack", "mass_kg") => None,
        ("discos", _) => Some("discos_objects"),
        ("keeptrack", _) => Some("keeptrack_object"),
        ("sbsup", _) => Some("satcat"),
        ("spacebook", "manufacturer" | "bus" | "dry_mass_kg" | "length_m") => {
            Some("object_launch_info")
        }
        ("spacebook", "ballistic_coefficient") => Some("object_physics"),
        ("spacebook", "name" | "cospar_id") => Some("sb_details"),
        _ => None,
    }
}
fn choices(wide: Option<&Connection>, id: u32) -> Result<BTreeMap<String, String>> {
    let Some(w) = wide else {
        return Ok(BTreeMap::new());
    };
    if !w.table_exists(None, "wide_override")? {
        return Ok(BTreeMap::new());
    }
    let mut q = w.prepare("SELECT field,source FROM wide_override WHERE id=?")?;
    Ok(q.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}
pub(crate) fn lookup(db: &Connection, wide: Option<&Connection>, id: u32) -> Result<Value> {
    if !(1..=999999999).contains(&id) {
        return Err("invalid NORAD number".into());
    }
    let columns = tables();
    let tx = db.unchecked_transaction()?;
    let (records, inventory) = read(&tx, id, &columns)?;
    tx.commit()?;
    if records.is_empty() {
        return Err("catalogue object not found".into());
    }
    let choices = choices(wide, id)?;
    let preferences = choices
        .iter()
        .filter_map(|(key, source)| preference(key, source).map(|t| (key.clone(), t.to_owned())))
        .collect();
    let object = fusion::fuse(id, records, &preferences)?;
    let mut fields = json!({});
    let mut unused = choices;
    let mut selected = 0;
    let mut differing = 0;
    let mut providers = BTreeSet::new();
    for (&key, field) in &object.fields {
        if field.manual {
            unused.remove(key);
        }
        let mut evidence = Vec::new();
        let mut unit = None;
        for c in &field.candidates {
            let r = &object.records[c.record];
            let def = columns[r.table]
                .iter()
                .find(|f| f.key == key)
                .ok_or("unregistered claim")?;
            unit = def.unit();
            evidence.push(json!({"record_index":c.record,"table":r.table,"feed":def.feed,"path":def.path,"column":def.projection.unwrap().1,"provider":r.provider(),"value":r.values[key],"observed_at":r.observed_at,"excluded":c.excluded}));
        }
        let index = field
            .selected
            .and_then(|i| field.candidates.iter().position(|c| c.record == i));
        if let Some(i) = field.selected {
            selected += 1;
            providers.insert(object.records[i].provider());
        }
        if field.differs {
            differing += 1;
        }
        let reason = if index.is_none() {
            "excluded"
        } else if field.manual {
            "manual"
        } else if field
            .candidates
            .iter()
            .filter(|c| c.excluded.is_none())
            .count()
            == 1
        {
            "single"
        } else {
            "priority"
        };
        fields[key] = json!({"value":object.value(key),"unit":unit,"selected_index":index,"reason":reason,"differs":field.differs,"evidence":evidence});
    }
    Ok(
        json!({"norad_id":id,"selected_fields":selected,"differing_fields":differing,"selected_providers":providers,"quarantine":object.quarantine,"unused_preferences":unused,"tables":inventory,"fields":fields}),
    )
}
pub(crate) fn run(args: &[String]) -> Result<Value> {
    let [raw] = args else {
        return Err("expected catalogue-object NORAD".into());
    };
    if !raw.bytes().all(|c| c.is_ascii_digit()) {
        return Err("invalid NORAD number".into());
    }
    let db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    let path = wide_build::path();
    let wide = if path.try_exists()? || std::env::var_os("SPACE_SAFETY_WIDE_DB").is_some() {
        Some(diagnostics::open(&path)?)
    } else {
        None
    };
    lookup(&db, wide.as_ref(), raw.parse()?)
}
#[cfg(test)]
mod tests;
