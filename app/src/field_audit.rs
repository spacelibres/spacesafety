//! Read-only inventory. Never serialize input values into the report.
use crate::{
    Result,
    capture::{self, Shape},
    diagnostics,
    sources_load::latest,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use spacesafety::catalogue::CATALOGUE_FIELDS;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::Path,
};

pub(crate) mod input;
pub(crate) mod verify;
type Counts = BTreeMap<String, u64>;
fn add(counts: &mut Counts, name: &str, present: bool) -> Result<()> {
    if name.is_empty()
        || name.len() > 512
        || name.chars().any(char::is_control)
        || (counts.len() >= 1024 && !counts.contains_key(name))
    {
        return Err("invalid catalogue field".into());
    }
    *counts.entry(name.into()).or_default() += u64::from(present);
    Ok(())
}
fn visit(counts: &mut Counts, path: &str, item: &Value) -> Result<()> {
    if let Some(map) = item.as_object() {
        for (key, value) in map {
            let key = key.replace('\\', "\\\\").replace('.', r"\.");
            let next = if path.is_empty() {
                key
            } else {
                format!("{path}.{key}")
            };
            visit(counts, &next, value)?
        }
        return Ok(());
    }
    add(
        counts,
        path,
        match item {
            Value::Null => false,
            Value::String(v) => !v.trim().is_empty(),
            Value::Array(a) => !a.is_empty(),
            _ => true,
        },
    )
}

fn scan(path: &Path, csv: bool, document: bool) -> Result<(u64, Counts)> {
    scan_with(path, csv, document, None)
}

