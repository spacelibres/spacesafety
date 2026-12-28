//! Bounded all-pairs catalogue screening. No work queue ownership or promotion changes.
use super::*;
use crate::worker::wire::CloseApproach;
use std::sync::atomic::Ordering;
mod blocks;
mod engine;
pub mod probe;
mod publish;
pub mod shards;
mod targets;
#[cfg(test)]
mod tests;
mod windows;
use engine::Scan;
use targets::{Selection, Target};

struct Options {
    chunk: usize,
    window_ms: i64,
    threads: usize,
    limit: usize,
    budget: Duration,
    confirm: Option<String>,
}
impl Options {
    fn parallel(args: &[String]) -> Result<Self> {
        let mut options = Self::parse(args)?;
        if !args.iter().any(|s| s == "--threads") {
            options.threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
        }
        if !args.iter().any(|s| s == "--window") {
            options.window_ms = 120_000;
        }
        Ok(options)
    }
    fn parse(args: &[String]) -> Result<Self> {
        let mut args = args.iter();
        let (mut chunk, mut threads, mut limit, mut timeout) = (None, None, None, None);
        let mut mode = None;
        let (mut block, mut window) = (None, None);
        while let Some(arg) = args.next() {
            if arg == "--dry-run" && mode.is_none() {
                mode = Some(None);
                continue;
            }
            let value = args.next().ok_or("missing option value")?;
            match arg.as_str() {
                "--chunk" if chunk.is_none() => chunk = Some(value.parse::<usize>()?),
                "--block" if block.is_none() => block = Some(value.parse::<usize>()?),
                "--window" if window.is_none() => window = Some(value.parse::<u32>()?),
                "--threads" if threads.is_none() => threads = Some(value.parse::<usize>()?),
                "--limit" if limit.is_none() => limit = Some(value.parse::<usize>()?),
                "--timeout-ms" if timeout.is_none() => timeout = Some(value.parse::<u64>()?),
                "--apply"
                    if mode.is_none()
                        && value.len() == 64
                        && value.bytes().all(|b| b.is_ascii_hexdigit()) =>
                {
                    mode = Some(Some(value.clone()))
                }
                _ => return Err("invalid or duplicate screen-catalog option".into()),
            }
        }
        // The CLI value is an upper bound. Keep at most two eight-track blocks resident.
        let chunk = chunk
            .unwrap_or_else(|| block.unwrap_or(4))
            .min(block.unwrap_or(8))
            .min(8);
        let threads = threads.unwrap_or(1);
        let limit = limit.unwrap_or(usize::MAX);
        let ms = timeout.unwrap_or(120_000);
        if !(1..=8).contains(&chunk)
            || !(1..=8).contains(&threads)
            || limit == 0
            || !(1..=3_600_000).contains(&ms)
        {
            return Err(
                "expected positive chunk and limit, threads 1-8 and timeout 1-3600000 ms".into(),
            );
        }
        Ok(Self {
            chunk,
            window_ms: i64::from(window.unwrap_or(0)),
            threads,
            limit,
            budget: Duration::from_millis(ms),
            confirm: mode.flatten(),
        })
    }
}
pub fn run(args: &[String]) -> Result<Value> {
    launch(Options::parse(args)?)
}
pub fn parallel(args: &[String]) -> Result<Value> {
    launch(Options::parallel(args)?)
}
fn launch(options: Options) -> Result<Value> {
    let mut db = store::maintenance(options.confirm.is_some())?;
    db.execute_batch("PRAGMA synchronous=FULL")?;
    execute(&mut db, &options, &AtomicBool::new(false))
}

fn execute(db: &mut Connection, opt: &Options, cancel: &AtomicBool) -> Result<Value> {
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
    let write = opt.confirm.is_some();
    gate(&tx, write)?;
    let selected = Selection::read(&tx, opt.limit, &check)?;
    let targets = &selected.targets;
    check()?;
    let fingerprint = snapshot(&selected);
    if let Some(expected) = &opt.confirm
        && (expected != &fingerprint || targets.len() < 2)
    {
        return Err("screening inputs changed or too few eligible targets".into());
    }
    let scan = Scan::run(&tx, targets, opt, 0..targets.len(), &check)?;
    check()?;
    let written = if write {
        publish::save(&tx, &scan, targets, &check)?
    } else {
        0
    };
    let mut events = Vec::new();
    for (x, y, hits) in &scan.hits {
        for hit in hits {
            events.push(json!({"primary":targets[*x].id,"secondary":targets[*y].id,
                "primary_object":targets[*x].object,"secondary_object":targets[*y].object,
                "tca_epoch_ms":hit.tca_epoch_ms,"miss_distance_km":hit.miss_distance_km,
                "total_miss_distance_km":hit.total_miss_distance_km,"relative_speed_km_s":hit.relative_speed_km_s,
                "rtn_km":[hit.rtn_r,hit.rtn_t,hit.rtn_n],"pc":hit.probability_of_collision,
                "pc_failure_reason":hit.pc_failure_reason,"low_relative_speed":hit.low_relative_speed}));
        }
    }
    let coverage = if targets.len() < 2 {
        "insufficient_targets"
    } else if scan.pairs == scan.disjoint {
        "no_overlap"
    } else if scan.disjoint > 0 || !selected.excluded.is_empty() {
        "partial"
    } else {
        "full"
    };
    let common = targets
        .iter()
        .map(|t| t.start)
        .max()
        .zip(targets.iter().map(|t| t.end).min())
        .filter(|(a, b)| a < b && targets.len() > 1)
        .map(|(a, b)| json!({"start_ms":a,"end_ms":b}));
    let report = json!({"apply":write,"coverage":coverage,"common_window":common,"catalogue_objects":selected.total,"eligible":targets.len(),
        "time_coverage":time_coverage(targets,as_of),
        "excluded":selected.excluded,"pairs":scan.pairs,"no_overlap":scan.disjoint,"screened":scan.pairs-scan.disjoint,
        "pairs_with_events":scan.hits.len(),"events":events,"cdms_written":written,
        "block_track_loads":scan.loads,"peak_loaded_tracks":scan.peak_tracks,"peak_loaded_states":scan.peak_points,
        "window_ms":opt.window_ms,"pruned":scan.pruned,
        "chunk":opt.chunk,"threads":opt.threads,"confirmation":(targets.len()>=2).then_some(fingerprint)});
    check()?;
    tx.commit()?;
    Ok(report)
}
fn time_coverage(targets: &[Target], as_of: i64) -> Value {
    let expired = targets.iter().filter(|t| t.end < as_of).count();
    let future = targets.iter().filter(|t| t.start > as_of).count();
    json!({"as_of_ms":as_of,"expired":expired,"not_started":future,"current":targets.len()-expired-future})
}
fn gate(tx: &Transaction<'_>, write: bool) -> Result<()> {
    validate(tx, write)?;
    if write && (scheduler::owned(tx)? || tx.query_row("SELECT EXISTS(SELECT 1 FROM screening_jobs WHERE status IN ('pending','dispatched'))",[],|r|r.get::<_,bool>(0))?){
        return Err("scheduler owns queue or pending work exists".into())
    }
    Ok(())
}
fn snapshot(selected: &Selection) -> String {
    let mut h = Sha256::new();
    h.update(b"spacesafety.screen-catalog.v1");
    h.update(env!("CARGO_PKG_VERSION"));
    h.update(json!([selected.total, selected.excluded]).to_string());
    for t in &selected.targets {
        h.update(t.metadata.to_string());
        h.update(t.digest);
    }
    format!("{:x}", h.finalize())
}
