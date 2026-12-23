//! Reconcile the latest capture against its own projection, never against fused choices.
use super::*;
#[cfg(test)]
mod tests;
use rusqlite::{Statement, types::ValueRef};
use serde::Serialize;
use std::collections::HashSet;

const DETAILS: &str = "spacebook-satcat-details";
const CROSS: &str = "spacebook-satcat-details-csv";
const STATUS: &str = "spacebook-satcat-supplemental";
const DISCOS: &str = "discos-objects";

#[derive(Serialize, Default)]
struct Cells {
    exact: u64,
    numeric: u64,
    boolean: u64,
    empty: u64,
    only_archive: u64,
    only_table: u64,
    different: u64,
    unsupported: u64,
}
fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}
impl Cells {
    fn compare(&mut self, raw: &Value, cell: ValueRef<'_>) -> Result<()> {
        if raw.is_object() || raw.is_array() {
            self.unsupported += 1;
            return Ok(());
        }
        let s = scalar(raw);
        let empty = match cell {
            ValueRef::Null => true,
            ValueRef::Text(b) => std::str::from_utf8(b)?.trim().is_empty(),
            _ => false,
        };
        let Some(text) = s else {
            if empty {
                self.empty += 1
            } else {
                self.only_table += 1
            }
            return Ok(());
        };
        if empty {
            self.only_archive += 1;
            return Ok(());
        }
        match cell {
            ValueRef::Text(b) if std::str::from_utf8(b)?.trim() == text => self.exact += 1,
            ValueRef::Integer(n) if raw.as_bool().is_some_and(|b| i64::from(b) == n) => {
                self.boolean += 1
            }
            ValueRef::Integer(n) if text.parse::<i64>() == Ok(n) => self.numeric += 1,
            ValueRef::Real(n) if n.is_finite() && text.parse::<f64>() == Ok(n) => self.numeric += 1,
            _ => self.different += 1,
        }
        Ok(())
    }
    fn mismatches(&self) -> u64 {
        self.only_archive + self.only_table + self.different + self.unsupported
    }
}
fn value<'a>(row: &'a Value, path: &str) -> &'a Value {
    path.split('.').fold(row, |v, key| &v[key])
}
type Pairs = Vec<(&'static str, &'static str)>;
struct Projection<'a> {
    table: &'static str,
    query: Statement<'a>,
    columns: Pairs,
    missing: Vec<&'static str>,
    fields: BTreeMap<&'static str, Cells>,
    total: i64,
    matched: i64,
    absent: u64,
    ambiguous: u64,
}
impl<'a> Projection<'a> {
    fn new(
        db: &'a Connection,
        table: &'static str,
        pairs: Pairs,
        key: &str,
    ) -> Result<Option<Self>> {
        if !db.table_exists(None, table)? {
            return Ok(None);
        }
        let schema = db.prepare(&format!("SELECT * FROM main.{table} LIMIT 0"))?;
        let names = schema.column_names();
        if !names.contains(&key) {
            return Ok(None);
        }
        let (columns, missing): (Pairs, Pairs) =
            pairs.into_iter().partition(|(_, c)| names.contains(c));
        let mut names = vec![key];
        names.extend(columns.iter().map(|(_, c)| *c));
        let sql = format!(
            "SELECT {} FROM main.{table} WHERE {key}=? LIMIT 2",
            names.join(",")
        );
        let total = db.query_row(&format!("SELECT count(*) FROM main.{table}"), [], |r| {
            r.get(0)
        })?;
        Ok(Some(Self {
            table,
            query: db.prepare(&sql)?,
            fields: columns
                .iter()
                .map(|&(p, _)| (p, Cells::default()))
                .collect(),
            columns,
            missing: missing.into_iter().map(|(_, c)| c).collect(),
            total,
            matched: 0,
            absent: 0,
            ambiguous: 0,
        }))
    }
    fn check(&mut self, feed: &str, key: &str, row: &Value) -> Result<()> {
        let group = match self.table {
            "object_physics" => Some("discosMsg.comspocDerivedMessage"),
            "object_launch_info" => Some("jMcDowellMsg"),
            _ => None,
        };
        if feed == DETAILS && group.is_some_and(|g| value(row, g).is_null()) {
            return Ok(());
        }
        let mut cursor = if matches!(self.table, "sb_status" | "discos_objects") {
            self.query.query([key])?
        } else {
            self.query.query([key.parse::<u32>()?])?
        };
        let Some(r) = cursor.next()? else {
            if group.is_none()
                || feed != CROSS
                || self
                    .columns
                    .iter()
                    .any(|(p, _)| scalar(value(row, p)).is_some())
            {
                self.absent += 1;
            }
            return Ok(());
        };
        for (i, &(path, _)) in self.columns.iter().enumerate() {
            self.fields
                .get_mut(path)
                .unwrap()
                .compare(value(row, path), r.get_ref(i + 1)?)?;
        }
        if cursor.next()?.is_some() {
            self.ambiguous += 1;
        }
        self.matched += 1;
        Ok(())
    }
    fn report(&self) -> Value {
        let different = self.fields.values().map(Cells::mismatches).sum::<u64>();
        json!({"state":if self.total==0{"empty"}else if self.absent+self.ambiguous+different>0||self.matched!=self.total||!self.missing.is_empty(){"review"}else{"matched"},
        "table_rows":self.total,"matched_keys":self.matched,"missing_rows":self.absent,"unmatched_table_rows":self.total-self.matched,
        "ambiguous_keys":self.ambiguous,"missing_columns":self.missing,"different_cells":different,"fields":self.fields})
    }
}

