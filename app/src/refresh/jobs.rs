//! Track the content delivered to consumers independently of network freshness.
use super::*;
use rusqlite::TransactionBehavior;
use std::collections::{BTreeMap, BTreeSet};
pub(super) const ORDER: [&str; 7] = [
    "load", "book", "wide", "classify", "events", "tle", "master",
];
pub(super) const DAILY: usize = 5;
pub(super) type Jobs = BTreeSet<String>;
fn include(out: &mut Jobs, from: &str) {
    let stages: &[&str] = match from {
        "space-track-tip"
        | "space-track-decay"
        | "space-track-cdm-public"
        | "space-track-boxscore"
        | "space-track-launch-site"
        | "discos-fragmentations"
        | "spacebook-eop"
        | "spacebook-spaceweather" => &["events"],
        "public-spacebook-satcat" => &["master"],
        "space-track-gp" | "public-spacebook-omm" | "spacebook-omm-json" => &["tle", "master"],
        "spacebook-satcat-details-csv" | "keeptrack-catalogue" => &["wide", "classify", "master"],
        "book:spacebook-satcat-csv" | "book:spacebook-satcat-supplemental" => &["book"],
        "book:spacebook-satcat-details" => &["book", "wide", "classify", "master"],
        "space-track-satcat" | "discos-objects" => &["load", "wide", "classify", "master"],
        _ => &[],
    };
    out.extend(stages.iter().map(|s| s.to_string()));
}
pub(super) fn pending(db: &Connection) -> Result<Jobs> {
    if !db.table_exists(None, "refresh_pending")? {
        return Ok(Jobs::new());
    }
    let mut q = db.prepare("SELECT step FROM refresh_pending")?;
    Ok(q.query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?)
}
fn changed(db: &Connection) -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    if !db.table_exists(None, "source_fetches")? {
        return Ok(result);
    }
    let mut q = db.prepare(
        "SELECT source_id,sha256 FROM (SELECT source_id,sha256,
ROW_NUMBER() OVER (PARTITION BY source_id ORDER BY seq DESC) AS position
FROM source_fetches WHERE status IN ('ok','unchanged') AND sha256 IS NOT NULL
AND (path IS NOT NULL OR source_id='keeptrack-catalogue')) WHERE position=1",
    )?;
    for row in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (id, digest) = row?;
        // Earlier refreshes acknowledged the downloads without publishing the
        // reference and status rows. Start this consumer from its own cursor.
        let consumer = crate::sources_load::book::consumer(&id).unwrap_or(id);
        result.insert(consumer, digest);
    }
    if db.table_exists(None, "refresh_seen")? {
        let mut stmt = db.prepare("SELECT source,digest FROM refresh_seen")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            if result.get(&id) == Some(&row.get(1)?) {
                result.remove(&id);
            }
        }
    }
    Ok(result)
}

pub(super) fn plan(db: &Connection, force: bool) -> Result<Jobs> {
    let mut jobs = pending(db)?;
    for id in changed(db)?.keys() {
        include(&mut jobs, id)
    }
    if force {
        jobs.extend(ORDER[..DAILY].iter().map(|v| v.to_string()));
    }
    Ok(jobs)
}
pub(super) fn record(db: &mut Connection, force: bool) -> Result<Jobs> {
    record_scope(db, force, false)
}

pub(super) fn record_scope(db: &mut Connection, force: bool, book_only: bool) -> Result<Jobs> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS refresh_seen(source TEXT PRIMARY KEY,digest TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS refresh_pending(step TEXT PRIMARY KEY) WITHOUT ROWID")?;
    let mut jobs = pending(&tx)?;
    for (id, digest) in changed(&tx)? {
        if book_only && !id.starts_with("book:") {
            continue;
        }
        include(&mut jobs, &id);
        tx.execute(
            "INSERT OR REPLACE INTO refresh_seen VALUES(?,?)",
            [id, digest],
        )?;
    }
    if force {
        jobs.extend(ORDER[..DAILY].iter().map(|v| v.to_string()));
    }
    for job in &jobs {
        tx.execute("INSERT OR IGNORE INTO refresh_pending VALUES(?)", [job])?;
    }
    tx.commit()?;
    Ok(jobs)
}
pub(super) fn process(
    db: &Connection,
    daily: bool,
    jobs: &Jobs,
    mut execute: impl FnMut(&str) -> Result<Value>,
) -> Result<Value> {
    let mut out = json!({});
    let mut failed = false;
    let mut catalogue_failed = false;
    let mut tle_failed = false;
    for step in ORDER {
        if !jobs.contains(step) {
            continue;
        }
        if daily && matches!(step, "tle" | "master") {
            out[step] = json!("deferred");
            continue;
        }
        if (catalogue_failed && matches!(step, "wide" | "classify" | "master"))
            || (tle_failed && step == "master")
        {
            out[step] = json!("blocked");
            continue;
        }
        match execute(step) {
            Ok(v) => {
                db.execute("DELETE FROM refresh_pending WHERE step=?", [step])?;
                out[step] = json!({"status":"ok","result":v});
            }
            Err(_) => {
                failed = true;
                catalogue_failed |= matches!(step, "load" | "book" | "wide" | "classify");
                tle_failed |= step == "tle";
                out[step] = json!("failed");
            }
        }
    }
    Ok(json!({"failed":failed,"steps":out,"pending":pending(db)?}))
}
