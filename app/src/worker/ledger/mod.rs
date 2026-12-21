//! Durable screening transitions. Only isolated replay databases are writable.
mod cdm;
pub mod coordinator;
use crate::screening_schema as schema;
#[cfg(test)]
mod tests;

use super::{
    job,
    wire::{JobStatus, ScreeningJob, ScreeningResult, TrajectorySample},
};
use crate::{Result, store};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::json;
use std::{sync::atomic::AtomicBool, time::Duration};

const LEASE_MS: i64 = 300_000;

fn utc(db: &Connection, ms: i64) -> Result<String> {
    Ok(db.query_row(
        "SELECT strftime('%Y-%m-%dT%H:%M:%fZ',?1/1000.0,'unixepoch')",
        [ms],
        |r| r.get(0),
    )?)
}

fn now_ms() -> Result<i64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}

struct Dispatch {
    id: String,
    attempt: i64,
    worker: String,
    issued_ms: i64,
    primary: String,
    secondary: String,
}
impl Dispatch {
    fn key(&self) -> String {
        format!("{}:{}", self.id, self.attempt)
    }

    fn job(&self, db: &Connection) -> Result<(ScreeningJob, Option<i64>, Option<i64>)> {
        let stub = |id: &str| {
            db.query_row(
                "SELECT t.object_id,t.state_source,o.norad_id,o.hard_body_radius
             FROM trajectories t JOIN objects o ON t.object_id=o.id WHERE t.id=?1",
                [id],
                |r| {
                    Ok((
                        TrajectorySample {
                            trajectory_id: id.into(),
                            object_id: r.get(0)?,
                            state_source: r.get(1)?,
                            hard_body_radius_km: r.get::<_, f64>(3)? / 1000.,
                            ..Default::default()
                        },
                        r.get::<_, Option<i64>>(2)?,
                    ))
                },
            )
        };
        let (a, first) = stub(&self.primary)?;
        let (b, second) = stub(&self.secondary)?;
        Ok((
            ScreeningJob {
                job_id: self.key(),
                primary: Some(a),
                secondary: Some(b),
                max_sample_points: 4000,
            },
            first,
            second,
        ))
    }

    fn failure<'a>(&'a self, error: &str) -> Option<(&'a str, &'static str)> {
        let (reason, tail) = error.rsplit_once(" (")?;
        if reason.contains('(') || reason.contains(')') {
            return None;
        }
        let (side, id) = tail.strip_suffix(')')?.split_once('=')?;
        let affected = match side {
            "primary" if id == self.primary => &self.primary,
            "secondary" if id == self.secondary => &self.secondary,
            _ => return None,
        };
        let lower = reason.to_ascii_lowercase();
        let contains = |words: &[&str]| words.iter().any(|word| lower.contains(word));
        let fetch = contains(&[
            "not available",
            "fetch",
            "download",
            "missing file",
            "no such trajectory",
        ]);
        let sample = contains(&[
            "interpolat",
            "sample point",
            "sample trajectory",
            "sampling",
            "state at ",
        ]) || lower.contains("outside ") && lower.contains("span");
        match (fetch, sample) {
            (true, false) => Some((affected, "unknown_trajectory_fetching_error")),
            (false, true) => Some((affected, "failed_interpolation")),
            _ => None,
        }
    }
}

