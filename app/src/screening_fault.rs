//! At most one fault for the current local scheduler generation.
//! Never persist a parser message, credential, file path or trajectory body.
use rusqlite::{Connection, OptionalExtension};

const TABLE: &str = "CREATE TABLE ss_scheduler_fault(singleton INTEGER PRIMARY KEY CHECK(singleton=1), generation TEXT NOT NULL, job_id TEXT NOT NULL, reason TEXT NOT NULL, stopped_at TEXT NOT NULL)";

pub(crate) struct Fault {
    pub job: String,
    pub reason: String,
    pub at: String,
}

fn present(db: &Connection) -> rusqlite::Result<bool> {
    let sql: Option<String> = db
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name='ss_scheduler_fault'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    match sql.as_deref() {
        None => Ok(false),
        Some(TABLE) => Ok(true),
        Some(_) => Err(rusqlite::Error::InvalidQuery),
    }
}

pub(crate) fn read(db: &Connection) -> rusqlite::Result<Option<Fault>> {
    if !present(db)?
        || !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='ss_scheduler')",
            [],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(None);
    }
    db.query_row(
        "SELECT f.job_id,f.reason,f.stopped_at FROM ss_scheduler_fault f
        JOIN ss_scheduler s ON s.generation=f.generation WHERE f.singleton=1",
        [],
        |r| {
            Ok(Fault {
                job: r.get(0)?,
                reason: r.get(1)?,
                at: r.get(2)?,
            })
        },
    )
    .optional()
}

#[cfg(feature = "worker")]
pub(crate) fn clear(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    if present(tx)? {
        tx.execute_batch("DROP TABLE ss_scheduler_fault")?;
    }
    Ok(())
}

#[cfg(feature = "worker")]
pub(crate) fn record(
    tx: &rusqlite::Transaction<'_>,
    generation: &str,
    reason: &str,
    at: &str,
) -> rusqlite::Result<()> {
    tx.execute_batch(TABLE)?;
    let inserted=tx.execute("INSERT INTO ss_scheduler_fault
        SELECT 1,?1,id,?2,?3 FROM screening_jobs WHERE status='rust_pending' ORDER BY seq,id LIMIT 1",
        [generation,reason,at])?;
    if inserted != 1 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(())
}
