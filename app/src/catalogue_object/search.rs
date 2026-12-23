//! Search original identifiers and aliases. Resolve only the current page.
use super::{Result, query, report};
use rusqlite::Connection;
use serde_json::Value;

pub(crate) const LIMIT: usize = 20;
pub(crate) fn search(
    db: &Connection,
    wide: Option<&Connection>,
    q: &str,
    page: u32,
) -> Result<(usize, Vec<Value>)> {
    let _snapshot = db
        .is_autocommit()
        .then(|| db.unchecked_transaction())
        .transpose()?;
    let numeric = !q.is_empty() && q.bytes().all(|b| b.is_ascii_digit());
    let number = q.parse::<u32>().unwrap_or_default();
    let mut queries = Vec::new();
    for (table, defs) in report::tables() {
        if table == "sb_status" || !db.table_exists(None, table)? {
            continue;
        }
        let id = if table == "sb_catalogue" {
            "norad"
        } else {
            "norad_id"
        };
        let mut sql = format!(
            "SELECT {id} AS id FROM main.{table} WHERE typeof({id})='integer' AND {id} BETWEEN 1 AND 999999999"
        );
        if numeric {
            sql.push_str(&format!(" AND {id}=?1"));
        } else if !q.is_empty() {
            let schema = db.prepare(&format!("SELECT * FROM main.{table} LIMIT 0"))?;
            let columns = schema.column_names();
            let predicates = defs
                .iter()
                .filter(|f| {
                    matches!(
                        f.key,
                        "name" | "cospar_id" | "alt_name" | "payload_name" | "gcat_name"
                    )
                })
                .map(|f| f.projection.unwrap().1)
                .filter(|col| columns.contains(col))
                .map(|col| format!("instr(upper({col}),upper(?1))>0"))
                .collect::<Vec<_>>();
            if predicates.is_empty() {
                continue;
            }
            sql.push_str(&format!(" AND ({})", predicates.join(" OR ")));
        }
        queries.push(sql);
    }
    if queries.is_empty() {
        return Ok((0, vec![]));
    }
    let sql = format!(
        "SELECT DISTINCT id FROM ({}) ORDER BY id",
        queries.join(" UNION ALL ")
    );
    let mut stmt = db.prepare(&sql)?;
    let mut rows = if numeric {
        stmt.query([number])?
    } else if q.is_empty() {
        stmt.query([])?
    } else {
        stmt.query([q])?
    };
    let start = (page as usize - 1) * LIMIT;
    let mut count = 0;
    let mut results = Vec::new();
    while let Some(row) = rows.next()? {
        if (start..start + LIMIT).contains(&count) {
            let hit = query::find_filtered(db, wide, row.get(0)?, &|key| {
                matches!(key, "name" | "cospar_id")
            })?
            .ok_or("missing catalogue record")?;
            results.push(hit);
        }
        count += 1;
    }
    Ok((count, results))
}
