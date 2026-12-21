//! Durable routing of pending jobs. Ownership is explicit and never inferred from
//! a PID or a wall clock. Only one generation may commit a pair.
use super::*;
use crate::screening_fault;
use std::thread;

const TABLE: &str = "CREATE TABLE ss_scheduler(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1), generation TEXT NOT NULL,
    pid INTEGER NOT NULL, started TEXT NOT NULL, completed INTEGER NOT NULL DEFAULT 0)";
const INSERT: &str = "CREATE TRIGGER ss_scheduler_insert AFTER INSERT ON screening_jobs
    WHEN NEW.status='pending' BEGIN
    UPDATE screening_jobs SET status='rust_pending' WHERE rowid=NEW.rowid;
    END";
const REQUEUE: &str = "CREATE TRIGGER ss_scheduler_requeue AFTER UPDATE OF status ON screening_jobs
    WHEN NEW.status='pending' BEGIN
    UPDATE screening_jobs SET status='rust_pending' WHERE rowid=NEW.rowid;
    END";

struct Owner {
    generation: String,
    pid: u32,
    started: String,
    completed: i64,
}

pub(super) fn owned(tx: &Transaction<'_>) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='ss_scheduler')
        OR EXISTS(SELECT 1 FROM screening_jobs WHERE status='rust_pending')",
        [],
        |r| r.get(0),
    )?)
}

fn owner(tx: &Transaction<'_>) -> Result<Option<Owner>> {
    let mut definitions = tx.prepare("SELECT sql FROM sqlite_master WHERE name=?1")?;
    let mut present = 0;
    for (name, expected) in [
        ("ss_scheduler", TABLE),
        ("ss_scheduler_insert", INSERT),
        ("ss_scheduler_requeue", REQUEUE),
    ] {
        if let Some(sql) = definitions
            .query_row([name], |r| r.get::<_, String>(0))
            .optional()?
        {
            if sql.replace("\r\n", "\n") != expected {
                return Err("unrecognized scheduler schema".into());
            }
            present += 1;
        }
    }
    if present == 0 && !owned(tx)? {
        return Ok(None);
    }
    if present != 3 {
        return Err("incomplete scheduler state".into());
    }
    Ok(Some(tx.query_row(
        "SELECT generation,pid,started,completed FROM ss_scheduler WHERE singleton=1",
        [],
        |r| {
            Ok(Owner {
                generation: r.get(0)?,
                pid: r.get(1)?,
                started: r.get(2)?,
                completed: r.get(3)?,
            })
        },
    )?))
}

fn status(tx: &Transaction<'_>) -> Result<Value> {
    let current = owner(tx)?;
    let count = |s: &str| {
        tx.query_row(
            "SELECT count(*) FROM screening_jobs WHERE status=?1",
            [s],
            |r| r.get::<_, i64>(0),
        )
    };
    let pending = count("pending")?;
    let reserved = count("rust_pending")?;
    let next: Option<String> = tx
        .query_row(
            "SELECT id FROM screening_jobs WHERE status=?1 ORDER BY seq,id LIMIT 1",
            [if current.is_some() {
                "rust_pending"
            } else {
                "pending"
            }],
            |r| r.get(0),
        )
        .optional()?;
    let fault = screening_fault::read(tx)?;
    Ok(json!({"routing":if current.is_some(){"rust"}else{"legacy"},
        "fault":fault.map(|f|json!({"job_id":f.job,"reason":f.reason,"stopped_at":f.at})),
        "next_job_id":next,
        "owner":current.map(|o|json!({"generation":o.generation,"started_at":o.started,
            "pid_at_start":o.pid,"completed":o.completed})),
        "pending":pending+reserved,"legacy_pending":pending,"rust_pending":reserved,
        "dispatched":count("dispatched")?,"failed":count("failed")?}))
}

