//! Exact, read-only joins for historical KeepTrack rows with a zero identifier.
use super::*;
use fusion::{ConfirmedIdentity, Object};
type Candidates = BTreeMap<u32, String>;
pub(crate) fn candidates(db: &Connection, target: Option<u32>) -> Result<Candidates> {
    let mut out = Candidates::new();
    for (table, id, key) in [
        ("keeptrack_object", "norad_id", "cospar_id"),
        ("space_track_satcat", "norad_id", "intl_des"),
        ("sb_reference", "norad_id", "cospar_id"),
        ("ct_satcat", "norad", "intl"),
    ] {
        if !db.table_exists(None, table)? {
            return Ok(out);
        }
        let schema = db.prepare(&format!("SELECT * FROM main.{table} LIMIT 0"))?;
        let names = schema.column_names();
        if !names.contains(&id) || !names.contains(&key) {
            return Ok(out);
        }
    }
    // Fast path for an ordinary numbered query. Check the cheap indexed pair first.
    if let Some(id) = target
        && !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.space_track_satcat t JOIN main.keeptrack_object k
        ON k.cospar_id=t.intl_des WHERE t.norad_id=? AND k.norad_id=0)",
            [id],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(out);
    }
    // Each reference must be unique in both directions. Never use names for identity.
    let mut stmt = db.prepare(
        "WITH pending(key) AS MATERIALIZED (
        SELECT cospar_id FROM main.keeptrack_object WHERE cospar_id IS NOT NULL
        GROUP BY cospar_id HAVING count(*)=1 AND min(norad_id)=0),
        t(key,id) AS (SELECT intl_des,min(norad_id) FROM main.space_track_satcat
            WHERE intl_des IN pending GROUP BY intl_des HAVING count(*)=1),
        s(key,id) AS (SELECT cospar_id,min(norad_id) FROM main.sb_reference
            WHERE cospar_id IN pending GROUP BY cospar_id HAVING count(*)=1),
        c(key,id) AS (SELECT intl,min(norad) FROM main.ct_satcat
            WHERE intl IN pending GROUP BY intl HAVING count(*)=1)
        SELECT t.id,t.key FROM t JOIN s USING(key,id) JOIN c USING(key,id)
        WHERE typeof(t.id)='integer' AND t.id BETWEEN 1 AND 999999999 AND (?1 IS NULL OR t.id=?1)
        AND NOT EXISTS (SELECT 1 FROM main.keeptrack_object n WHERE n.norad_id=t.id)
        AND (SELECT count(*) FROM main.space_track_satcat WHERE norad_id=t.id)=1
        AND (SELECT count(*) FROM main.sb_reference WHERE norad_id=t.id)=1
        AND (SELECT count(*) FROM main.ct_satcat WHERE norad=t.id)=1",
    )?;
    let mut rows = stmt.query([target])?;
    while let Some(r) = rows.next()? {
        out.insert(r.get(0)?, r.get(1)?);
    }
    Ok(out)
}

pub(crate) fn attach(
    db: &Connection,
    object: Object,
    key: &str,
    preferences: &BTreeMap<String, String>,
    defs: &Fields,
) -> Result<(Object, bool)> {
    if !object.quarantine.is_empty() {
        return Ok((object, false));
    }
    let subset = BTreeMap::from([("keeptrack_object", defs.clone())]);
    let (mut extra, _) = read(db, object.norad_id, &subset, Some(key))?;
    if extra.len() != 1 {
        return Ok((object, false));
    }
    let mut rows = object.records.clone();
    rows.append(&mut extra);
    let reference = ConfirmedIdentity {
        norad_id: object.norad_id,
        cospar_id: key,
    };
    match fusion::fuse_confirmed(reference, rows, preferences) {
        Ok(linked) => Ok((linked, true)),
        Err(_) => Ok((object, false)),
    }
}
