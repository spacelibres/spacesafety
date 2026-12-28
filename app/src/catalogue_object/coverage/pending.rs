//! Local-only review index. Never infer identity from names or COSPAR alone.
use super::*;
use crate::catalogue_object::query::source::valid;
use std::collections::BTreeSet;

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let (site, offset) = match args {
        [site] => (site.as_str(), 0),
        [site, offset] => (site.as_str(), offset.parse::<usize>()?),
        _ => {
            return Err(
                "expected catalogue-pending keeptrack|discos|spacebook|identity [OFFSET]".into(),
            );
        }
    };
    let mut db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    let tx = db.transaction()?;
    let out = list(&tx, site, offset)?;
    tx.commit()?;
    Ok(out)
}
fn list(db: &Connection, site: &str, offset: usize) -> Result<Value> {
    if site == "identity" {
        return identities(db, offset);
    }
    let (table, key) = match site {
        "keeptrack" => ("keeptrack_object", "cospar_id"),
        "discos" => ("discos_objects", "discos_id"),
        "spacebook" => ("sb_status", "spacebook_id"),
        _ => return Err("unsupported pending provider".into()),
    };
    if !db.table_exists(None, table)? {
        return Ok(json!({"provider":site,"state":"missing_table"}));
    }
    let mut attached = BTreeSet::new();
    if site == "keeptrack" {
        scan_objects(db, None, Some(&mut attached), false)?;
    }
    let filter = if site == "spacebook" {
        if !db.table_exists(None, "sb_reference")?
            || db
                .prepare("SELECT comspoc_id,norad_id FROM main.sb_reference LIMIT 0")
                .is_err()
        {
            return Ok(json!({"provider":site,"state":"missing_reference"}));
        }
        "NOT EXISTS(SELECT 1 FROM main.sb_reference r WHERE r.comspoc_id=sb_status.spacebook_id AND typeof(r.norad_id)='integer' AND r.norad_id BETWEEN 1 AND 999999999)"
    } else {
        "typeof(norad_id)<>'integer' OR norad_id NOT BETWEEN 1 AND 999999999"
    };
    let extra = if site == "keeptrack" && db.table_exists(None, "keeptrack_pending")? {
        " UNION ALL SELECT source_key,1 FROM main.keeptrack_pending"
    } else {
        ""
    };
    let sql = format!(
        "SELECT {key},count(*) FROM main.{table}
        WHERE {filter}
        GROUP BY {key} COLLATE BINARY {extra} ORDER BY 1 COLLATE BINARY"
    );
    let mut stmt = db.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let (mut count, mut keys, mut invalid) = (0u64, 0usize, 0u64);
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        let n = u64::try_from(row.get::<_, i64>(1)?)?;
        let Ok(k) = row.get_ref(0)?.as_str() else {
            invalid += n;
            count += n;
            continue;
        };
        let remaining = n - u64::from(attached.contains(k));
        if remaining == 0 {
            continue;
        }
        count += remaining;
        if !valid(site, k) {
            invalid += remaining;
            continue;
        }
        if keys >= offset && items.len() < 100 {
            items.push(json!({"source_key":k,"pending_rows":remaining}));
        }
        keys += 1;
    }
    let next = offset.saturating_add(items.len());
    let exists: bool = db.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM main.{table})"),
        [],
        |r| r.get(0),
    )?;
    Ok(
        json!({"provider":site,"state":if exists || count > 0 {"present"}else{"empty"},"pending_rows":count,"unaddressable_rows":invalid,"keys":keys,"items":items,"next_offset":(next<keys).then_some(next)}),
    )
}

fn identities(db: &Connection, offset: usize) -> Result<Value> {
    let mut items = Vec::new();
    let mut total = 0usize;
    let mut analyst = 0usize;
    let mut by_reason = BTreeMap::new();
    let mut leo = 0usize;
    scan_objects(
        db,
        Some(&mut |object, status| {
            if object.quarantine.is_empty() {
                return Ok(());
            }
            let temporary = object.is_analyst_id();
            analyst += usize::from(temporary);
            leo += usize::from(status == LeoStatus::Included.code());
            for reason in object.quarantine.values().copied().collect::<BTreeSet<_>>() {
                *by_reason.entry(reason).or_insert(0usize) += 1;
            }
            if total >= offset && items.len() < 100 {
                items.push(json!({"norad_id":object.norad_id,"classification":status,
                "analyst_id":temporary,"quarantine":object.quarantine}));
            }
            total += 1;
            Ok(())
        }),
        None,
        false,
    )?;
    let next = offset.saturating_add(items.len());
    Ok(
        json!({"scope":"identity","objects":total,"analyst_ids":analyst,
        "leo":leo,"by_reason":by_reason,"items":items,"next_offset":(next<total).then_some(next)}),
    )
}