enum Command<'a> {
    Status,
    Start,
    Resume(&'a str),
    Release(&'a str),
}
impl<'a> Command<'a> {
    fn parse(args: &'a [String]) -> Result<Self> {
        match args {
            [] => Ok(Self::Status),
            [s] if s == "status" => Ok(Self::Status),
            [s, f] if s == "start" && f == "--apply" => Ok(Self::Start),
            [s, f, g] if s == "resume" && f == "--apply" => Ok(Self::Resume(g)),
            [s, f, g] if s == "release" && f == "--apply" => Ok(Self::Release(g)),
            _ => Err("expected scheduler status, start --apply, resume --apply GENERATION or release --apply GENERATION".into())
        }
    }
}

fn transfer(tx: &Transaction<'_>, command: Command<'_>) -> Result<Option<String>> {
    let current = owner(tx)?;
    match (&command, current) {
        (Command::Start, None) => (),
        (Command::Resume(g) | Command::Release(g), Some(o)) if *g == o.generation => (),
        _ => return Err("scheduler ownership changed; check scheduler status".into()),
    }
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM screening_jobs WHERE status='dispatched')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Err("outstanding dispatch; drain previous scheduler first".into());
    }
    screening_fault::clear(tx)?;
    if matches!(command, Command::Release(_)) {
        tx.execute_batch(
            "DROP TRIGGER ss_scheduler_insert; DROP TRIGGER ss_scheduler_requeue;
            UPDATE screening_jobs SET status='pending' WHERE status='rust_pending';
            DROP TABLE ss_scheduler;",
        )?;
        if owned(tx)? {
            return Err("scheduler release incomplete".into());
        }
        return Ok(None);
    }
    if matches!(command, Command::Start) {
        tx.execute_batch(TABLE)?;
        tx.execute_batch(INSERT)?;
        tx.execute_batch(REQUEUE)?;
    }
    let generation = store::uuid(tx)?;
    tx.execute(
        "INSERT INTO ss_scheduler(singleton,generation,pid,started) VALUES(1,?1,?2,?3)
        ON CONFLICT(singleton) DO UPDATE SET generation=excluded.generation,pid=excluded.pid,
        started=excluded.started,completed=0",
        params![generation, std::process::id(), utc(tx, now_ms()?)?],
    )?;
    tx.execute(
        "UPDATE screening_jobs SET status='rust_pending' WHERE status='pending'",
        [],
    )?;
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM screening_jobs WHERE status='pending')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Err("scheduler takeover incomplete".into());
    }
    Ok(Some(generation))
}

enum Tick {
    Idle,
    Worked,
    Retired,
}

fn tick(db: &mut Connection, generation: &str) -> Result<Tick> {
    // Poll in a read snapshot. Recheck ownership after obtaining the write lock.
    {
        let tx = db.transaction()?;
        if !owner(&tx)?.is_some_and(|o| o.generation == generation) {
            return Ok(Tick::Retired);
        }
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM screening_jobs WHERE status='rust_pending')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(Tick::Idle);
        }
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    validate(&tx, true)?;
    if !owner(&tx)?.is_some_and(|o| o.generation == generation) {
        return Ok(Tick::Retired);
    }
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM screening_jobs WHERE status IN ('dispatched','pending'))",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Err("unexpected legacy work while Rust owns queue".into());
    }
    // Keep the job and its diagnostic under the same ownership check and write lock.
    tx.execute_batch("SAVEPOINT screening_pair")?;
    if let Err(e) = head(&tx, Mode::Scheduled, None) {
        if tx.is_autocommit() || contention(e.as_ref()) {
            return Err(e);
        }
        tx.execute_batch("ROLLBACK TO screening_pair; RELEASE screening_pair")?;
        let reason = if e.is::<rusqlite::Error>() {
            "storage_error"
        } else if e.downcast_ref::<spacesafety::Error>() == Some(&spacesafety::Error::Deadline) {
            "deadline"
        } else {
            match e.downcast_ref::<job::InputError>() {
                Some(job::InputError::Unavailable { .. }) => "input_unavailable",
                Some(job::InputError::NoOverlap) => "no_overlap",
                None => "screening_error",
            }
        };
        screening_fault::record(&tx, generation, reason, &utc(&tx, now_ms()?)?)?;
        tx.commit()?;
        return Err(reason.into());
    }
    tx.execute_batch("RELEASE screening_pair")?;
    if tx.execute(
        "UPDATE ss_scheduler SET completed=completed+1 WHERE generation=?1",
        [generation],
    )? != 1
    {
        return Err("scheduler lost ownership".into());
    }
    tx.commit()?;
    Ok(Tick::Worked)
}

