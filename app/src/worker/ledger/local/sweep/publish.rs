use super::*;
use rusqlite::OptionalExtension;
pub(super) fn save(
    tx: &Transaction<'_>,
    scan: &Scan,
    targets: &[Target],
    check: &impl Fn() -> spacesafety::Result<()>,
) -> Result<usize> {
    if scan.hits.is_empty() {
        return Ok(0);
    }
    let now = now_ms()?;
    let at = utc(tx, now)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS ss_catalog_screen(
        fingerprint TEXT PRIMARY KEY,first_seq INTEGER NOT NULL,last_seq INTEGER NOT NULL,created_at TEXT NOT NULL)")?;
    let mut written = 0;
    for (x, y, events) in &scan.hits {
        check()?;
        let (a, b) = (&targets[*x], &targets[*y]);
        let key = key(a, b);
        if recorded(tx, a, b, &key, events.len())? {
            continue;
        }
        let dispatch = Dispatch {
            id: key.clone(),
            attempt: 1,
            worker: "catalogue".into(),
            issued_ms: now,
            primary: a.id.clone(),
            secondary: b.id.clone(),
        };
        cdm::persist(tx, &dispatch, events, &at)?;
        let last: i64 =
            tx.query_row("SELECT value FROM stream_seq WHERE name='cdms'", [], |r| {
                r.get(0)
            })?;
        tx.execute(
            "INSERT INTO ss_catalog_screen VALUES(?,?,?,?)",
            params![key, last - events.len() as i64 + 1, last, at],
        )?;
        written += events.len();
    }
    Ok(written)
}
pub(super) fn key(a: &Target, b: &Target) -> String {
    let mut h = Sha256::new();
    h.update(b"spacesafety.catalogue-pair.v1");
    for t in [a, b] {
        h.update(t.metadata.to_string());
        h.update(t.digest)
    }
    format!("{:x}", h.finalize())
}
pub(super) fn recorded(
    tx: &Transaction<'_>,
    a: &Target,
    b: &Target,
    key: &str,
    count: usize,
) -> Result<bool> {
    let prior = tx
        .query_row(
            "SELECT first_seq,last_seq FROM ss_catalog_screen WHERE fingerprint=?",
            [key],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?;
    let Some((first, last)) = prior else {
        return Ok(false);
    };
    let n: i64 = tx.query_row(
        "SELECT count(DISTINCT c.seq) FROM cdms c JOIN events e ON c.event_id=e.id
        WHERE c.seq BETWEEN ? AND ? AND c.trajectory1_id=? AND c.trajectory2_id=?
        AND c.object1_id=?5 AND c.object2_id=?6 AND ((e.object1_id=?5 AND e.object2_id=?6)
        OR (e.object1_id=?6 AND e.object2_id=?5))",
        params![first, last, a.id, b.id, a.object, b.object],
        |r| r.get(0),
    )?;
    if last.checked_sub(first) != Some(count as i64 - 1) || n != count as i64 {
        return Err("inconsistent catalogue screening receipt".into());
    }
    Ok(true)
}
