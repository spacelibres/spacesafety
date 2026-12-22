//! Owner-only progress for jobs initiated by a particular upload.
use super::*;
use rusqlite::OptionalExtension;

#[derive(Default)]
struct Counts {
    total: i64,
    legacy: i64,
    reserved: i64,
    dispatched: i64,
    completed: i64,
    failed: i64,
}

impl Counts {
    fn state(&self, status: &str, paused: bool) -> &'static str {
        if self.failed > 0
            || matches!(
                status,
                "unknown_trajectory_fetching_error" | "failed_interpolation"
            )
        {
            "failed"
        } else if status == "superseded" {
            "superseded"
        } else if self.total == 0 {
            "no_jobs"
        } else if self.total
            != self.legacy + self.reserved + self.dispatched + self.completed + self.failed
        {
            "inconsistent"
        } else if self.reserved > 0 && paused {
            "blocked"
        } else if self.dispatched > 0 {
            "processing"
        } else if self.legacy + self.reserved > 0 {
            "queued"
        } else if self.completed == self.total
            && matches!(status, "screened" | "candidate_to_definitive")
        {
            "completed"
        } else {
            "inconsistent"
        }
    }
}

pub(super) fn progress(db: &Connection, id: &str, owner: &str) -> Api<Reply> {
    Ok(json_reply(200, json!(snapshot(db, id, owner)?)))
}
#[derive(serde::Serialize)]
pub(super) struct Progress<'a> {
    pub trajectory_id: &'a str,
    pub state: &'static str,
    pub screened_status: String,
    pub jobs: Jobs,
    pub fault: Value,
    pub cdms: Option<Messages>,
}
#[derive(serde::Serialize)]
pub(super) struct Jobs {
    pub total: i64,
    pub queued: i64,
    pub processing: i64,
    pub completed: i64,
    pub failed: i64,
}
#[derive(serde::Serialize)]
pub(super) struct Messages {
    pub total: i64,
    pub unknown_pc: i64,
}
pub(super) fn snapshot<'a>(db: &Connection, id: &'a str, owner: &str) -> Api<Progress<'a>> {
    let (status, private): (String, bool) = db
        .query_row(
            "SELECT screened_status,upload_type='hypothetical'
        FROM trajectories WHERE id=?1 AND operator_id=?2",
            [id, owner],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| Failure::missing(format!("trajectory {id} not found")))?;
    let counts = db.query_row(
        "SELECT count(*),count(*) FILTER(WHERE status='pending'),
        count(*) FILTER(WHERE status='rust_pending'),count(*) FILTER(WHERE status='dispatched'),
        count(*) FILTER(WHERE status='completed'),count(*) FILTER(WHERE status='failed')
        FROM screening_jobs WHERE trajectory_id=?1",
        [id],
        |r| {
            Ok(Counts {
                total: r.get(0)?,
                legacy: r.get(1)?,
                reserved: r.get(2)?,
                dispatched: r.get(3)?,
                completed: r.get(4)?,
                failed: r.get(5)?,
            })
        },
    )?;
    let fault = if counts.reserved > 0 {
        crate::screening_fault::read(db)?
    } else {
        None
    };
    let state = counts.state(&status, fault.is_some());
    let reason = if let Some(f) = fault
        && state == "blocked"
    {
        let own: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM screening_jobs WHERE trajectory_id=?1
            AND id=?2 AND status='rust_pending')",
            [id, &f.job],
            |r| r.get(0),
        )?;
        if own {
            json!({"reason":f.reason,"stopped_at":f.at})
        } else {
            json!({"reason":"scheduler_paused"})
        }
    } else {
        Value::Null
    };
    // A partial or empty batch must never look like a completed negative result.
    let messages = if state == "completed" {
        db.query_row(
            "SELECT count(*),count(*) FILTER(WHERE probability_of_collision IS NULL)
            FROM cdms WHERE trajectory1_id=?1 AND operator1_id=?2 AND is_hypothetical=?3",
            rusqlite::params![id, owner, private],
            |r| {
                Ok(Messages {
                    total: r.get(0)?,
                    unknown_pc: r.get(1)?,
                })
            },
        )
        .map(Some)?
    } else {
        None
    };
    Ok(Progress {
        trajectory_id: id,
        state,
        screened_status: status,
        jobs: Jobs {
            total: counts.total,
            queued: counts.legacy + counts.reserved,
            processing: counts.dispatched,
            completed: counts.completed,
            failed: counts.failed,
        },
        fault: reason,
        cdms: messages,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_complete_batch_and_terminal_status() {
        let mut c = Counts::default();
        assert_eq!(c.state("screened", false), "no_jobs");
        c.total = 2;
        c.completed = 1;
        assert_eq!(c.state("screened", false), "inconsistent");
        c.dispatched = 1;
        assert_eq!(c.state("not_screened", false), "processing");
        c.dispatched = 0;
        c.failed = 1;
        assert_eq!(c.state("screened", false), "failed");
        c.failed = 0;
        c.completed = 2;
        assert_eq!(c.state("not_screened", false), "inconsistent");
        assert_eq!(c.state("candidate_to_definitive", false), "completed");
    }

    #[tokio::test]
    #[ignore = "requires local ITC observations"]
    async fn observed_progress() {
        let mut db = database(false).unwrap();
        let tx = db.transaction().unwrap();
        let mut query=tx.prepare("SELECT t.id,t.operator_id,(SELECT count(*) FROM screening_jobs j WHERE j.trajectory_id=t.id)
            FROM trajectories t JOIN itc_origins i ON t.id=i.trajectory_id ORDER BY t.id LIMIT 8").unwrap();
        let rows = query
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .unwrap();
        let mut checked = 0;
        for row in rows {
            let (id, operator, count) = row.unwrap();
            let body = progress(&tx, &id, &operator)
                .unwrap()
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes();
            let response: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(response["jobs"]["total"], count);
            if count == 0 {
                assert!(response["cdms"].is_null());
            }
            println!("observed ITC state={} jobs={count}", response["state"]);
            checked += 1;
        }
        assert!(checked > 0);
    }
}
