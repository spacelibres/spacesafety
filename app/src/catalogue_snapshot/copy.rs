use super::{schema::Plan, *};
use rusqlite::{params_from_iter, types::ValueRef};

struct Bind<'a>(ValueRef<'a>);
impl rusqlite::ToSql for Bind<'_> {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        Ok(rusqlite::types::ToSqlOutput::Borrowed(self.0))
    }
}
fn select(table: &str, cols: &[&str]) -> String {
    format!(
        "SELECT rowid,{} FROM main.{table} ORDER BY rowid",
        cols.join(",")
    )
}
fn values<'a>(row: &'a rusqlite::Row<'_>, n: usize) -> rusqlite::Result<Vec<ValueRef<'a>>> {
    (0..=n).map(|i| row.get_ref(i)).collect()
}

pub(super) fn create(src: &Connection, path: &Path, plan: &Plan) -> Result<()> {
    let mut db = Connection::open(path)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA journal_mode=DELETE;")?;
    let tx = db.transaction()?;
    for (&table, cols) in &plan.tables {
        // No affinity conversion. Retain original SQLite storage classes and tie order.
        tx.execute(&format!("CREATE TABLE {table}({})", cols.join(",")), [])?;
        let mut read = src.prepare(&select(table, cols))?;
        let mut rows = read.query([])?;
        let marks = vec!["?"; cols.len() + 1].join(",");
        let mut write = tx.prepare(&format!(
            "INSERT INTO {table}(rowid,{}) VALUES({marks})",
            cols.join(",")
        ))?;
        while let Some(row) = rows.next()? {
            write.execute(params_from_iter(
                values(row, cols.len())?.into_iter().map(Bind),
            ))?;
        }
        for key in [
            "norad_id",
            "norad",
            "cospar_id",
            "intl_des",
            "intl",
            "comspoc_id",
            "spacebook_id",
            "discos_id",
        ] {
            if cols.contains(&key) {
                tx.execute(
                    &format!("CREATE INDEX idx_{table}_{key} ON {table}({key})"),
                    [],
                )?;
            }
        }
    }
    tx.commit()?;
    if plan.debris {
        crate::debris::prepare(&db)?;
    }
    Ok(())
}

pub(super) fn verify(src: &Connection, dest: &Connection, plan: &Plan) -> Result<Value> {
    integrity(dest)?;
    let mut objects =
        dest.prepare("SELECT type,name FROM main.sqlite_schema WHERE type!='index'")?;
    let mut rows = objects.query([])?;
    let mut view = false;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        match row.get::<_, String>(0)?.as_str() {
            "table" if plan.tables.contains_key(name.as_str()) => (),
            "view" if plan.debris && name == "ct_all_gp" => view = true,
            _ => return Err("unexpected snapshot object".into()),
        }
    }
    if view != plan.debris {
        return Err("missing public GP view".into());
    }
    let mut counts = json!({});
    for (&table, cols) in &plan.tables {
        let names: Vec<String> = dest
            .prepare("SELECT name FROM pragma_table_xinfo(?)")?
            .query_map([table], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if names.len() != cols.len() || !cols.iter().all(|k| names.iter().any(|n| n == k)) {
            return Err(format!("schema mismatch: {table}").into());
        }
        let sql = select(table, cols);
        let (mut a, mut b) = (src.prepare(&sql)?, dest.prepare(&sql)?);
        let (mut left, mut right) = (a.query([])?, b.query([])?);
        let mut count = 0u64;
        loop {
            match (left.next()?, right.next()?) {
                (None, None) => break,
                (Some(x), Some(y)) if values(x, cols.len())? == values(y, cols.len())? => {
                    count += 1
                }
                _ => return Err(format!("snapshot mismatch: {table} row {}", count + 1).into()),
            }
        }
        counts[table] = json!(count);
    }
    if view {
        let sql = "SELECT sql FROM main.sqlite_schema WHERE type='view' AND name='ct_all_gp'";
        if src.query_row(sql, [], |r| r.get::<_, String>(0))?
            != dest.query_row(sql, [], |r| r.get::<_, String>(0))?
        {
            return Err("public GP view mismatch".into());
        }
    }
    Ok(counts)
}