type Inspect<'a> = dyn FnMut(&Value) -> Result<()> + 'a;
fn scan_with(
    path: &Path,
    csv: bool,
    document: bool,
    mut inspect: Option<&mut Inspect<'_>>,
) -> Result<(u64, Counts)> {
    let mut counts = Counts::new();
    let mut rows = 0;
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if meta.len() > (if csv { 128 } else { 512 }) * 1024 * 1024 {
        return Err("oversized catalogue".into());
    }
    if csv {
        let mut reader = csv::ReaderBuilder::new()
            .trim(csv::Trim::All)
            .from_reader(&file);
        let headers = reader.headers()?.clone();
        for name in &headers {
            if counts.contains_key(name) {
                return Err("duplicate column".into());
            }
            add(&mut counts, name, false)?;
        }
        for record in reader.records() {
            let record = record?;
            if let Some(f) = inspect.as_mut() {
                let row = Value::Object(
                    headers
                        .iter()
                        .zip(&record)
                        .map(|(k, v)| (k.to_owned(), Value::String(v.to_owned())))
                        .collect(),
                );
                f(&row)?;
            }
            for (key, v) in headers.iter().zip(&record) {
                if !v.is_empty() {
                    *counts.get_mut(key).unwrap() += 1
                }
            }
            rows += 1
        }
    } else {
        capture::read(
            &file,
            if document {
                Shape::Document
            } else {
                Shape::Array
            },
            |row| {
                if !row.is_object() {
                    return Err("invalid catalogue row".into());
                }
                if let Some(f) = inspect.as_mut() {
                    f(&row)?;
                }
                rows += 1;
                visit(&mut counts, "", &row)
            },
        )?
    }
    if rows == 0 || counts.is_empty() || meta.modified()? != file.metadata()?.modified()? {
        return Err("empty or changed catalogue".into());
    }
    Ok((rows, counts))
}
fn archive(root: &Path, feed: &str) -> Result<Value> {
    if feed.ends_with("-legacy") {
        return Ok(json!({"state":"local_only"}));
    }
    if feed == "keeptrack-catalogue" {
        return Ok(json!({"state":"not_archived"}));
    }
    let csv = feed.ends_with("-csv");
    let Some(path) = latest(&root.join(feed), if csv { "csv" } else { "json" })? else {
        return Ok(json!({"state":"missing"}));
    };
    let (rows, fields) = scan(&path, csv, feed == "discos-objects")?;
    let unknown = fields
        .keys()
        .filter(|path| {
            !CATALOGUE_FIELDS
                .iter()
                .any(|f| f.feed == feed && f.path == **path)
        })
        .collect::<Vec<_>>();
    Ok(json!({"state":"observed","rows":rows,"nonempty":fields,"unmapped":unknown}))
}
fn table(db: &Connection, name: &str) -> Result<Value> {
    if !db.table_exists(None, name)? {
        return Ok(json!({"state":"missing"}));
    }
    let mut names = db.prepare("SELECT name FROM pragma_table_info(?) ORDER BY cid")?;
    let cols = names
        .query_map([name], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut sql = "SELECT count(*)".to_owned();
    for col in &cols {
        let col = col.replace('"', "\"\"");
        sql.push_str(&format!(",count(nullif(trim(\"{col}\"),''))"));
    }
    let mut counts = BTreeMap::<String, i64>::new();
    let rows = db.query_row(&format!("{sql} FROM main.{name}"), [], |r| {
        for (i, c) in cols.iter().enumerate() {
            counts.insert(c.clone(), r.get(i + 1)?);
        }
        r.get::<_, i64>(0)
    })?;
    let unknown = cols
        .iter()
        .filter(|c| {
            !matches!(c.as_str(), "updated_at" | "fetched_at" | "source_snapshot")
                && !CATALOGUE_FIELDS
                    .iter()
                    .any(|f| f.projection == Some((name, c)))
        })
        .collect::<Vec<_>>();
    Ok(
        json!({"state":if rows==0{"empty"}else{"observed"},"rows":rows,"nonempty":counts,"unmapped":unknown}),
    )
}
pub(crate) fn report(db: &Connection, root: &Path) -> Result<Value> {
    let mut captures = json!({});
    let mut tables = json!({});
    let mut keys = BTreeMap::<&str, Vec<Value>>::new();
    let mut names = BTreeSet::new();
    for f in CATALOGUE_FIELDS {
        if captures.get(f.feed).is_none() {
            captures[f.feed] =
                archive(root, f.feed).map_err(|_| format!("cannot audit {}", f.feed))?;
        }
        if let Some((name, _)) = f.projection {
            names.insert(name);
        }
    }
    let tx = db.unchecked_transaction()?;
    for name in names {
        tables[name] = table(&tx, name)?;
    }
    let direct = input::latest(&tx, &tables)?;
    tx.commit()?;
    let mut providers = BTreeMap::<_, BTreeMap<_, [bool; 3]>>::new();
    for f in CATALOGUE_FIELDS {
        let local = f.audit_projection().map(|(t, c)| &tables[t]["nonempty"][c]);
        let flags = providers
            .entry(f.provider())
            .or_default()
            .entry(f.key)
            .or_default();
        flags[0] |= captures[f.feed]["nonempty"][f.path]
            .as_u64()
            .unwrap_or_default()
            > 0;
        flags[1] |= local.is_some_and(|v| !v.is_null());
        flags[2] |= local.and_then(Value::as_u64).unwrap_or_default() > 0;
        keys.entry(f.key).or_default().push(json!({"feed":f.feed,"path":f.path,"unit":f.unit(),"projection":f.projection,"audit_projection":f.audit_projection(),"local_nonempty":local,"archive_nonempty":captures[f.feed]["nonempty"][f.path]}));
    }
    let mut gaps = json!({});
    for (provider, values) in providers {
        let mut absent = vec![];
        let mut empty = vec![];
        for (key, [raw, column, filled]) in values {
            if raw && !filled {
                if column {
                    empty.push(key)
                } else {
                    absent.push(key)
                }
            }
        }
        gaps[provider] = json!({"no_column":absent,"empty_column":empty});
    }
    Ok(
        json!({"read_only":true,"latest_input":direct,"archive_gaps":gaps,"archives":captures,"tables":tables,"fields":keys,"definitions":CATALOGUE_FIELDS.len()}),
    )
}
pub(crate) fn run() -> Result<Value> {
    let db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    report(&db, Path::new("data/archive"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn inventory() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("spacebook-satcat-details/2026");
        fs::create_dir_all(&dir)?;
        let file = dir.join("a.json");
        fs::write(
            &file,
            r#"[{"noradId":1,"name":"private-value","jMcDowellMsg":{"dryMass":0}},{"noradId":2,"name":" ","extra":false,"jMcDowellMsg":{"dryMass":null}}]"#,
        )?;
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE object_launch_info(dry_mass_kg REAL,other TEXT);INSERT INTO object_launch_info VALUES(0,'private-value'),(12,NULL);PRAGMA query_only=ON")?;
        let result = report(&db, tmp.path())?;
        assert!(!result.to_string().contains("private-value"));
        assert_eq!(
            result["archive_gaps"]["spacebook"]["no_column"],
            json!(["name", "norad_id"])
        );
        let archive = &result["archives"]["spacebook-satcat-details"];
        assert_eq!(archive["unmapped"], json!(["extra"]));
        assert_eq!(archive["nonempty"]["extra"], 1);
        assert_eq!(archive["nonempty"]["jMcDowellMsg.dryMass"], 1);
        assert_eq!(
            result["tables"]["object_launch_info"]["nonempty"]["dry_mass_kg"],
            2
        );
        assert_eq!(
            result["tables"]["object_launch_info"]["unmapped"],
            json!(["other"])
        );
        assert_eq!(result["archives"]["discos-objects"]["state"], "missing");
        fs::write(&file, "[{")?;
        assert!(report(&db, tmp.path()).is_err());
        fs::write(&file, "a,a\n1,2")?;
        assert!(scan(&file, true, false).is_err());
        Ok(())
    }
}
