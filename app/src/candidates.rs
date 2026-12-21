//! Historical candidate review. The default command opens the business store read-only.
use crate::{Result, store};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const PAGE: usize = 128;
const EXAMPLES: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Decision {
    Eligible,
    ReadOnlyHistory,
    NotScreened,
    InvalidThreshold,
    NoJobs,
    Unfinished,
    InvalidPair,
    UnknownPc,
    AboveThreshold,
    CatalogConflict,
    NewerTrajectory,
}
impl Decision {
    fn label(self) -> &'static str {
        match self {
            Self::Eligible => "eligible",
            Self::ReadOnlyHistory => "historical_ocm",
            Self::NotScreened => "not_screened",
            Self::InvalidThreshold => "invalid_threshold",
            Self::NoJobs => "no_primary_jobs",
            Self::Unfinished => "unfinished_jobs",
            Self::InvalidPair => "invalid_pair_or_window",
            Self::UnknownPc => "unknown_or_invalid_pc",
            Self::AboveThreshold => "pc_above_threshold",
            Self::CatalogConflict => "catalog_conflict",
            Self::NewerTrajectory => "newer_trajectory",
        }
    }
}

struct Review {
    decision: Decision,
    jobs: i64,
    cdms: i64,
    worst: Option<f64>,
    threshold: Option<f64>,
}
impl Review {
    fn inspect(tx: &Transaction<'_>, id: &str) -> Result<Option<Self>> {
        // Keep each lookup indexed by the candidate ID. No trajectory files or CDM documents.
        let Some((history,screened,threshold))=tx.query_row(
            "SELECT lower(file_format)='ocm',screened_status='screened',
             CASE WHEN typeof(auto_relinquish_pc_threshold) IN ('integer','real')
               AND auto_relinquish_pc_threshold BETWEEN 0 AND 1 THEN auto_relinquish_pc_threshold END
             FROM trajectories WHERE id=?1 AND upload_type='candidate'",[id],
            |r|Ok((r.get::<_,bool>(0)?,r.get::<_,bool>(1)?,r.get::<_,Option<f64>>(2)?))
        ).optional()? else{return Ok(None)};
        let (jobs, unfinished, invalid) = tx.query_row(
            "SELECT count(*),count(*) FILTER(WHERE j.status<>'completed'),
              count(*) FILTER(WHERE b.id IS NULL OR a.object_id=b.object_id OR
                NOT coalesce(max(julianday(a.start_at),julianday(b.start_at)) <
                  min(julianday(a.end_at),julianday(b.end_at)),0))
             FROM screening_jobs j JOIN trajectories a ON a.id=j.trajectory_id
             LEFT JOIN trajectories b ON b.id=j.against_trajectory_id WHERE j.trajectory_id=?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )?;
        let (cdms,unknown,worst)=tx.query_row(
            "SELECT count(*),count(*) FILTER(WHERE typeof(probability_of_collision) NOT IN ('real','integer')
                OR probability_of_collision NOT BETWEEN 0 AND 1),
             max(CASE WHEN probability_of_collision BETWEEN 0 AND 1 THEN probability_of_collision END)
             FROM cdms WHERE trajectory1_id=?1 OR trajectory2_id=?1",[id],
             |r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,Option<f64>>(2)?))
        )?;
        let decision = if history {
            Decision::ReadOnlyHistory
        } else if !screened {
            Decision::NotScreened
        } else if let Some(limit) = threshold {
            if jobs == 0 {
                Decision::NoJobs
            } else if unfinished != 0 {
                Decision::Unfinished
            } else if invalid != 0 {
                Decision::InvalidPair
            } else if unknown != 0 {
                Decision::UnknownPc
            } else if worst.is_some_and(|p| p > limit) {
                Decision::AboveThreshold
            } else {
                catalog_decision(tx, id)?
            }
        } else {
            Decision::InvalidThreshold
        };
        Ok(Some(Self {
            decision,
            jobs,
            cdms,
            worst: if unknown == 0 { worst } else { None },
            threshold,
        }))
    }
}

