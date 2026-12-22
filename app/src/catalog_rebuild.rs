//! Metadata-only reference selection. Keep one winner in memory at a time.
use crate::{Result, diagnostics::Settings, store, utc};
use rusqlite::{Connection, OpenFlags, Row, TransactionBehavior, params};
use serde_json::{Value, json};
use spacesafety::catalogue::{ReferenceCandidate, select_reference};
use std::{collections::BTreeMap, time::Duration};

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let dry = match args {
        [] => false,
        [flag] if flag == "--dry-run" => true,
        _ => return Err("catalog-rebuild [--dry-run]".into()),
    };
    let flags = if dry {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let mut db = Connection::open_with_flags(Settings::load()?.database(), flags)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=FILE; PRAGMA cache_size=-4096; PRAGMA temp.cache_size=-2048")?;
    rebuild(&mut db, dry)
}

struct Pick {
    object: String,
    name: String,
    id: String,
    source: String,
    points: u64,
    span: u64,
    end: i64,
    uploaded: i64,
    cov: bool,
    preliminary: bool,
}
impl Pick {
    fn candidate(&self) -> ReferenceCandidate<'_> {
        ReferenceCandidate {
            trajectory_id: &self.id,
            state_source: &self.source,
            span_ms: self.span,
            end_ms: Some(self.end),
            point_count: self.points,
            uploaded_ms: self.uploaded,
        }
    }
    fn beats(&self, prior: &Pick) -> bool {
        if self.preliminary != prior.preliminary {
            return !self.preliminary;
        }
        let current = self.candidate();
        select_reference([current, prior.candidate()]) == Some(current)
    }
    fn read(r: &Row<'_>) -> Result<Self> {
        let object: String = r.get(0)?;
        let id: String = r.get(1)?;
        if !r.get::<_, bool>(2)? || object.is_empty() || id.is_empty() {
            return Err("orphan or foreign trajectory".into());
        }
        let role = r.get_ref(3)?.as_str()?;
        let source = r.get_ref(4)?.as_str()?;
        let format = r.get_ref(5)?.as_str()?;
        let start = utc::timestamp(r.get_ref(6)?.as_str()?)?.1;
        let end = utc::timestamp(r.get_ref(7)?.as_str()?)?.1;
        let span = u64::try_from(end - start)?;
        let points = u64::try_from(r.get::<_, i64>(8)?)?;
        let preliminary = match (role, source, format) {
            ("catalog", "tle" | "omm", fmt) if fmt == source && points == 1 && span == 0 => true,
            (
                "candidate" | "definitive",
                "operator_ephemeris" | "spacex_optical",
                "utc" | "jspoc" | "nasa" | "itc" | "ocm" | "oem",
            ) if (6..=crate::feeds::MAX_POINTS as u64).contains(&points)
                && (42_000..=21 * 86_400_000).contains(&span) =>
            {
                false
            }
            _ => return Err("inconsistent reference role, format, points or span".into()),
        };
        Ok(Self {
            object,
            id,
            source: source.into(),
            points,
            span,
            end,
            preliminary,
            uploaded: utc::timestamp(r.get_ref(9)?.as_str()?)?.1,
            cov: r.get(10)?,
            name: r.get(11)?,
        })
    }
}

#[derive(Default)]
struct Summary {
    sources: BTreeMap<String, usize>,
    sample: Vec<Value>,
    targets: usize,
    preliminary: usize,
}
impl Summary {
    fn add(&mut self, insert: &mut rusqlite::Statement<'_>, p: Pick, total: usize) -> Result<()> {
        insert.execute(params![p.object, p.source, p.id])?;
        self.targets += 1;
        self.preliminary += usize::from(p.preliminary);
        *self.sources.entry(p.source.clone()).or_default() += 1;
        if self.sample.len() < 5 {
            self.sample.push(
                json!({"name":p.name,"source":p.source,"points":p.points,"span_ms":p.span,
                "has_covariance":p.cov,"others":total-1,"preliminary":p.preliminary}),
            );
        }
        Ok(())
    }
}

