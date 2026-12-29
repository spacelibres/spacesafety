//! Input-only fusion, plus optional host-selected read-only catalogue access.
use crate::tools::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use spacesafety::catalogue::fusion::{self, Record};
#[cfg(feature = "catalogue")]
use spacesafety_catalogue::query;
use spacesafety_catalogue::report;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    norad_id: u32,
    records: Vec<Row>,
    #[serde(default)]
    preferences: BTreeMap<String, String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    table: String,
    observed_at: Option<String>,
    values: BTreeMap<String, Value>,
}
fn bounded(value: Value) -> Result<Value> {
    if serde_json::to_vec(&value)?.len() > 384 * 1024 {
        return Err("Catalogue response too large".into());
    }
    Ok(value)
}
pub(super) fn fuse(args: Value) -> Result<Value> {
    let input: Input = serde_json::from_value(args).map_err(|_| "Invalid catalogue arguments")?;
    if !(1..=64).contains(&input.records.len()) || input.preferences.len() > 128 {
        return Err("Invalid catalogue limits".into());
    }
    let columns = report::tables();
    let mut records = Vec::new();
    let mut counts = BTreeMap::new();
    for row in input.records {
        let (&table, defs) = columns
            .get_key_value(row.table.as_str())
            .ok_or("Unknown catalogue table")?;
        if row.observed_at.as_ref().is_some_and(|s| s.len() > 96) {
            return Err("Invalid observed_at".into());
        }
        let mut values = BTreeMap::new();
        for (name, value) in row.values {
            let key = defs
                .iter()
                .find(|f| f.key == name)
                .ok_or("Unknown catalogue field")?
                .key;
            let text = match value {
                Value::Null => continue,
                Value::Number(n) => n.to_string(),
                Value::Bool(v) if key.starts_with("has_") => u8::from(v).to_string(),
                Value::String(s) if s.len() <= 8192 => s,
                _ => return Err("Invalid catalogue scalar".into()),
            };
            values.insert(key, text);
        }
        *counts.entry(table).or_insert(0usize) += 1;
        records.push(Record {
            table,
            values,
            observed_at: row.observed_at,
        });
    }
    for (key, table) in &input.preferences {
        if !columns
            .get(table.as_str())
            .is_some_and(|fields| fields.iter().any(|f| f.key == key))
        {
            return Err("Invalid preference".into());
        }
    }
    let inventory = counts
        .into_iter()
        .map(|(table, rows)| (table.to_string(), json!({"state":"supplied","rows":rows})))
        .collect();
    let object = fusion::fuse(input.norad_id, records, &input.preferences)?;
    bounded(report::render(
        object,
        Value::Object(inventory),
        input.preferences,
        &columns,
        &|_| true,
    )?)
}