fn catalog_decision(tx: &Transaction<'_>, id: &str) -> Result<Decision> {
    // A stale candidate must not replace a newer reference, including one not yet screened.
    let (conflict,newer)=tx.query_row(
        "SELECT julianday(t.uploaded_at) IS NULL OR o.id IS NULL OR o.operator_id<>t.operator_id
          OR (c.trajectory_id IS NOT NULL AND (p.id IS NULL OR p.object_id<>t.object_id
            OR p.state_source<>t.state_source OR p.upload_type NOT IN ('candidate','definitive')))
          OR EXISTS(SELECT 1 FROM trajectories u WHERE u.object_id=t.object_id AND u.state_source=t.state_source
            AND u.id<>t.id AND u.upload_type IN ('candidate','definitive')
            AND (julianday(u.uploaded_at) IS NULL OR (julianday(u.uploaded_at)=julianday(t.uploaded_at) AND u.seq=t.seq))),
          EXISTS(SELECT 1 FROM trajectories u WHERE u.object_id=t.object_id AND u.state_source=t.state_source
            AND u.id<>t.id AND u.upload_type IN ('candidate','definitive')
            AND (julianday(u.uploaded_at),u.seq)>(julianday(t.uploaded_at),t.seq))
         FROM trajectories t LEFT JOIN objects o ON o.id=t.object_id
         LEFT JOIN catalog c ON c.object_id=t.object_id AND c.state_source=t.state_source
         LEFT JOIN trajectories p ON p.id=c.trajectory_id WHERE t.id=?1",[id],
        |r|Ok((r.get::<_,bool>(0)?,r.get::<_,bool>(1)?)))?;
    Ok(if conflict {
        Decision::CatalogConflict
    } else if newer {
        Decision::NewerTrajectory
    } else {
        Decision::Eligible
    })
}

// Both the worker result and the historical sweep run this inside an immediate transaction.
fn settle(tx: &Transaction<'_>, id: &str, at: &str, apply: bool) -> Result<Option<Review>> {
    let Some(review) = Review::inspect(tx, id)? else {
        return Ok(None);
    };
    if apply && review.decision == Decision::Eligible {
        let changed=tx.execute("UPDATE trajectories SET upload_type='definitive',screened_status='candidate_to_definitive'
          WHERE id=?1 AND upload_type='candidate' AND screened_status='screened'",[id])?;
        let written=tx.execute("INSERT INTO catalog(object_id,state_source,trajectory_id,updated_at)
          SELECT object_id,state_source,id,?2 FROM trajectories WHERE id=?1
          ON CONFLICT(object_id,state_source) DO UPDATE SET trajectory_id=excluded.trajectory_id,updated_at=excluded.updated_at",
          params![id,at])?;
        if changed != 1 || written != 1 {
            return Err("candidate or catalog update lost".into());
        }
    }
    Ok(Some(review))
}

#[cfg(feature = "worker")]
pub(crate) fn promote(tx: &Transaction<'_>, id: &str, at: &str) -> Result<()> {
    settle(tx, id, at, true)?;
    Ok(())
}

fn sweep(db: &mut Connection, apply: bool) -> Result<Value> {
    let tx = db.transaction_with_behavior(if apply {
        TransactionBehavior::Immediate
    } else {
        TransactionBehavior::Deferred
    })?;
    let at: String = tx.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |r| {
        r.get(0)
    })?;
    let mut counts = BTreeMap::<&str, usize>::new();
    let mut examples = Vec::new();
    let mut total = 0;
    let mut cursor = None::<i64>;
    loop {
        // Close the query before updating the same table. The primary rowid never changes.
        let ids = {
            let mut q = tx.prepare(
                "SELECT rowid,id FROM trajectories WHERE upload_type='candidate'
                AND rowid>=?1 ORDER BY rowid LIMIT ?2",
            )?;
            q.query_map(params![cursor.unwrap_or(i64::MIN), PAGE as i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if ids.is_empty() {
            break;
        }
        for (row, id) in ids {
            cursor = row.checked_add(1);
            let r = settle(&tx, &id, &at, apply)?.ok_or("candidate disappeared during review")?;
            *counts.entry(r.decision.label()).or_default() += 1;
            total += 1;
            if examples.len() < EXAMPLES {
                examples.push(
                    json!({"trajectory_id":id,"decision":r.decision.label(),"primary_jobs":r.jobs,
                    "historical_cdms":r.cdms,"maximum_pc":r.worst,"threshold":r.threshold}),
                );
            }
        }
        if cursor.is_none() {
            break;
        }
    }
    tx.commit()?;
    let eligible = counts.get("eligible").copied().unwrap_or_default();
    Ok(
        json!({"mode":if apply{"apply"}else{"preview"},"reviewed":total,"eligible":eligible,
        "promoted":if apply{eligible}else{0},"counts":counts,"examples":examples,"truncated":total>EXAMPLES}),
    )
}

pub fn run(apply: bool) -> Result<Value> {
    let flags = if apply {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    sweep(&mut store::connect(flags)?, apply)
}

#[cfg(test)]
mod tests;