fn claim(db: &mut Connection, worker: &str, now: i64) -> Result<Option<Dispatch>> {
    if worker.is_empty() || worker.len() > 128 {
        return Err("invalid worker".into());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let at = utc(&tx, now)?;
    let cutoff = utc(&tx, now.checked_sub(LEASE_MS).ok_or("lease underflow")?)?;
    tx.execute(
        "UPDATE screening_jobs SET status=CASE WHEN attempts>=3 THEN 'failed' ELSE 'pending' END,
        completed_at=CASE WHEN attempts>=3 THEN ?1 ELSE NULL END,worker_id=NULL,dispatched_at=NULL,
        last_error='Dispatch lease expired' WHERE status='dispatched' AND dispatched_at<=?2",
        params![at, cutoff],
    )?;
    let row = tx
        .query_row(
            "UPDATE screening_jobs SET status='dispatched',worker_id=?1,dispatched_at=?2,
        attempts=attempts+1,completed_at=NULL WHERE id=(SELECT id FROM screening_jobs
        WHERE status='pending' AND attempts BETWEEN 0 AND 2 ORDER BY seq,id LIMIT 1)
        RETURNING id,attempts,trajectory_id,against_trajectory_id",
            params![worker, at],
            |r| {
                Ok(Dispatch {
                    id: r.get(0)?,
                    attempt: r.get(1)?,
                    primary: r.get(2)?,
                    secondary: r.get(3)?,
                    issued_ms: now,
                    worker: worker.into(),
                })
            },
        )
        .optional()?;
    tx.commit()?;
    Ok(row)
}

fn finish(db: &mut Connection, d: &Dispatch, result: &ScreeningResult, now: i64) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    settle(&tx, d, result, now)?;
    tx.commit()?;
    Ok(())
}

fn settle(
    tx: &rusqlite::Transaction<'_>,
    d: &Dispatch,
    result: &ScreeningResult,
    now: i64,
) -> Result<()> {
    if result.job_id != d.key() || !matches!(now.checked_sub(d.issued_ms), Some(0..LEASE_MS)) {
        return Err("wrong or expired dispatch".into());
    }
    let at = utc(tx, now)?;
    let completed = result.status() == JobStatus::Completed && result.error.is_empty();
    let retry = result.status() == JobStatus::Timeout && d.attempt < 3;
    let status = if completed {
        "completed"
    } else if retry {
        "pending"
    } else {
        "failed"
    };
    let changed=tx.execute("UPDATE screening_jobs SET status=?1,completed_at=CASE WHEN ?1='pending' THEN NULL ELSE ?2 END,
        last_error=?3,worker_id=CASE WHEN ?1='pending' THEN NULL ELSE worker_id END,
        dispatched_at=CASE WHEN ?1='pending' THEN NULL ELSE dispatched_at END
        WHERE id=?4 AND status='dispatched' AND attempts=?5 AND worker_id=?6 AND dispatched_at=?7
        AND trajectory_id=?8 AND against_trajectory_id=?9",
        params![status,at,(!completed).then_some(if retry{"worker timeout"}else{"screening failed"}),
        d.id,d.attempt,d.worker,utc(tx,d.issued_ms)?,d.primary,d.secondary])?;
    if changed != 1 {
        return Err("stale or duplicate result".into());
    }
    if completed {
        cdm::persist(tx, d, &result.approaches, &at)?;
        tx.execute(
            "UPDATE trajectories SET screened_status='screened',screened_at=?2 WHERE id=?1
          AND screened_status='not_screened' AND NOT EXISTS(
          SELECT 1 FROM screening_jobs WHERE trajectory_id=?1 AND status<>'completed')",
            params![d.primary, at],
        )?;
        crate::candidates::promote(tx, &d.primary, &at)?;
    } else if result.status() == JobStatus::Failed
        && let Some((id, status)) = d.failure(&result.error)
    {
        tx.execute(
            "UPDATE trajectories SET screened_status=?2,screened_at=?3
           WHERE id=?1 AND screened_status='not_screened'",
            params![id, status, at],
        )?;
    }
    Ok(())
}

// Copy identifiers and metadata only. Neither files nor credentials enter the queue database.
fn seed(
    db: &mut Connection,
    source: &Connection,
    epoch: i64,
    explicit: Option<&[String]>,
) -> Result<usize> {
    let tx = db.transaction()?;
    let n = seed_into(&tx, source, epoch, explicit)?;
    tx.commit()?;
    Ok(n)
}

