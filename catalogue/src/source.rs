//! Direct source rows, with optional same-capture Spacebook child records.
#[path = "source_details.rs"]
mod details;
use super::*;
use rusqlite::types::Value as Param;

pub fn valid(provider: &str, key: &str) -> bool {
    match provider {
        "space-track" => {
            key.bytes().all(|b| b.is_ascii_digit())
                && key.len() <= 9
                && matches!(key.parse::<u32>(), Ok(1..=999_999_999))
        }
        "keeptrack" => {
            fusion::complete_cospar(key)
                || key.strip_prefix("pending:").is_some_and(|s| {
                    s.len() == 64
                        && s.bytes()
                            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                })
        }
        "discos" | "spacebook" => {
            !key.is_empty()
                && key.len() <= 128
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
        }
        _ => false,
    }
}

pub fn lookup_source(
    db: &Connection,
    provider: &str,
    key: &str,
    include_details: bool,
) -> Result<Value> {
    if !valid(provider, key) || (include_details && provider != "spacebook") {
        return Err("invalid catalogue source key".into());
    }
    let specs: &[(&str, &str)] = match provider {
        "space-track" => &[("space_track_satcat", "norad_id")],
        "discos" => &[("discos_objects", "discos_id")],
        "spacebook" => &[
            ("sb_reference", "comspoc_id"),
            ("sb_details", "spacebook_id"),
            ("sb_status", "spacebook_id"),
            ("satcat", "entity_id"),
        ],
        "keeptrack" if key.starts_with("pending:") => &[("keeptrack_pending", "source_key")],
        "keeptrack" => &[("keeptrack_object", "cospar_id")],
        _ => unreachable!(),
    };
    let bind = if provider == "space-track" {
        Param::Integer(key.parse()?)
    } else {
        Param::Text(key.to_owned())
    };
    let _snapshot = db
        .is_autocommit()
        .then(|| db.unchecked_transaction())
        .transpose()?;
    let tx = db;
    let defs = tables();
    let mut records = Vec::new();
    let mut inventory = json!({});
    let mut bytes = 0;
    let children = include_details
        .then_some([
            ("object_physics", "norad_id"),
            ("object_launch_info", "norad_id"),
        ])
        .into_iter()
        .flatten();
    for (table, column) in specs.iter().copied().chain(children) {
        if !tx.table_exists(None, table)? {
            inventory[table] = json!({"state":"missing_table"});
            continue;
        }
        let schema = tx.prepare(&format!("SELECT * FROM main.{table} LIMIT 0"))?;
        let names = schema.column_names();
        if !names.contains(&column) {
            inventory[table] = json!({"state":"missing_identifier"});
            continue;
        }
        let child = matches!(table, "object_physics" | "object_launch_info");
        let child_id;
        let param = if child {
            match details::linked(tx, table, key, &records, &names)? {
                Ok(id) => {
                    child_id = Param::Integer(id);
                    &child_id
                }
                Err(reason) => {
                    inventory[table] = json!({"state":reason});
                    continue;
                }
            }
        } else {
            &bind
        };
        let definition = if table == "keeptrack_pending" {
            "keeptrack_object"
        } else {
            table
        };
        let (fields, missing): (Fields, Fields) = defs[definition]
            .iter()
            .copied()
            .partition(|f| names.contains(&f.projection.unwrap().1));
        let mut cols = fields
            .iter()
            .map(|f| f.projection.unwrap().1)
            .collect::<Vec<_>>();
        cols.push(
            ["updated_at", "fetched_at"]
                .into_iter()
                .find(|n| names.contains(n))
                .unwrap_or("NULL"),
        );
        let mut stmt = tx.prepare(&format!(
            "SELECT {} FROM main.{table} WHERE {column} COLLATE BINARY=? ORDER BY rowid LIMIT 65",
            cols.join(",")
        ))?;
        let mut rows = stmt.query([param])?;
        let start = records.len();
        while let Some(row) = rows.next()? {
            if records.len() >= 64 {
                return Err("too many source records".into());
            }
            let mut values = json!({});
            for (i, f) in fields.iter().enumerate() {
                let value = text(row.get_ref(i)?)?;
                bytes += value.as_ref().map_or(0, String::len);
                if bytes > 384 * 1024 {
                    return Err("source data too large".into());
                }
                values[f.key] = json!({"value":value,"unit":f.unit(),"feed":f.feed,"path":f.path,"column":f.projection.unwrap().1});
                if include_details && let Some(other) = f.detail_equivalent() {
                    values[f.key]["csv_header"] = json!(other.path);
                }
            }
            let stamp = text(row.get_ref(fields.len())?)?;
            if stamp.as_ref().is_some_and(|s| s.len() > 128) {
                return Err("invalid observation stamp".into());
            }
            records.push(json!({"table":table,"observed_at":stamp,"fields":values}));
        }
        let count = records.len() - start;
        inventory[table] = json!({"state":if count==0{"no_match"}else{"observed"},"rows":count,"missing_columns":missing.iter().map(|f|f.projection.unwrap().1).collect::<Vec<_>>()});
        if child {
            inventory[table]["linked_via"] = json!("sb_details");
        }
    }
    let result = json!({"provider":provider,"source_key":key,"usage":"source_review_only","tables":inventory,"records":records});
    if serde_json::to_vec(&result)?.len() > 384 * 1024 {
        return Err("source report too large".into());
    }
    Ok(result)
}
#[test]
fn exact_source_rows_never_fuse() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE keeptrack_object(norad_id,cospar_id,purpose,private);
        INSERT INTO keeptrack_object VALUES(0,'2001-001A','a','private-data'),(3,'2001-001A','b','private-data');
        CREATE TABLE discos_objects(discos_id TEXT,norad_id,name,mass);
        INSERT INTO discos_objects VALUES('abc',NULL,'a',42),('ABC',3,'a',10);
        CREATE TABLE sb_reference(comspoc_id,norad_id);
        INSERT INTO sb_reference VALUES('id1',3);
        CREATE TABLE sb_status(spacebook_id,has_covariance_plot);
        INSERT INTO sb_status VALUES('id1',0);
        PRAGMA query_only=ON;")?;
    let k = lookup_source(&db, "keeptrack", "2001-001A", false)?;
    assert_eq!(k["records"].as_array().unwrap().len(), 2);
    assert_eq!(k["records"][1]["fields"]["purpose"]["value"], "b");
    assert!(!k.to_string().contains("private-data"));
    let d = lookup_source(&db, "discos", "abc", false)?;
    assert_eq!(d["records"].as_array().unwrap().len(), 1);
    assert_eq!(d["records"][0]["fields"]["mass_kg"]["value"], "42");
    assert!(d["records"][0]["fields"]["norad_id"]["value"].is_null());
    assert_eq!(
        lookup_source(&db, "discos", "xyz", false)?["tables"]["discos_objects"]["state"],
        "no_match"
    );
    let b = lookup_source(&db, "spacebook", "id1", false)?;
    assert_eq!(
        b["records"][1]["fields"]["has_covariance_plot"]["value"],
        "0"
    );
    assert_eq!(b["tables"]["sb_details"]["state"], "missing_table");
    for key in ["", "../path", "a'b", "a\nb"] {
        assert!(lookup_source(&db, "discos", key, false).is_err());
    }
    db.execute_batch("PRAGMA query_only=OFF;UPDATE discos_objects SET name=hex(zeroblob(210000))")?;
    assert!(lookup_source(&db, "discos", "abc", false).is_err());
    Ok(())
}
