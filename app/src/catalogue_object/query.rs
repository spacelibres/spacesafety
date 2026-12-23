//! Read only registered catalogue columns.
use super::{
    Result,
    report::{self, Fields, tables},
};
use rusqlite::{Connection, types::ValueRef};
use serde_json::{Value, json};
use spacesafety::catalogue::fusion::{self, Record};
use std::collections::BTreeMap;
pub(super) fn text(value: ValueRef<'_>) -> Result<Option<String>> {
    Ok(match value {
        ValueRef::Null => None,
        ValueRef::Integer(n) => Some(n.to_string()),
        ValueRef::Real(n) if n.is_finite() => Some(n.to_string()),
        ValueRef::Text(s) if s.len() <= 1024 * 1024 => Some(std::str::from_utf8(s)?.to_owned()),
        _ => return Err("invalid catalogue cell".into()),
    })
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
    find(db, wide, id)?.ok_or_else(|| "catalogue object not found".into())
}
pub(crate) fn find(db: &Connection, wide: Option<&Connection>, id: u32) -> Result<Option<Value>> {
    if !(1..=999999999).contains(&id) {
        return Err("invalid NORAD number".into());
    }
    let columns = tables();
    let tx = db
        .is_autocommit()
        .then(|| db.unchecked_transaction())
        .transpose()?;
    let (records, inventory) = read(db, id, &columns)?;
    if let Some(tx) = tx {
        tx.commit()?;
    }
    if records.is_empty() {
        return Ok(None);
    }
    let choices = choices(wide, id)?;
    let preferences = choices
        .iter()
        .filter_map(|(key, source)| preference(key, source).map(|t| (key.clone(), t.to_owned())))
        .collect();
    let object = fusion::fuse(id, records, &preferences)?;

    report::render(object, inventory, choices, &columns).map(Some)
}
