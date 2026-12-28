//! Local catalogue cross-check. Never request an ephemeris or change a supplied ID.
use crate::{Result, feeds, store};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use spacesafety::norad::{Candidate, resolve};
use std::collections::{HashMap, HashSet};

pub fn run(args: &[String]) -> Result<Value> {
    let apply = match args {
        [] => false,
        [a] if a == "--dry-run" => false,
        [a] if a == "--apply" => true,
        _ => return Err("expected norad-backfill [--dry-run|--apply]".into()),
    };
    let mut db = if apply {
        store::open()?
    } else {
        store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?
    };
    execute(&mut db, apply, store::now_ms()?)
}

struct Object {
    id: String,
    name: String,
    owner: String,
}
struct Record {
    number: i64,
    decayed: bool,
    inc: Option<f64>,
    ap: Option<f64>,
    pe: Option<f64>,
    at: String,
}
fn inspect(
    db: &Connection,
    o: &Object,
    records: &[Record],
    now: i64,
    origins: bool,
) -> Result<(Option<i64>, Value)> {
    let mut row = json!({"object_id":o.id,"object_name":o.name});
    macro_rules! reject {
        ($why:expr) => {{
            row["reason"] = json!($why);
            return Ok((None, row));
        }};
    }
    let latest = db
        .query_row(
            "SELECT id, operator_id, julianday(uploaded_at) IS NOT NULL AND
            count(*) OVER (PARTITION BY julianday(uploaded_at))=1
         FROM trajectories WHERE object_id=?
         ORDER BY julianday(uploaded_at) IS NULL DESC, julianday(uploaded_at) DESC LIMIT 1",
            [&o.id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((tid, owner, dated)) = latest else {
        reject!("no_trajectory")
    };
    row["trajectory_id"] = json!(tid);
    if owner != o.owner || !dated {
        reject!("invalid_metadata")
    }
    if records.is_empty() {
        reject!("no_name_match")
    }
    let samples = match feeds::owned_samples(db, &tid, &owner) {
        Ok(v) => v,
        Err(_) => reject!("invalid_trajectory"),
    };
    let Ok(r) = resolve(
        &o.name,
        samples.iter().map(|s| s.state),
        records.iter().map(|c| Candidate {
            name: &o.name,
            norad_id: c.number,
            decayed: c.decayed,
            inclination_deg: c.inc,
            apogee_km: c.ap,
            perigee_km: c.pe,
        }),
    ) else {
        reject!("invalid_orbit")
    };
    row["inclination_deg"] = json!(r.inclination_deg);
    row["mean_altitude_km"] = json!(r.mean_altitude_km);
    row["candidates"]=Value::Array(r.candidates.iter().zip(records).map(|(a,c)|json!({"norad_id":a.norad_id,"updated_at":c.at,"decision":a.decision.label(),"inclination_delta_deg":a.inclination_delta_deg,"altitude_delta_km":a.altitude_delta_km})).collect());
    let Some(n) = r.norad_id else {
        reject!(if r
            .candidates
            .iter()
            .any(|a| a.decision == spacesafety::norad::Decision::Accepted)
        {
            "ambiguous"
        } else {
            "no_orbit_match"
        })
    };
    if records.iter().any(|c| {
        !crate::utc::timestamp(&c.at)
            .is_ok_and(|(_, t)| (0..=172_800_000).contains(&now.saturating_sub(t)))
    }) {
        reject!("stale_catalogue")
    }
    if samples.last().is_none_or(|s| s.epoch_ms < now)
        || samples[0].epoch_ms > now.saturating_add(21 * 86_400_000)
    {
        reject!("outside_window")
    }
    if origins && db.query_row("SELECT EXISTS(SELECT 1 FROM itc_origins i JOIN trajectories t ON t.id=i.trajectory_id WHERE t.object_id=? AND i.norad_id<>?)",params![o.id,n],|r|r.get::<_,bool>(0))?{reject!("origin_conflict")}
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM objects WHERE norad_id=?)",
        [n],
        |r| r.get::<_, bool>(0),
    )? {
        reject!("already_assigned")
    }
    Ok((Some(n), row))
}

fn execute(db: &mut Connection, apply: bool, now: i64) -> Result<Value> {
    let tx = db.transaction()?;
    let objects=tx.prepare("SELECT id,object_name,operator_id FROM objects WHERE alive=1 AND norad_id IS NULL ORDER BY id")?
        .query_map([],|r|Ok(Object{id:r.get(0)?,name:r.get(1)?,owner:r.get(2)?}))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut by_name: HashMap<String, Vec<Record>> = objects
        .iter()
        .map(|o| (o.name.to_ascii_uppercase(), Vec::new()))
        .collect();
    if !objects.is_empty() {
        let mut stmt=tx.prepare("SELECT sat_name,norad_id,NULLIF(trim(decay),'') IS NOT NULL,inclination_deg,apogee_km,perigee_km,updated_at FROM space_track_satcat WHERE sat_name IS NOT NULL ORDER BY norad_id")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            if let Some(group) = by_name.get_mut(&r.get_ref(0)?.as_str()?.to_ascii_uppercase()) {
                group.push(Record {
                    number: r.get(1)?,
                    decayed: r.get(2)?,
                    inc: r.get(3)?,
                    ap: r.get(4)?,
                    pe: r.get(5)?,
                    at: r.get(6)?,
                });
            }
        }
    }
    let origins = tx.table_exists(None, "itc_origins")?;
    let mut seen = HashSet::new();
    let mut repeated = HashSet::new();
    let mut results = Vec::new();
    for o in &objects {
        let (n, row) = inspect(&tx, o, &by_name[&o.name.to_ascii_uppercase()], now, origins)?;
        if let Some(id) = n
            && !seen.insert(id)
        {
            repeated.insert(id);
        }
        results.push((n, row));
    }
    let at = store::utc(&tx, now)?;
    let mut resolved = 0;
    let mut items = Vec::new();
    for (o, (n, mut row)) in objects.iter().zip(results) {
        if let Some(id) = n {
            if repeated.contains(&id) {
                row["reason"] = json!("multiple_objects")
            } else {
                if apply && tx.execute("UPDATE objects SET norad_id=?1,updated_at=?2 WHERE id=?3 AND operator_id=?4 AND object_name=?5 AND alive=1 AND norad_id IS NULL",params![id,at,o.id,o.owner,o.name])?!=1{return Err("object changed during backfill".into())}
                row["norad_id"] = json!(id);
                resolved += 1;
            }
        }
        items.push(row);
    }
    tx.commit()?;
    Ok(
        json!({"apply":apply,"source":"space-track-satcat","checked":items.len(),"resolved":resolved,"updated":if apply{resolved}else{0},"unresolved":items.len()-resolved,"items":items}),
    )
}
#[cfg(test)]
mod tests;
