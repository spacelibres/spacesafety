//! A child row has no source key of its own. Link only through a unique
//! detail parent in the same read transaction and from the same capture.
use super::*;

type Link = std::result::Result<i64, &'static str>;
pub(super) fn linked(
    db: &Connection,
    table: &str,
    key: &str,
    records: &[Value],
    columns: &[&str],
) -> Result<Link> {
    let mut parents = records.iter().filter(|r| r["table"] == "sb_details");
    let Some(parent) = parents.next() else {
        return Ok(Err("missing_parent"));
    };
    if parents.next().is_some() {
        return Ok(Err("ambiguous_parent"));
    }
    let Some(id) = parent["fields"]["norad_id"]["value"]
        .as_str()
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|n| (1..=999999999).contains(n))
    else {
        return Ok(Err("invalid_parent_id"));
    };
    let Some(stamp) = parent["observed_at"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
    else {
        return Ok(Err("missing_timestamp"));
    };
    let unique:bool=db.query_row("SELECT count(*)=1 AND count(CASE WHEN typeof(norad_id)='integer' THEN 1 END)=1 FROM main.sb_details WHERE norad_id=?",[id],|r|r.get(0))?;
    if !unique {
        return Ok(Err("ambiguous_parent"));
    }
    let mut intl = parent["fields"]["cospar_id"]["value"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    for (name, source, cospar) in [
        ("sb_reference", "comspoc_id", "cospar_id"),
        ("satcat", "entity_id", "intl_id"),
    ] {
        if !db.table_exists(None, name)? {
            continue;
        }
        let schema = db.prepare(&format!("SELECT * FROM main.{name} LIMIT 0"))?;
        let cols = schema.column_names();
        if !cols.contains(&"norad_id") || !cols.contains(&source) {
            return Ok(Err("missing_identifier"));
        }
        let cospar = if cols.contains(&cospar) {
            cospar
        } else {
            "NULL"
        };
        let mut stmt=db.prepare(&format!("SELECT norad_id,{source},{cospar} FROM main.{name} WHERE norad_id=?1 OR {source} COLLATE BINARY=?2 LIMIT 2"))?;
        let mut cursor = stmt.query(rusqlite::params![id, key])?;
        if let Some(row) = cursor.next()? {
            if row.get_ref(0)?.as_i64().ok() != Some(id)
                || text(row.get_ref(1)?)?.is_some_and(|v| !v.is_empty() && v != key)
            {
                return Ok(Err("identity_conflict"));
            }
            if let Some(value) = text(row.get_ref(2)?)?.filter(|v| !v.trim().is_empty()) {
                if !intl.is_empty() && !intl.eq_ignore_ascii_case(value.trim()) {
                    return Ok(Err("identity_conflict"));
                }
                intl = value.trim().to_ascii_uppercase();
            }
            if cursor.next()?.is_some() {
                return Ok(Err("identity_conflict"));
            }
        }
    }
    if !columns.contains(&"updated_at") {
        return Ok(Err("missing_timestamp"));
    }
    let mut stmt = db.prepare(&format!(
        "SELECT norad_id,updated_at FROM main.{table} WHERE norad_id=? LIMIT 2"
    ))?;
    let mut cursor = stmt.query([id])?;
    let Some(row) = cursor.next()? else {
        return Ok(Err("no_match"));
    };
    if row.get_ref(0)?.as_i64().ok() != Some(id) {
        return Ok(Err("identity_conflict"));
    }
    let Some(child_stamp) = text(row.get_ref(1)?)?.filter(|v| !v.trim().is_empty()) else {
        return Ok(Err("missing_timestamp"));
    };
    if cursor.next()?.is_some() {
        return Ok(Err("ambiguous_child"));
    }
    if stamp != child_stamp {
        return Ok(Err("capture_mismatch"));
    }
    Ok(Ok(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guarded_children() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE sb_details(norad_id,spacebook_id,cospar_id,updated_at);
        INSERT INTO sb_details VALUES(42,'id','2024-001A','2025-01-01T00:00:00Z');
        CREATE TABLE sb_reference(norad_id,comspoc_id,cospar_id);
        INSERT INTO sb_reference VALUES(42,'id','2024-001A');
        CREATE TABLE object_physics(norad_id,hbr_mean_m,updated_at,secret);
        INSERT INTO object_physics VALUES(42,0.4,'2025-01-01T00:00:00Z','not-public');
        CREATE TABLE object_launch_info(norad_id,manufacturer,updated_at);
        INSERT INTO object_launch_info VALUES(42,'maker','2025-01-01T00:00:00Z');",
        )?;
        let read = || lookup_source(&db, "spacebook", "id", true);
        let direct = lookup_source(&db, "spacebook", "id", false)?;
        assert_eq!(direct["records"].as_array().unwrap().len(), 2);
        assert!(!direct.to_string().contains("csv_header"));
        let a = read()?;
        assert_eq!(
            a["records"][2]["fields"]["hbr_mean_m"]["csv_header"],
            "COMSPOC HBR Mean (m)"
        );
        assert_eq!(a["records"][3]["fields"]["manufacturer"]["value"], "maker");
        assert!(!a.to_string().contains("not-public"));
        assert!(lookup_source(&db, "discos", "id", true).is_err());
        for (sql, reason) in [
            ("UPDATE sb_details SET updated_at=NULL", "missing_timestamp"),
            (
                "UPDATE object_physics SET updated_at='other'",
                "capture_mismatch",
            ),
            (
                "UPDATE sb_reference SET comspoc_id='other'",
                "identity_conflict",
            ),
            (
                "UPDATE sb_reference SET cospar_id='other'",
                "identity_conflict",
            ),
            ("UPDATE sb_reference SET norad_id=99", "identity_conflict"),
            (
                "INSERT INTO sb_details VALUES(42,'other',NULL,NULL)",
                "ambiguous_parent",
            ),
            (
                "INSERT INTO sb_details VALUES(99,'id',NULL,NULL)",
                "ambiguous_parent",
            ),
            (
                "INSERT INTO object_physics SELECT * FROM object_physics",
                "ambiguous_child",
            ),
            ("DELETE FROM sb_details", "missing_parent"),
            ("DROP TABLE object_physics", "missing_table"),
        ] {
            db.execute_batch("SAVEPOINT fixture")?;
            db.execute_batch(sql)?;
            let out = read()?;
            assert_eq!(out["tables"]["object_physics"]["state"], reason, "{sql}");
            assert!(
                !out["records"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["table"] == "object_physics")
            );
            db.execute_batch("ROLLBACK TO fixture; RELEASE fixture")?;
        }
        Ok(())
    }
}
