//! Absolute primary ranges. Checkpoints and CDMs commit in the same transaction.
use super::*;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::ops::Range;
#[cfg(test)]
mod tests;

struct Schedule {
    size: usize,
    from: usize,
    to: usize,
    resume: bool,
    options: Options,
}
impl Schedule {
    fn parse(input: &[String]) -> Result<Self> {
        let mut args = input.iter();
        let (mut size, mut from, mut to, mut resume) = (None, None, None, false);
        let mut other = vec![];
        while let Some(a) = args.next() {
            match a.as_str() {
                "--size" if size.is_none() => {
                    size = Some(args.next().ok_or("missing size")?.parse::<u32>()? as usize)
                }
                "--from" if from.is_none() => {
                    from = Some(args.next().ok_or("missing from")?.parse()?)
                }
                "--to" if to.is_none() => to = Some(args.next().ok_or("missing to")?.parse()?),
                "--resume" if !resume => resume = true,
                "--dry-run" => other.push(a.clone()),
                "--limit" | "--apply" | "--threads" | "--block" | "--chunk" | "--window"
                | "--timeout-ms" => {
                    other.push(a.clone());
                    other.push(args.next().ok_or("missing value")?.clone());
                }
                _ => return Err("unknown or duplicate shard option".into()),
            }
        }
        let size = size.unwrap_or(1000);
        let from = from.unwrap_or(0);
        let to = to.unwrap_or(usize::MAX);
        if size == 0 || from >= to {
            return Err("expected positive size and from < to".into());
        }
        Ok(Self {
            size,
            from,
            to,
            resume,
            options: Options::parallel(&other)?,
        })
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Progress {
    pairs: usize,
    disjoint: usize,
    hits: Vec<(usize, usize, usize)>,
}
impl Progress {
    fn from_scan(scan: &Scan) -> Self {
        Self {
            pairs: scan.pairs,
            disjoint: scan.disjoint,
            hits: scan
                .hits
                .iter()
                .map(|(x, y, events)| (*x, *y, events.len()))
                .collect(),
        }
    }
    fn verify(&self, tx: &Transaction<'_>, targets: &[Target], range: Range<usize>) -> Result<()> {
        let n = targets.len();
        let count = range
            .clone()
            .try_fold(0usize, |s, i| s.checked_add(n - i - 1))
            .ok_or("pair count overflow")?;
        if self.pairs != count || self.disjoint > count || self.hits.len() > count - self.disjoint {
            return Err("invalid completed pair count".into());
        }
        let mut last = None;
        for &(x, y, num) in &self.hits {
            if !range.contains(&x)
                || y <= x
                || y >= n
                || !(1..=4096).contains(&num)
                || last.is_some_and(|prior| prior >= (x, y))
            {
                return Err("invalid shard results".into());
            }
            let (a, b) = (&targets[x], &targets[y]);
            if !publish::recorded(tx, a, b, &publish::key(a, b), num)? {
                return Err("missing CDM receipt".into());
            }
            last = Some((x, y));
        }
        Ok(())
    }
}
fn seal(plan: &str, index: usize, body: &str) -> String {
    format!("{:x}", Sha256::digest(format!("{plan}/{index}/{body}")))
}
fn read(tx: &Transaction<'_>, plan: &str, index: usize) -> Result<Option<Progress>> {
    if !tx.table_exists(None, "ss_catalog_shard")? {
        return Ok(None);
    }
    let row = tx
        .query_row(
            "SELECT summary,checksum FROM ss_catalog_shard WHERE plan=? AND shard=?",
            params![plan, index as i64],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    let Some((body, sum)) = row else {
        return Ok(None);
    };
    if body.len() > 262144 || seal(plan, index, &body) != sum {
        return Err("damaged sweep checkpoint".into());
    }
    Ok(Some(serde_json::from_str(&body)?))
}
fn save(tx: &Transaction<'_>, plan: &str, index: usize, progress: &Progress) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS ss_catalog_shard(
        plan TEXT NOT NULL,shard INTEGER NOT NULL,summary TEXT NOT NULL,checksum TEXT NOT NULL,
        PRIMARY KEY(plan,shard)) WITHOUT ROWID",
    )?;
    let body = serde_json::to_string(progress)?;
    let sum = seal(plan, index, &body);
    tx.execute(
        "INSERT INTO ss_catalog_shard VALUES(?,?,?,?) ON CONFLICT(plan,shard) DO UPDATE
        SET summary=excluded.summary,checksum=excluded.checksum",
        params![plan, index as i64, body, sum],
    )?;
    Ok(())
}
pub fn run(args: &[String]) -> Result<Value> {
    let schedule = Schedule::parse(args)?;
    let mut db = store::maintenance(schedule.options.confirm.is_some())?;
    db.execute_batch("PRAGMA synchronous=FULL")?;
    execute(&mut db, &schedule, &AtomicBool::new(false))
}
fn execute(db: &mut Connection, s: &Schedule, cancel: &AtomicBool) -> Result<Value> {
    let opt = &s.options;
    let write = opt.confirm.is_some();
    let start = Instant::now();
    let as_of = now_ms()?;
    let check = || {
        if cancel.load(Ordering::Relaxed) {
            return Err(spacesafety::Error::Cancelled);
        }
        if start.elapsed() >= opt.budget {
            return Err(spacesafety::Error::Deadline);
        }
        Ok(())
    };
    let tx = db.transaction()?;
    gate(&tx, write)?;
    let mut version = tx.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))?;
    let selection = Selection::read(&tx, opt.limit, &check)?;
    let targets = &selection.targets;
    let n = targets.len();
    let total = n.div_ceil(s.size);
    let end = s.to.min(total);
    if s.from >= end && (s.from != 0 || total > 0) {
        return Err("shard range outside selected catalogue".into());
    }
    let digest = snapshot(&selection);
    let plan = format!("{digest}/{}", s.size);
    let confirm = format!(
        "{:x}",
        Sha256::digest(format!("shards.v1/{plan}/{}/{end}", s.from))
    );
    if opt
        .confirm
        .as_ref()
        .is_some_and(|expected| expected != &confirm || n < 2)
    {
        return Err("catalogue or shard range changed; preview again".into());
    }
    tx.commit()?;
    let (mut skipped, mut pairs, mut disjoint, mut events, mut written, mut pruned) =
        (0, 0, 0, 0, 0, 0);
    let (mut peak_tracks, mut peak_points) = (0, 0);
    let mut resumed_pairs = 0;
    for index in s.from..end {
        check()?;
        let range = index * s.size..(index * s.size).saturating_add(s.size).min(n);
        let tx = db.transaction()?;
        gate(&tx, write)?;
        // SQLite's data_version changes for commits by other connections only.
        let current = tx.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))?;
        if current != version {
            if snapshot(&Selection::read(&tx, opt.limit, &check)?) != digest {
                return Err("catalogue changed between shards; preview again".into());
            }
            version = current;
        }
        let progress = if s.resume
            && let Some(saved) = read(&tx, &plan, index)?
        {
            saved.verify(&tx, targets, range)?;
            skipped += 1;
            resumed_pairs += saved.pairs;
            saved
        } else {
            let scan = Scan::run(&tx, targets, opt, range, &check)?;
            peak_tracks = peak_tracks.max(scan.peak_tracks);
            peak_points = peak_points.max(scan.peak_points);
            pruned += scan.pruned;
            let progress = Progress::from_scan(&scan);
            if write {
                written += publish::save(&tx, &scan, targets, &check)?;
                save(&tx, &plan, index, &progress)?;
            }
            progress
        };
        check()?;
        tx.commit()?;
        pairs += progress.pairs;
        disjoint += progress.disjoint;
        events += progress.hits.iter().map(|p| p.2).sum::<usize>();
    }
    check()?;
    let all_pairs = n
        .checked_mul(n.saturating_sub(1))
        .ok_or("pair count overflow")?
        / 2;
    let coverage = if n < 2 || pairs == 0 {
        "insufficient_targets"
    } else if pairs == disjoint {
        "no_overlap"
    } else if pairs != all_pairs || !selection.excluded.is_empty() || disjoint > 0 {
        "partial"
    } else {
        "full"
    };
    Ok(
        json!({"apply":write,"eligible":n,"catalogue_objects":selection.total,"excluded":selection.excluded,
      "coverage":coverage,"time_coverage":time_coverage(targets,as_of),"window_ms":opt.window_ms,"threads":opt.threads,"chunk":opt.chunk,
      "shards":total,"from":s.from,"to":end,"size":s.size,"resumed_shards":skipped,"resumed_pairs":resumed_pairs,
      "pairs":pairs,"possible_pairs":all_pairs,"screened":pairs-disjoint,"no_overlap":disjoint,"newly_pruned":pruned,
      "events":events,"cdms_written":written,"peak_loaded_tracks":peak_tracks,"peak_loaded_states":peak_points,
      "confirmation":(n>=2).then_some(confirm)}),
    )
}