fn contention(e: &(dyn std::error::Error + 'static)) -> bool {
    e.downcast_ref::<rusqlite::Error>().is_some_and(|e| {
        matches!(
            e.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        )
    })
}

pub fn run(args: &[String]) -> Result<Value> {
    let command = Command::parse(args)?;
    let write = !matches!(command, Command::Status);
    let mut db = store::connect(if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    })?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL;")?;
    let tx = db.transaction_with_behavior(if write {
        TransactionBehavior::Immediate
    } else {
        TransactionBehavior::Deferred
    })?;
    validate(&tx, write)?;
    let generation = if write { transfer(&tx, command)? } else { None };
    let report = status(&tx)?;
    tx.commit()?;
    let Some(generation) = generation else {
        return Ok(report);
    };
    eprintln!("Rust scheduler acquired generation {generation}");
    loop {
        match tick(&mut db, &generation) {
            Ok(Tick::Idle) => thread::sleep(Duration::from_secs(1)),
            Ok(Tick::Worked) => thread::sleep(Duration::from_millis(20)),
            Ok(Tick::Retired) => return Ok(json!({"status":"retired","generation":generation})),
            Err(e) if contention(e.as_ref()) => {
                thread::sleep(Duration::from_millis(500));
            }
            Err(e) => {
                return Err(format!(
                    "scheduler stopped; check scheduler status before resume or release: {e}"
                )
                .into());
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_cdm_transaction_only_commits_diagnostic() {
        let (mut db, path) = super::super::tests::fixture();
        db.execute_batch("CREATE TRIGGER interrupt_cdm AFTER INSERT ON cdms BEGIN SELECT raise(ABORT,'private input'); END;").unwrap();
        let tx = db.transaction().unwrap();
        let g = transfer(&tx, Command::Start).unwrap().unwrap();
        tx.commit().unwrap();
        assert!(tick(&mut db, &g).is_err());
        let tx = db.transaction().unwrap();
        let report = status(&tx).unwrap();
        assert_eq!(report["fault"]["reason"], "storage_error");
        assert_eq!(report["fault"]["job_id"], "j1");
        assert!(!report.to_string().contains("private input"));
        assert_eq!(report["owner"]["completed"], 0);
        assert_eq!(
            super::super::tests::state(&tx),
            ("rust_pending".into(), 0, 0, 0)
        );
        tx.execute_batch("DROP TRIGGER interrupt_cdm;").unwrap();
        let next = transfer(&tx, Command::Resume(&g)).unwrap().unwrap();
        tx.commit().unwrap();
        assert!(matches!(tick(&mut db, &next).unwrap(), Tick::Worked));
        assert_eq!(
            super::super::tests::state(&db),
            ("completed".into(), 1, 1, 1)
        );
        assert!(screening_fault::read(&db).unwrap().is_none());
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn transfer_rolls_back_schema_and_rows_together() {
        let mut db = super::super::super::tests::db();
        let change = |db: &mut Connection, cmd: Command<'_>| -> Result<Option<String>> {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let g = transfer(&tx, cmd)?;
            tx.commit()?;
            Ok(g)
        };
        db.execute_batch(
            "CREATE TRIGGER reject_start BEFORE UPDATE ON screening_jobs
            WHEN NEW.status='rust_pending' BEGIN SELECT raise(IGNORE); END;",
        )
        .unwrap();
        assert!(change(&mut db, Command::Start).is_err());
        assert!(owner(&db.transaction().unwrap()).unwrap().is_none());
        db.execute_batch("DROP TRIGGER reject_start").unwrap();
        let g = change(&mut db, Command::Start).unwrap().unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_release BEFORE UPDATE ON screening_jobs
            WHEN NEW.status='pending' BEGIN SELECT raise(ABORT,'test'); END;",
        )
        .unwrap();
        assert!(change(&mut db, Command::Release(&g)).is_err());
        db.execute_batch(
            "DROP TRIGGER reject_release; UPDATE screening_jobs SET status='pending';",
        )
        .unwrap();
        let report = status(&db.transaction().unwrap()).unwrap();
        assert_eq!(report["owner"]["generation"], g);
        assert_eq!(report["rust_pending"], 1);
        assert_eq!(report["next_job_id"], "j1");
        change(&mut db, Command::Release(&g)).unwrap();
        assert_eq!(
            status(&db.transaction().unwrap()).unwrap()["legacy_pending"],
            1
        );
    }
}