fn rebuild(db: &mut Connection, dry: bool) -> Result<Value> {
    let tx = db.transaction_with_behavior(if dry {
        TransactionBehavior::Deferred
    } else {
        TransactionBehavior::Immediate
    })?;
    tx.execute_batch("CREATE TEMP TABLE selected_reference(object_id TEXT PRIMARY KEY,state_source TEXT NOT NULL,trajectory_id TEXT NOT NULL)")?;
    let mut summary = Summary::default();
    let mut hypothetical = 0usize;
    {
        let mut query=tx.prepare("SELECT t.object_id,t.id,o.operator_id IS NOT NULL AND o.operator_id=t.operator_id,
            t.upload_type,t.state_source,t.file_format,t.start_at,t.end_at,t.point_count,t.uploaded_at,t.has_covariance,substr(o.object_name,1,256)
            FROM main.trajectories t LEFT JOIN main.objects o ON t.object_id=o.id ORDER BY t.object_id")?;
        let mut insert = tx.prepare("INSERT INTO temp.selected_reference VALUES(?1,?2,?3)")?;
        let mut rows = query.query([])?;
        let mut best: Option<Pick> = None;
        let mut total = 0;
        while let Some(row) = rows.next()? {
            if row.get_ref(3)?.as_str()? == "hypothetical" {
                hypothetical += 1;
                continue;
            }
            let pick = Pick::read(row)?;
            if let Some(prev) = best.take() {
                if prev.object != pick.object {
                    summary.add(&mut insert, prev, total)?;
                    total = 0;
                } else if !pick.beats(&prev) {
                    total += 1;
                    best = Some(prev);
                    continue;
                }
            }
            best = Some(pick);
            total += 1;
        }
        if let Some(p) = best {
            summary.add(&mut insert, p, total)?;
        }
    }
    let old: i64 = tx.query_row("SELECT count(*) FROM main.catalog", [], |r| r.get(0))?;
    let same:i64=tx.query_row("SELECT count(*) FROM main.catalog JOIN temp.selected_reference USING(object_id,state_source,trajectory_id)",[],|r|r.get(0))?;
    let remove = old - same;
    let add = summary.targets as i64 - same;
    if !dry {
        if summary.targets == 0 && old != 0 {
            return Err("refusing to clear nonempty catalog without eligible references".into());
        }
        let now = store::utc(&tx, store::now_ms()?)?;
        let deleted=tx.execute("DELETE FROM main.catalog AS c WHERE NOT EXISTS(SELECT 1 FROM temp.selected_reference s
            WHERE s.object_id=c.object_id AND s.state_source=c.state_source AND s.trajectory_id=c.trajectory_id)",[])?;
        let written=tx.execute("INSERT INTO main.catalog(object_id,state_source,trajectory_id,updated_at)
            SELECT s.object_id,s.state_source,s.trajectory_id,?1 FROM temp.selected_reference s
            WHERE NOT EXISTS(SELECT 1 FROM main.catalog c WHERE c.object_id=s.object_id AND c.state_source=s.state_source)",[now])?;
        if deleted as i64 != remove || written as i64 != add {
            return Err("catalog changed during rebuild".into());
        }
        tx.execute_batch("DROP TABLE temp.selected_reference")?;
        tx.commit()?;
    } else {
        tx.rollback()?
    }
    Ok(
        json!({"status":if dry{"preview"}else{"applied"},"objects":summary.targets,"preliminary":summary.preliminary,
        "by_source":summary.sources,"sample":summary.sample,"hypothetical_skipped":hypothetical,
        "remove":remove,"insert":add,"unchanged":same,"would_empty":summary.targets==0 && old!=0}),
    )
}

#[cfg(test)]
mod tests;
