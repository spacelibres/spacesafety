//! Ordered source cursors. Only one object and one lookahead per table are kept.
use super::*;
use crate::query::text;
use rusqlite::{Rows, Statement};

pub(super) struct Plan<'a> {
    table: &'static str,
    pub(super) fields: Fields,
    query: Statement<'a>,
}

pub(super) fn plan<'a>(db: &'a Connection, inventory: &mut Value) -> Result<Vec<Plan<'a>>> {
    let mut plans = Vec::new();
    for (table, defs) in tables() {
        if !db.table_exists(None, table)? {
            inventory[table] = json!({"state":"missing_table"});
            continue;
        }
        let count: i64 = db.query_row(&format!("SELECT count(*) FROM main.{table}"), [], |r| {
            r.get(0)
        })?;
        let schema = db.prepare(&format!("SELECT * FROM main.{table} LIMIT 0"))?;
        let names = schema.column_names();
        let (fields, missing): (Fields, Fields) = defs
            .into_iter()
            .partition(|f| names.contains(&f.projection.unwrap().1));
        inventory[table] = json!({"rows":count,"state":if count==0{"empty"}else{"present"},
            "missing_columns":missing.iter().map(|f|f.projection.unwrap().1).collect::<Vec<_>>()});
        let (id, join) = match table {
            "sb_status" => {
                if !names.contains(&"spacebook_id")
                    || !db.table_exists(None, "sb_reference")?
                    || db
                        .prepare("SELECT comspoc_id,norad_id FROM main.sb_reference LIMIT 0")
                        .is_err()
                {
                    inventory[table]["state"] = json!("missing_reference");
                    continue;
                }
                (
                    "r.norad_id",
                    " JOIN main.sb_reference r ON r.comspoc_id=t.spacebook_id",
                )
            }
            "sb_catalogue" if names.contains(&"norad") => ("t.norad", ""),
            _ if names.contains(&"norad_id") => ("t.norad_id", ""),
            _ => {
                inventory[table]["state"] = json!("missing_identifier");
                continue;
            }
        };
        let valid = format!("typeof({id})='integer' AND {id} BETWEEN 1 AND 999999999");
        let from = format!("main.{table} t{join}");
        let matched: i64 = db.query_row(
            &format!("SELECT count(DISTINCT t.rowid) FROM {from} WHERE {valid}"),
            [],
            |r| r.get(0),
        )?;
        inventory[table]["unlinked_rows"] = json!(count - matched);
        if matched == 0 || fields.is_empty() {
            continue;
        }
        let cols = fields
            .iter()
            .map(|f| format!("t.{}", f.projection.unwrap().1))
            .collect::<Vec<_>>()
            .join(",");
        let stamp = ["updated_at", "fetched_at"]
            .into_iter()
            .find(|c| names.contains(c))
            .map_or_else(|| "NULL".to_owned(), |name| format!("t.{name}"));
        let query = db.prepare(&format!(
            "SELECT {id},{cols},{stamp} FROM {from} WHERE {valid} ORDER BY {id},t.rowid"
        ))?;
        plans.push(Plan {
            table,
            fields,
            query,
        });
    }
    Ok(plans)
}

pub(super) struct Stream<'a> {
    rows: Rows<'a>,
    table: &'static str,
    fields: &'a Fields,
    pub(super) head: Option<(u32, Record)>,
}
impl Plan<'_> {
    pub(super) fn start(&mut self) -> Result<Stream<'_>> {
        let mut stream = Stream {
            rows: self.query.query([])?,
            table: self.table,
            fields: &self.fields,
            head: None,
        };
        stream.advance()?;
        Ok(stream)
    }
}
impl Stream<'_> {
    fn advance(&mut self) -> Result<()> {
        self.head = None;
        if let Some(row) = self.rows.next()? {
            let mut values = BTreeMap::new();
            for (i, f) in self.fields.iter().enumerate() {
                if let Some(s) = text(row.get_ref(i + 1)?)? {
                    values.insert(f.key, s);
                }
            }
            self.head = Some((
                row.get(0)?,
                Record {
                    table: self.table,
                    values,
                    observed_at: text(row.get_ref(self.fields.len() + 1)?)?,
                },
            ));
        }
        Ok(())
    }
    pub(super) fn collect_id(&mut self, id: u32, records: &mut Vec<Record>) -> Result<()> {
        let start = records.len();
        while self.head.as_ref().is_some_and(|(n, _)| *n == id) {
            if records.len() - start >= 64 {
                return Err("excessive duplicate catalogue rows".into());
            }
            records.push(self.head.take().unwrap().1);
            self.advance()?;
        }
        Ok(())
    }
}