#[test]
fn numbered_review_is_distinct_and_paginated() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE sb_reference(norad_id,comspoc_id,name);
        WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<101)
        INSERT INTO sb_reference SELECT i,CAST(i AS TEXT),'Analyst Sat '||i FROM n;
        INSERT INTO sb_reference VALUES(102,'fixed','ordinary');
        CREATE TABLE keeptrack_object(norad_id,name);
        INSERT INTO keeptrack_object VALUES(1,'other'),(103,'a'),(103,'b');
        PRAGMA query_only=ON;",
    )?;
    let first = list(&db, "identity", 0)?;
    assert_eq!(first["objects"], 102);
    assert_eq!(first["analyst_ids"], 101);
    assert_eq!(first["by_reason"]["analyst_id"], 101);
    assert_eq!(first["items"][0]["quarantine"]["keeptrack"], "analyst_id");
    assert_eq!(first["next_offset"], 100);
    let last = list(&db, "identity", 100)?;
    assert_eq!(last["items"][0]["norad_id"], 101);
    assert_eq!(last["items"][1]["norad_id"], 103);
    assert_eq!(
        last["items"][1]["quarantine"]["keeptrack"],
        "duplicate_rows"
    );
    assert!(last["next_offset"].is_null());
    assert_eq!(list(&db, "identity", usize::MAX)?["items"], json!([]));
    Ok(())
}

#[test]
fn status_awaits_reference() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE sb_status(spacebook_id);INSERT INTO sb_status VALUES('current'),('later')",
    )?;
    assert_eq!(list(&db, "spacebook", 0)?["state"], "missing_reference");
    db.execute_batch("CREATE TABLE sb_reference(norad_id,comspoc_id);INSERT INTO sb_reference VALUES(42,'current'),(0,'later')")?;
    let pending = list(&db, "spacebook", 0)?;
    assert_eq!(
        pending["items"],
        json!([{"source_key":"later","pending_rows":1}])
    );
    db.execute_batch("UPDATE sb_reference SET norad_id=43 WHERE comspoc_id='later'")?;
    assert_eq!(list(&db, "spacebook", 0)?["pending_rows"], 0);
    Ok(())
}
#[test]
fn review_keeps_only_unlinked() -> Result<()> {
    let db = Connection::open_in_memory()?;
    assert_eq!(list(&db, "discos", 0)?["state"], "missing_table");
    db.execute_batch("CREATE TABLE keeptrack_object(norad_id,cospar_id);
        INSERT INTO keeptrack_object VALUES(0,'2001-001A'),(0,'2002-001A'),(12,'2002-001A'),(NULL,NULL);
        CREATE TABLE space_track_satcat(norad_id,intl_des);
        INSERT INTO space_track_satcat VALUES(42,'2001-001A');
        CREATE TABLE sb_reference(norad_id,cospar_id);
        INSERT INTO sb_reference VALUES(42,'2001-001A');
        CREATE TABLE ct_satcat(norad,intl,center,orbit_type,decay,perigee,apogee);
        INSERT INTO ct_satcat VALUES(42,'2001-001A','EA','ORB',NULL,500,510);
        CREATE TABLE discos_objects(discos_id,norad_id);")?;
    let r = list(&db, "keeptrack", 0)?;
    assert_eq!(r["pending_rows"], 2);
    assert_eq!(r["unaddressable_rows"], 1);
    assert_eq!(r["items"][0]["source_key"], "2002-001A");
    db.execute_batch("CREATE TABLE keeptrack_pending(source_key TEXT PRIMARY KEY)")?;
    let key = format!("pending:{}", "a".repeat(64));
    db.execute("INSERT INTO keeptrack_pending VALUES (?)", [&key])?;
    let page = list(&db, "keeptrack", 1)?;
    assert_eq!(page["pending_rows"], 3);
    assert_eq!(page["items"][0]["source_key"], key);
    assert_eq!(page["unaddressable_rows"], 1);
    assert!(!valid("keeptrack", "pending:123"));
    assert_eq!(list(&db, "discos", 0)?["state"], "empty");
    for i in 0..101 {
        db.execute(
            "INSERT INTO discos_objects VALUES(?,NULL)",
            [format!("d{i:03}")],
        )?;
    }
    let first = list(&db, "discos", 0)?;
    assert_eq!(first["next_offset"], 100);
    let last = list(&db, "discos", 100)?;
    assert_eq!(
        last["items"],
        json!([{"source_key":"d100","pending_rows":1}])
    );
    assert_eq!(last["next_offset"], Value::Null);
    Ok(())
}