pub(super) fn enabled() -> bool {
    cfg!(feature = "catalogue")
        && std::env::var_os("SPACE_SAFETY_MCP_DB")
            .is_some_and(|p| std::path::Path::new(&p).is_absolute())
}
#[cfg(feature = "catalogue")]
pub(super) fn assessment(args: Value) -> Result<Value> {
    let preview = args == json!({"preview":true});
    let positions = args == json!({"positions":true});
    let norad = if preview || positions || args == json!({}) {
        None
    } else {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Target {
            norad_id: u32,
        }
        let target: Target = serde_json::from_value(args).map_err(|_| "Expected only norad_id")?;
        if !(1..=999999999).contains(&target.norad_id) {
            return Err("Invalid NORAD number".into());
        }
        Some(target.norad_id)
    };
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "Clock unavailable")?
        .as_millis();
    let mut db = database()?;
    let tx = db.transaction().map_err(|_| "Snapshot unavailable")?;
    if positions {
        let value = spacesafety_catalogue::assessment::LeoPositions::read(&tx, ms as i64)
            .map_err(|_| "LEO position comparison unavailable")?;
        return bounded(serde_json::to_value(value)?);
    }
    if preview {
        let value = spacesafety_catalogue::assessment::scene_preview(&tx, ms as i64)
            .map_err(|_| "LEO preview unavailable")?;
        return bounded(serde_json::to_value(value)?);
    }
    if let Some(id) = norad {
        let value = spacesafety_catalogue::assessment::target_review(&tx, ms as i64, id)
            .map_err(|_| "LEO assessment unavailable")?;
        return bounded(serde_json::to_value(value)?);
    }
    let value = spacesafety_catalogue::assessment::read(&tx, ms as i64)
        .map_err(|_| "LEO assessment unavailable")?;
    bounded(serde_json::to_value(value)?)
}
#[cfg(feature = "catalogue")]
pub(super) fn lookup(args: Value) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        norad_id: u32,
    }
    let req: Request = serde_json::from_value(args).map_err(|_| "Expected only norad_id")?;
    if !(1..=999999999).contains(&req.norad_id) {
        return Err("Invalid NORAD number".into());
    }
    lookup_number(req.norad_id)
}
#[cfg(feature = "catalogue")]
fn open(file: std::ffi::OsString) -> Result<rusqlite::Connection> {
    use rusqlite::{Connection, OpenFlags};
    use std::path::PathBuf;
    let path = PathBuf::from(file);
    if !path.is_absolute() || !path.is_file() {
        return Err("Catalogue unavailable".into());
    }
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(std::time::Duration::from_secs(3))?;
    db.execute_batch("PRAGMA query_only=ON;PRAGMA trusted_schema=OFF;")?;
    Ok(db)
}
#[cfg(feature = "catalogue")]
fn database() -> Result<rusqlite::Connection> {
    open(std::env::var_os("SPACE_SAFETY_MCP_DB").ok_or("Catalogue disabled")?)
        .map_err(|_| "Catalogue unavailable".into())
}
#[cfg(feature = "catalogue")]
pub(super) fn source(args: Value) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Key {
        provider: String,
        source_key: String,
        #[serde(default)]
        include_details: bool,
    }
    let key: Key = serde_json::from_value(args).map_err(|_| "Expected provider and source_key")?;
    if !query::source::valid(&key.provider, &key.source_key) {
        return Err("Invalid catalogue source key".into());
    }
    let db = database()?;
    query::source::lookup_source(&db, &key.provider, &key.source_key, key.include_details)
        .map_err(|_| "Catalogue source query failed".into())
}
#[cfg(feature = "catalogue")]
fn lookup_number(norad_id: u32) -> Result<Value> {
    let db = database()?;
    let wide = std::env::var_os("SPACE_SAFETY_MCP_WIDE_DB")
        .map(open)
        .transpose()
        .map_err(|_| "Catalogue preferences unavailable")?;
    let result =
        query::lookup(&db, wide.as_ref(), norad_id).map_err(|e| match e.to_string().as_str() {
            "catalogue object not found" => "Catalogue object not found",
            _ => "Catalogue query failed",
        })?;
    bounded(result)
}
pub(super) fn schema(local: bool) -> Value {
    let mut schema = json!({"type":"object","additionalProperties":false,"required":["norad_id"],"properties":{"norad_id":{"type":"integer","minimum":1,"maximum":999999999}}});
    if !local {
        let tables = report::tables().keys().copied().collect::<Vec<_>>();
        schema["required"] = json!(["norad_id", "records"]);
        schema["properties"]["records"] = json!({"type":"array","minItems":1,"maxItems":64,"items":{"type":"object","required":["table","values"],"additionalProperties":false,"properties":{
            "table":{"type":"string","enum":tables},
            "observed_at":{"type":"string","maxLength":96},
            "values":{"type":"object","description":"Registered semantic keys for this table. Include norad_id for each row except sb_status. Keep duplicate rows separate.","additionalProperties":{"type":["string","integer","number","boolean","null"]}}
        }}});
        schema["properties"]["preferences"] = json!({"type":"object","maxProperties":128,"description":"Semantic key to preferred table, e.g. name to space_track_satcat.","additionalProperties":{"type":"string","enum":tables}});
    }
    schema
}