fn projection(feed: &str, key: &str) -> Option<(&'static str, &'static str)> {
    CATALOGUE_FIELDS
        .iter()
        .find(|f| f.feed == feed && f.key == key)?
        .projection
}
fn verify(db: &Connection, root: &Path, feed: &str) -> Result<Value> {
    if feed == "keeptrack-catalogue" {
        return Ok(json!({"state":"not_archived"}));
    }
    let csv = feed.ends_with("-csv");
    let Some(path) = latest(&root.join(feed), if csv { "csv" } else { "json" })? else {
        return Ok(json!({"state":"missing_archive"}));
    };
    let at = crate::store::utc(db, crate::sources_load::captured(&path, &path.metadata()?)?)?;
    let key = match feed {
        STATUS => "spacebook_id",
        DISCOS => "discos_id",
        _ => "norad_id",
    };
    let mut groups = BTreeMap::<_, Pairs>::new();
    let mut paths = BTreeSet::new();
    let mut id = None;
    for field in CATALOGUE_FIELDS.iter().filter(|f| f.feed == feed) {
        let (table, col) = field
            .projection
            .or_else(|| {
                (feed == CROSS)
                    .then(|| projection(DETAILS, field.key))
                    .flatten()
            })
            .ok_or("missing projection")?;
        if field.key == key {
            id = Some(field.path);
        }
        paths.insert(field.path);
        groups.entry(table).or_default().push((field.path, col));
    }
    let id = id.ok_or("missing identity")?;
    let mut tables = json!({});
    let mut queries = Vec::new();
    for (table, pairs) in groups {
        let column = if table == "sb_catalogue" {
            "norad"
        } else {
            key
        };
        if let Some(query) = Projection::new(db, table, pairs, column)? {
            queries.push(query);
        } else {
            tables[table] = json!({"state":"missing_table_or_key"});
        }
    }
    let mut seen = HashSet::new();
    let (mut invalid, mut duplicates) = (0_u64, 0_u64);
    let mut check = |row: &Value| -> Result<()> {
        let Some(mut s) = scalar(value(row, id)).filter(|s| s.len() <= 128) else {
            invalid += 1;
            return Ok(());
        };
        if seen.len() >= 1_000_000 {
            return Err("too many catalogue identifiers".into());
        }
        if key == "norad_id" {
            let Some(n) = s
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=999999999).contains(n))
            else {
                invalid += 1;
                return Ok(());
            };
            s = n.to_string();
        }
        if !seen.insert(s.clone()) {
            duplicates += 1;
            return Ok(());
        }
        for q in &mut queries {
            q.check(feed, &s, row)?;
        }
        Ok(())
    };
    let (count, observed) = scan_with(&path, csv, feed == DISCOS, Some(&mut check))?;
    let unknown = observed
        .keys()
        .filter(|k| !paths.contains(k.as_str()))
        .count();
    let missing = paths
        .iter()
        .filter(|k| !observed.contains_key(**k))
        .copied()
        .collect::<Vec<_>>();
    for q in &queries {
        tables[q.table] = q.report();
    }
    let matched = unknown == 0
        && missing.is_empty()
        && invalid + duplicates == 0
        && tables
            .as_object()
            .unwrap()
            .values()
            .all(|v| v["state"] == "matched");
    Ok(
        json!({"state":if matched{"matched"}else{"review"},"rows":count,"captured_at":at,"invalid_keys":invalid,"duplicate_keys":duplicates,"unknown_paths":unknown,
        "missing_paths":missing,"registered_paths":paths.len(),"tables":tables}),
    )
}
fn audit(db: &Connection, root: &Path) -> Result<Value> {
    let tx = db.unchecked_transaction()?;
    let mut feeds = json!({});
    for feed in CATALOGUE_FIELDS
        .iter()
        .map(|f| f.feed)
        .filter(|s| !s.ends_with("-legacy"))
        .collect::<BTreeSet<_>>()
    {
        feeds[feed] =
            verify(&tx, root, feed).unwrap_or_else(|_| json!({"state":"verification_failed"}));
    }
    tx.commit()?;
    let mut states = BTreeMap::new();
    for row in feeds.as_object().unwrap().values() {
        *states.entry(row["state"].as_str().unwrap()).or_insert(0u64) += 1;
    }
    Ok(json!({"feeds":feeds,"states":states,"read_only":true}))
}
pub(crate) fn run() -> Result<Value> {
    audit(
        &diagnostics::open(&diagnostics::Settings::load()?.database())?,
        Path::new("data/archive"),
    )
}