fn seed_into(
    tx: &rusqlite::Transaction<'_>,
    source: &Connection,
    epoch: i64,
    explicit: Option<&[String]>,
) -> Result<usize> {
    tx.execute_batch(schema::SCHEMA)?;
    let selected;
    let ids = if let Some(ids) = explicit {
        ids
    } else {
        let mut q=source.prepare("WITH ranked AS (SELECT i.norad_id,t.id,
        row_number() OVER(PARTITION BY i.norad_id ORDER BY i.epoch DESC,i.received_at DESC,t.id) AS n
        FROM itc_origins i JOIN trajectories t ON t.id=i.trajectory_id WHERE t.file_format='itc')
        SELECT id FROM ranked WHERE n=1 ORDER BY norad_id LIMIT 65")?;
        selected = q
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        &selected
    };
    if !(2..=64).contains(&ids.len()) {
        return Err("expected 2-64 distinct targets".into());
    }
    let mut q=source.prepare("SELECT coalesce(i.norad_id,o.norad_id),t.id,t.object_id,t.operator_id,t.state_source,t.created_at,t.companion_id,
        o.object_name,o.maneuverability,coalesce(p.name,'UNKNOWN'),t.upload_type,t.file_format
        FROM trajectories t JOIN objects o ON o.id=t.object_id AND o.operator_id=t.operator_id
        LEFT JOIN itc_origins i ON i.trajectory_id=t.id
        LEFT JOIN operators p ON o.operator_id=p.id WHERE t.id=?1
        AND (i.norad_id IS NULL OR o.norad_id IS NULL OR i.norad_id=o.norad_id)")?;
    let mut known = std::collections::HashSet::new();
    for (index, id) in ids.iter().enumerate() {
        let mut rows = q.query([id])?;
        let r = rows
            .next()?
            .ok_or("missing or inconsistent trajectory metadata")?;
        let s = |i| r.get::<_, String>(i);
        let norad = r.get::<_, Option<i64>>(0)?;
        if norad.is_some_and(|n| n <= 0 || !known.insert(n))
            || (explicit.is_none() && (norad.is_none() || r.get::<_, Option<String>>(6)?.is_some()))
        {
            return Err("invalid or duplicate target metadata".into());
        }
        tx.execute(
            "INSERT OR IGNORE INTO operators(id,name,created_at,updated_at) VALUES(?1,?2,?3,?3)",
            params![s(3)?, s(9)?, s(5)?],
        )?;
        tx.execute("INSERT INTO objects(id,operator_id,object_name,norad_id,hard_body_radius,maneuverability,created_at,updated_at)
          VALUES(?1,?2,?3,?4,0,?5,?6,?6)",params![s(2)?,s(3)?,s(7)?,norad,r.get::<_,bool>(8)?,s(5)?])?;
        tx.execute("INSERT INTO trajectories(id,object_id,operator_id,state_source,created_at,uploaded_at,file_format,upload_type,seq)
          VALUES(?1,?2,?3,?4,?5,?5,?8,?6,?7)",params![s(1)?,s(2)?,s(3)?,s(4)?,s(5)?,s(10)?,index as i64+1,s(11)?])?;
    }
    let mut seq = 0;
    let created = utc(tx, epoch)?;
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[i + 1..] {
            seq += 1;
            tx.execute(
                "INSERT INTO screening_jobs(id,trajectory_id,against_trajectory_id,created_at,seq)
              VALUES(?1,?2,?3,?5,?4)",
                params![format!("{epoch}-{}", seq - 1), a, b, seq as i64, created],
            )?;
        }
    }
    Ok(seq)
}

pub fn replay() -> Result<()> {
    let source = store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut db = Connection::open_in_memory()?;
    let total = seed(&mut db, &source, now_ms()?, None)?;
    let mut pairs = vec![];
    while let Some(d) = claim(&mut db, "local", now_ms()?)? {
        let (job, first, second) = d.job(&db)?;
        let result = job::execute(job, &AtomicBool::new(false), Duration::from_secs(30));
        finish(&mut db, &d, &result, now_ms()?)?;
        if result.status() == JobStatus::Completed {
            pairs
                .push(json!({"primary":first,"secondary":second,"events":result.approaches.len()}));
        }
    }
    if pairs.len() != total {
        return Err("incomplete replay".into());
    }
    let (events, cdms) = db.query_row(
        "SELECT (SELECT count(*) FROM events),(SELECT count(*) FROM cdms)",
        [],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
    )?;
    println!(
        "{}",
        json!({"scope":"in-memory ITC job replay","pairs":pairs,"events":events,"cdms":cdms})
    );
    Ok(())
}
