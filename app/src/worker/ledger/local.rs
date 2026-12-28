//! One bounded, local business job. No durable lease or schema change is needed:
//! SQLite serializes writers and rolls the entire job back on process death.
use super::*;
use rusqlite::Transaction;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::Instant;

const WORKER: &str = "rust-local";
const BUDGET: Duration = Duration::from_secs(2);

pub fn run(key: Option<&str>) -> Result<Value> {
    let mut db = store::connect(if key.is_some() {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    })?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL;")?;
    let (tx, report) = process(&mut db, key)?;
    tx.commit()?;
    Ok(report)
}

fn party(tx: &Transaction<'_>, id: &str, secondary: bool) -> Result<Value> {
    let (owner, kind, source, threshold): (String, String, String, Option<f64>) = tx.query_row(
        "SELECT t.operator_id,t.upload_type,t.state_source,t.auto_relinquish_pc_threshold
         FROM trajectories t JOIN objects o ON t.object_id=o.id AND o.operator_id=t.operator_id
         JOIN operators p ON p.id=t.operator_id WHERE t.id=?1
         AND (t.companion_id IS NULL OR EXISTS(SELECT 1 FROM trajectories c
            WHERE c.id=t.companion_id AND c.operator_id=t.operator_id AND c.object_id=t.object_id
            AND c.upload_type IN ('candidate','definitive')))",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    if !matches!(kind.as_str(), "definitive" | "hypothetical" | "candidate")
        || (secondary && kind == "hypothetical")
        || !matches!(source.as_str(), "operator_ephemeris" | "spacex_optical")
    {
        return Err("unsupported trajectory role or source".into());
    }
    Ok(json!([owner, kind, source, threshold]))
}

pub mod scheduler;
pub mod sweep;
#[cfg(test)]
mod tests;

fn validate(tx: &Transaction<'_>, write: bool) -> Result<()> {
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='replay_meta')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Err("isolated replay must use coordinate-resume".into());
    }
    if write {
        let mode: String = tx.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
        if !matches!(mode.as_str(), "wal" | "delete" | "truncate" | "persist") {
            return Err("durable SQLite journal required".into());
        }
    }
    Ok(())
}

enum Mode<'a> {
    Preview,
    Confirm(&'a str),
    Scheduled,
}

fn process<'a>(db: &'a mut Connection, key: Option<&str>) -> Result<(Transaction<'a>, Value)> {
    let tx = db.transaction_with_behavior(if key.is_some() {
        TransactionBehavior::Immediate
    } else {
        TransactionBehavior::Deferred
    })?;
    validate(&tx, key.is_some())?;
    if scheduler::owned(&tx)? {
        return Err("queue reserved by Rust scheduler; use scheduler status".into());
    }
    let (pending,dispatched):(i64,i64)=tx.query_row("SELECT count(*) FILTER(WHERE status='pending'),
        count(*) FILTER(WHERE status='dispatched') FROM screening_jobs WHERE status IN ('pending','dispatched')",
        [],|r|Ok((r.get(0)?,r.get(1)?)))?;
    if dispatched > 0 || pending == 0 {
        if key.is_some() {
            return Err("queue changed or another dispatch is active".into());
        }
        return Ok((
            tx,
            json!({"status":if dispatched>0{"busy"}else{"empty"},"pending":pending,"dispatched":dispatched}),
        ));
    }
    let report = head(&tx, key.map_or(Mode::Preview, Mode::Confirm), Some(pending))?;
    Ok((tx, report))
}

fn head(tx: &Transaction<'_>, mode: Mode<'_>, pending: Option<i64>) -> Result<Value> {
    let start = Instant::now();
    let check = || {
        if start.elapsed() >= BUDGET {
            Err(spacesafety::Error::Deadline)
        } else {
            Ok(())
        }
    };
    let state = if matches!(mode, Mode::Scheduled) {
        "rust_pending"
    } else {
        "pending"
    };
    let now = now_ms()?;
    let (d, seq, created) = tx.query_row(
        "SELECT id,trajectory_id,against_trajectory_id,attempts,seq,created_at,
        worker_id IS NULL AND dispatched_at IS NULL AND completed_at IS NULL
        FROM screening_jobs WHERE status=?1 ORDER BY seq,id LIMIT 1",
        [state],
        |r| {
            let attempts: i64 = r.get(3)?;
            Ok((
                Dispatch {
                    id: r.get(0)?,
                    primary: r.get(1)?,
                    secondary: r.get(2)?,
                    attempt: if (0..3).contains(&attempts) && r.get::<_, bool>(6)? {
                        attempts + 1
                    } else {
                        0
                    },
                    worker: if matches!(mode, Mode::Scheduled) {
                        "rust-scheduler"
                    } else {
                        WORKER
                    }
                    .into(),
                    issued_ms: now,
                },
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        },
    )?;
    if d.attempt == 0 || d.id.is_empty() {
        return Err("inconsistent or exhausted queue head".into());
    }
    let a = party(tx, &d.primary, false)?;
    let b = party(tx, &d.secondary, true)?;
    let (job, _, _) = d.job(tx)?;
    let mut digest = Vec::new();
    let approaches = job::evaluate(Some(tx), &mut digest, &job, check)?;
    check()?;
    let mut hash = Sha256::new();
    hash.update(
        json!([
            "screen-next",
            env!("CARGO_PKG_VERSION"),
            d.id,
            d.attempt,
            seq,
            created,
            a,
            b
        ])
        .to_string(),
    );
    hash.update(&digest);
    let fingerprint = format!("{:x}", hash.finalize());
    if !matches!(mode, Mode::Preview) {
        if let Mode::Confirm(expected) = mode
            && expected != fingerprint
        {
            return Err("queue head or inputs changed; preview again".into());
        }
        let changed=tx.execute("UPDATE screening_jobs SET status='dispatched',attempts=attempts+1,worker_id=?2,dispatched_at=?3
            WHERE id=?1 AND status=?5 AND attempts=?4",params![d.id,d.worker,utc(tx,now)?,d.attempt-1,state])?;
        if changed != 1 {
            return Err("queue head changed".into());
        }
        let result = ScreeningResult {
            job_id: d.key(),
            status: JobStatus::Completed as i32,
            approaches,
            input_sha256: digest,
            ..Default::default()
        };
        settle(tx, &d, &result, now_ms()?)?;
        check()?;
        return Ok(
            json!({"status":"completed","job_id":d.id,"attempt":d.attempt,
            "cdms":result.approaches.len(),"pending":pending.map(|n|n-1)}),
        );
    }
    Ok(
        json!({"status":"preview","job_id":d.id,"attempt":d.attempt,"pending":pending,
        "primary":d.primary,"secondary":d.secondary,"cdms":approaches.len(),"confirmation":fingerprint}),
    )
}
