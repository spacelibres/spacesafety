//! One isolated replay file, held by one coordinator until its connection closes.
use super::*;
use rusqlite::TransactionBehavior;
use std::{fs::File, path::Path};

const SCHEMA: &str = "
CREATE TABLE replay_meta(
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    format INTEGER NOT NULL, epoch INTEGER NOT NULL, explicit INTEGER NOT NULL,
    targets INTEGER NOT NULL, mismatches INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE replay_inputs(
    id TEXT PRIMARY KEY, digest BLOB NOT NULL CHECK(length(digest)=32), summary TEXT NOT NULL
);
CREATE TABLE replay_reports(job_id TEXT PRIMARY KEY, events TEXT NOT NULL);
";

pub(super) fn open(path: &str, create: bool) -> Result<Connection> {
    let path = Path::new(path);
    if path.extension().and_then(|s| s.to_str()) != Some("ssqueue") {
        return Err("expected an isolated .ssqueue file".into());
    }
    if create {
        File::create_new(path)?;
    }
    if !path.symlink_metadata()?.is_file() {
        return Err("expected regular queue file".into());
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::ZERO)?;
    // SQLite releases this lock on process exit, including an unclean exit.
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA locking_mode=EXCLUSIVE; PRAGMA synchronous=FULL;",
    )?;
    Ok(db)
}

fn targets(db: &Connection) -> Result<Vec<(String, String)>> {
    let mut q = db.prepare("SELECT id,object_id FROM trajectories ORDER BY seq LIMIT 65")?;
    let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl Batch {
    pub(super) fn initialize(
        mut db: Connection,
        source: &Connection,
        ids: Option<&[String]>,
        durable: bool,
    ) -> Result<Self> {
        let epoch = now_ms()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        super::super::seed_into(&tx, source, epoch, ids)?;
        let rows = targets(&tx)?;
        if durable {
            tx.execute_batch(SCHEMA)?;
            tx.execute("INSERT INTO replay_meta(singleton,format,epoch,explicit,targets) VALUES(1,1,?1,?2,?3)",params![epoch,ids.is_some(),rows.len() as i64])?;
        }
        let mut inputs = BTreeMap::new();
        for (id, object) in rows {
            let (fp, _) = Fingerprint::read(source, &id, &object)?;
            if durable {
                tx.execute(
                    "INSERT INTO replay_inputs VALUES(?1,?2,?3)",
                    params![id, fp.digest, fp.summary.to_string()],
                )?;
            }
            inputs.insert(id, fp);
        }
        tx.commit()?;
        let mut b = Self::new(db, epoch);
        b.inputs = inputs;
        b.durable = durable;
        if ids.is_some() {
            b.scope = "distributed stored replay";
        }
        Ok(b)
    }

    pub(super) fn restore(
        mut db: Connection,
        source: impl FnOnce() -> Result<Connection>,
    ) -> Result<Self> {
        let tx = db.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        let (epoch,explicit,count,mismatches):(i64,bool,u32,u32)=tx.query_row(
            "SELECT epoch,explicit,targets,mismatches FROM replay_meta WHERE singleton=1 AND format=1",
            [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        let rows = targets(&tx)?;
        if !(2..=64).contains(&count) || rows.len() != count as usize {
            return Err("incomplete replay target list".into());
        }
        let mut details = HashMap::new();
        let mut seq = 0;
        let mut events = 0;
        {
            let mut q=tx.prepare("SELECT j.id,j.trajectory_id,j.against_trajectory_id,j.status,j.attempts,r.events
                FROM screening_jobs j LEFT JOIN replay_reports r ON j.id=r.job_id ORDER BY j.seq,j.id")?;
            let mut jobs = q.query([])?;
            for (i, (a, _)) in rows.iter().enumerate() {
                for (b, _) in &rows[i + 1..] {
                    let job = jobs.next()?.ok_or("missing replay job")?;
                    let id = format!("{epoch}-{seq}");
                    if job.get_ref(0)?.as_str()? != id
                        || job.get_ref(1)?.as_str()? != a
                        || job.get_ref(2)?.as_str()? != b
                    {
                        return Err("replay pair order changed".into());
                    }
                    seq += 1;
                    let attempts = job.get::<_, i64>(4)?;
                    let report = job.get::<_, Option<String>>(5)?;
                    match (job.get_ref(3)?.as_str()?, attempts, report) {
                        ("pending", 0..=2, None) | ("dispatched", 1..=3, None) => {}
                        ("completed", 1..=3, Some(raw)) => {
                            let data: Vec<Value> = serde_json::from_str(&raw)?;
                            events += data.len();
                            if events > 4096 {
                                return Err("replay event limit exceeded".into());
                            }
                            details.insert(id, data);
                        }
                        _ => return Err("failed or inconsistent replay job".into()),
                    }
                }
            }
            if jobs.next()?.is_some() {
                return Err("unexpected replay job".into());
            }
        }
        let (reports, cdms): (u32, u32) = tx.query_row(
            "SELECT (SELECT count(*) FROM replay_reports),(SELECT count(*) FROM cdms)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if reports as usize != details.len() || cdms as usize != events {
            return Err("inconsistent replay results".into());
        }
        let mut inputs = BTreeMap::new();
        {
            let src = (details.len() != seq).then(source).transpose()?;
            let snapshot = src
                .as_ref()
                .map(Connection::unchecked_transaction)
                .transpose()?;
            for (id, object) in rows {
                let (digest, raw): ([u8; 32], String) = tx.query_row(
                    "SELECT digest,summary FROM replay_inputs WHERE id=?1",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let summary: Value = serde_json::from_str(&raw)?;
                if let Some(source) = &snapshot {
                    let (fp, _) = Fingerprint::read(source, &id, &object)?;
                    if fp.digest != digest || fp.summary != summary {
                        return Err(
                            "replay source changed, restore original inputs or start a new batch"
                                .into(),
                        );
                    }
                }
                inputs.insert(id, Fingerprint { digest, summary });
            }
        }
        // No other session can own these leases while the exclusive lock is held.
        tx.execute("UPDATE screening_jobs SET status=CASE WHEN attempts>=3 THEN 'failed' ELSE 'pending' END,
            completed_at=CASE WHEN attempts>=3 THEN ?1 ELSE NULL END,worker_id=NULL,dispatched_at=NULL,
            last_error='Coordinator restarted' WHERE status='dispatched'",[utc(&tx,now_ms()?)?])?;
        let exhausted = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM screening_jobs WHERE status='failed')",
            [],
            |r| r.get::<_, bool>(0),
        )?;
        tx.commit()?;
        if exhausted {
            return Err("replay exhausted dispatch attempts".into());
        }
        let mut b = Self::new(db, epoch);
        b.durable = true;
        b.details = details;
        b.mismatches = mismatches as usize;
        b.inputs = inputs;
        if explicit {
            b.scope = "distributed stored replay";
        }
        Ok(b)
    }
}
