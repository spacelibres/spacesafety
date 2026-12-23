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

#[path = "elements.rs"]
pub mod elements;
#[path = "links.rs"]
pub(crate) mod links;
#[path = "reference.rs"]
mod reference;
#[path = "source.rs"]
pub mod source;
fn read(
    db: &Connection,
    id: u32,
    columns: &BTreeMap<&'static str, Fields>,
    pending: Option<&str>,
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
            "keeptrack_object" if pending.is_some() => "norad_id=0 AND cospar_id=?",
            "sb_catalogue" => "norad=?",
            _ => "norad_id=?",
        };
        let sql = format!(
            "SELECT {} FROM main.{table} WHERE {filter} ORDER BY rowid LIMIT 65",
            names.join(",")
        );
        let mut stmt = db.prepare(&sql)?;
        let mut cursor = if let Some(key) = pending {
            stmt.query([key])?
        } else {
            stmt.query([id])?
        };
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
pub fn lookup(db: &Connection, wide: Option<&Connection>, id: u32) -> Result<Value> {
    find(db, wide, id)?.ok_or_else(|| "catalogue object not found".into())
}
pub fn find(db: &Connection, wide: Option<&Connection>, id: u32) -> Result<Option<Value>> {
    find_filtered(db, wide, id, &|_| true)
}
pub fn find_filtered(
    db: &Connection,
    wide: Option<&Connection>,
    id: u32,
    include: &dyn Fn(&str) -> bool,
) -> Result<Option<Value>> {
    let Some(resolved) = resolve(db, wide, id, include)? else {
        return Ok(None);
    };
    let Resolved {
        object,
        inventory,
        choices,
        columns,
        gp,
        reference,
        link,
    } = resolved;
    let mut output = report::render(object, inventory, choices, &columns, include)?;
    if let Some(v) = gp {
        output["gp_elements"] = json!(v);
    }
    if let Some(v) = reference {
        output["public_orbit_reference"] = v;
    }
    if !link.is_null() {
        output["identity_link"] = link;
    }
    Ok(Some(output))
}

pub(crate) struct Resolved {
    pub object: fusion::Object,
    inventory: Value,
    choices: BTreeMap<String, String>,
    columns: BTreeMap<&'static str, Fields>,
    pub gp: Option<elements::Report>,
    reference: Option<Value>,
    link: Value,
}

pub(crate) fn resolve(
    db: &Connection,
    wide: Option<&Connection>,
    id: u32,
    include: &dyn Fn(&str) -> bool,
) -> Result<Option<Resolved>> {
    if !(1..=999999999).contains(&id) {
        return Err("invalid NORAD number".into());
    }
    let columns = tables();
    let tx = db
        .is_autocommit()
        .then(|| db.unchecked_transaction())
        .transpose()?;
    let (records, mut inventory) = read(db, id, &columns, None)?;
    if records.is_empty() {
        return Ok(None);
    }
    let choices = choices(wide, id)?;
    let preferences = choices
        .iter()
        .filter_map(|(key, source)| preference(key, source).map(|t| (key.clone(), t.to_owned())))
        .collect();
    let object = fusion::fuse(id, records, &preferences)?;

    let mut link = Value::Null;
    let mut object = object;
    if !object.records.iter().any(|r| r.table == "keeptrack_object")
        && let Some(key) = links::candidates(db, Some(id))?.get(&id)
    {
        let (combined, attached) =
            links::attach(db, object, key, &preferences, &columns["keeptrack_object"])?;
        object = combined;
        if attached {
            inventory["keeptrack_object"]["state"] = json!("linked");
            inventory["keeptrack_object"]["rows"] = json!(1);
            link = json!({"provider":"keeptrack","original_norad_id":0,"cospar_id":key,"confirmed_by":["space_track_satcat","sb_reference","ct_satcat"]});
        }
    }
    let gp = if include("gp_elements") {
        Some(elements::Reader::new(db)?.read(&object)?)
    } else {
        None
    };
    let reference = reference::read_reference(db, &object, include)?;
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok(Some(Resolved {
        object,
        inventory,
        choices,
        columns,
        gp,
        reference,
        link,
    }))
}
