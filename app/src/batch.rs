//! Bounded offline ITC sweep. Each immutable track is shared by all shards.
use crate::{
    Result,
    encounter::{self, Sample},
    itc, number,
    propagation::norm,
    store,
};
use rusqlite::OpenFlags;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

const MAX_TRACKS: usize = 64;
const MAX_STATES: usize = 131072;
const MAX_EVENTS: usize = 4096;

struct Options {
    workers: usize,
    timeout: Duration,
    radii: BTreeMap<i64, f64>,
}
impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut workers = None;
        let mut timeout = None;
        let mut radii = BTreeMap::new();
        for pair in args.chunks(2) {
            let [key, arg] = pair else {
                return Err("expected option and value".into());
            };
            match key.as_str() {
                "--workers" if workers.is_none() => workers = Some(arg.parse::<usize>()?),
                "--timeout-ms" if timeout.is_none() => timeout = Some(arg.parse::<u64>()?),
                "--radius" => {
                    let (id, r) = arg.split_once('=').ok_or("expected NORAD=metres")?;
                    let id = id.parse::<i64>()?;
                    let r = number(r)?;
                    if id <= 0 || r <= 0. || r > f64::MAX / 2. || radii.insert(id, r).is_some() {
                        return Err("invalid or duplicate radius".into());
                    }
                }
                _ => return Err("unknown or duplicate itc-screen option".into()),
            }
        }
        let workers = workers.unwrap_or(1);
        let ms = timeout.unwrap_or(30000);
        if !(1..=4).contains(&workers) || !(1..=3600000).contains(&ms) {
            return Err("expected 1-4 workers and timeout 1-3600000 ms".into());
        }
        Ok(Self {
            workers,
            timeout: Duration::from_millis(ms),
            radii,
        })
    }
}

struct Budget {
    deadline: Instant,
    cancelled: AtomicBool,
    events: AtomicUsize,
}
impl Budget {
    fn new(timeout: Duration) -> Self {
        Self {
            deadline: Instant::now() + timeout,
            cancelled: AtomicBool::new(false),
            events: AtomicUsize::new(0),
        }
    }
    fn check(&self) -> spacesafety::Result<()> {
        if Instant::now() >= self.deadline {
            return Err(spacesafety::Error::Deadline);
        }
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(spacesafety::Error::Cancelled);
        }
        Ok(())
    }
    fn reserve(&self, n: usize) -> Result<()> {
        if self.events.fetch_add(n, Ordering::Relaxed) + n > MAX_EVENTS {
            return Err("batch event limit exceeded".into());
        }
        Ok(())
    }
}

struct Track {
    id: i64,
    samples: Vec<Sample>,
    radius: Option<f64>,
    source: Value,
}
impl Track {
    fn pair(&self, b: &Self, budget: &Budget) -> Result<Value> {
        budget.check()?;
        let r = self.radius.zip(b.radius).map(|(x, y)| x + y);
        let result = encounter::screen_with(&self.samples, &b.samples, r, || budget.check())?;
        let mut output = json!({"primary":self.id,"secondary":b.id});
        if let Some(s) = result {
            budget.reserve(s.events.len())?;
            output["status"] = json!("screened");
            output["minimum_m"] = json!(s.minimum_m);
            output["closest_epoch_ms"] = json!(s.closest_ms);
            output["events"] =
                Value::Array(s.events.into_iter().map(crate::adapter::event).collect());
        } else {
            output["status"] = json!("no_overlap");
        }
        Ok(output)
    }
}

fn snapshot(
    db: &mut rusqlite::Connection,
    options: &Options,
    budget: &Budget,
) -> Result<Vec<Track>> {
    let tx = db.transaction()?;
    let ids = tx
        .prepare("SELECT DISTINCT norad_id FROM itc_origins ORDER BY norad_id LIMIT 65")?
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !(2..=MAX_TRACKS).contains(&ids.len()) || ids[0] <= 0 {
        return Err("expected 2-64 distinct positive ITC IDs".into());
    }
    if options.radii.keys().any(|id| !ids.contains(id)) {
        return Err("radius supplied for unknown ITC target".into());
    }
    let mut tracks = Vec::new();
    let mut states = 0;
    for id in ids {
        budget.check()?;
        let (samples, mut source) = itc::track(&tx, id)?;
        if samples
            .iter()
            .any(|p| norm(p.state.r) < 6478.137 || norm(p.state.v) > 70.)
        {
            return Err(format!("ITC {id} outside screening domain").into());
        }
        states += samples.len();
        if states > MAX_STATES {
            return Err("ITC state budget exceeded".into());
        }
        let radius = options.radii.get(&id).copied();
        source["radius_m"] = json!(radius);
        source["states"] = json!(samples.len());
        source["end_epoch_ms"] = json!(samples.last().ok_or("empty ITC")?.epoch_ms);
        tracks.push(Track {
            id,
            samples,
            radius,
            source,
        });
    }
    tx.commit()?;
    Ok(tracks)
}

fn sweep(tracks: &[Track], workers: usize, budget: &Budget) -> Result<Vec<Value>> {
    let jobs: Vec<_> = (0..tracks.len())
        .flat_map(|i| (i + 1..tracks.len()).map(move |j| (i, j)))
        .collect();
    let workers = workers.min(jobs.len());
    let mut results = thread::scope(|scope| -> Result<Vec<(usize, Value)>> {
        let mut handles = Vec::new();
        let jobs = &jobs;
        for shard in 0..workers {
            handles.push(scope.spawn(move || {
                let mut out = Vec::new();
                for slot in (shard..jobs.len()).step_by(workers) {
                    let (i, j) = jobs[slot];
                    match tracks[i].pair(&tracks[j], budget) {
                        Ok(v) => out.push((slot, v)),
                        Err(e) => {
                            budget.cancelled.store(true, Ordering::Relaxed);
                            return Err(e.to_string());
                        }
                    }
                }
                Ok(out)
            }));
        }
        let mut out = Vec::new();
        let mut error = None;
        for handle in handles {
            match handle.join() {
                Ok(Ok(mut pairs)) => out.append(&mut pairs),
                Ok(Err(e)) => {
                    if error.is_none() || e != "screening cancelled" {
                        error = Some(e)
                    }
                }
                Err(_) => error = Some("screening thread failed".to_string()),
            }
        }
        if let Some(e) = error {
            return Err(e.into());
        }
        Ok(out)
    })?;
    budget.check()?;
    results.sort_unstable_by_key(|item| item.0);
    Ok(results.into_iter().map(|(_, value)| value).collect())
}

pub fn run(args: &[String]) -> Result<Value> {
    let options = Options::parse(args)?;
    let budget = Budget::new(options.timeout);
    let tracks = snapshot(
        &mut store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?,
        &options,
        &budget,
    )?;
    let results = sweep(&tracks, options.workers, &budget)?;
    let skipped = results
        .iter()
        .filter(|p| p["status"] == "no_overlap")
        .count();
    let mut report = json!({
    "sources":tracks.into_iter().map(|t|t.source).collect::<Vec<_>>(),
    "pairs_screened":results.len()-skipped,
    "pairs_without_overlap":skipped,
    "events":budget.events.load(Ordering::Relaxed),
    "box_half_widths_rtn_km":encounter::BOX_KM,
    "group_ms":encounter::GROUP_MS,
    "scope":"local ITC snapshot, piecewise linear, offline"
    });
    report["pairs"] = Value::Array(results);
    budget.check()?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::propagation::State;
    fn track(id: i64, offset: i64) -> Track {
        let samples = [0, 60000]
            .map(|ms| Sample {
                epoch_ms: ms + offset,
                state: State {
                    r: [6900., (ms as f64 - 30000.) * id as f64 / 100., 0.],
                    v: [0., id as f64, 0.],
                },
                position_covariance_km2: Some([[0.001, 0., 0.], [0., 0.001, 0.], [0., 0., 0.001]]),
            })
            .to_vec();
        Track {
            id,
            samples,
            radius: Some(1.),
            source: Value::Null,
        }
    }
    #[test]
    fn database_crossing_and_corruption() {
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE itc_origins(norad_id,trajectory_id,epoch,received_at);
        CREATE TABLE trajectories(id,start_at,end_at,point_count,file_format);
        CREATE TABLE trajectory_files(trajectory_id,file_text);",
        )
        .unwrap();
        for (id, offset, speed) in [("1", 0, 0), ("2", -300, 10)] {
            db.execute(
                "INSERT INTO itc_origins VALUES(?1,?2,'2026-01-01T00:00:00Z',0)",
                rusqlite::params![id.parse::<i64>().unwrap(), id],
            )
            .unwrap();
            db.execute("INSERT INTO trajectories VALUES(?1,'2026-01-01T00:00:00Z','2026-01-01T00:01:00Z',2,'itc')",[id]).unwrap();
            let mut body = String::from(
                "created:2026-01-01 00:00:00 UTC\nephemeris_start:2026-01-01 00:00:00 UTC ephemeris_stop:2026-01-01 00:01:00 UTC step_size:60\nephemeris_source:blend\nEME2000\n",
            );
            for minute in 0..=1 {
                let y = offset + 60 * minute * speed;
                body.push_str(&format!("2026001000{minute}00.000 6900 {y} 0 0 {speed} 5\n0.001 0 0.001 0 0 0.001 0\n0 0 1e-8 0 0 0 0\n1e-8 0 0 0 0 0 1e-8\n"));
            }
            db.execute("INSERT INTO trajectory_files VALUES(?1,?2)", [id, &body])
                .unwrap();
        }
        let opts = Options::parse(&[
            "--radius".into(),
            "1=1".into(),
            "--radius".into(),
            "2=1".into(),
        ])
        .unwrap();
        let budget = Budget::new(Duration::from_secs(5));
        let tracks = snapshot(&mut db, &opts, &budget).unwrap();
        let results = sweep(&tracks, 1, &budget).unwrap();
        let event = &results[0]["events"][0];
        assert_eq!(event["tca_epoch_ms"], 1767225630000_i64);
        let expected = 1. - (-0.001_f64).exp();
        assert!((event["pc"].as_f64().unwrap() - expected).abs() < 1e-6);
        db.execute("UPDATE trajectories SET point_count=3 WHERE id='2'", [])
            .unwrap();
        assert!(snapshot(&mut db, &opts, &budget).is_err());
    }
    #[test]
    fn deterministic() {
        let tracks = [track(1, 0), track(2, 0), track(3, 0), track(4, 100000)];
        let run = |n| sweep(&tracks, n, &Budget::new(Duration::from_secs(5))).unwrap();
        let one = run(1);
        assert_eq!(one.len(), 6);
        assert!(one[0]["events"][0]["pc"].as_f64().unwrap() > 0.);
        assert_eq!(one[2]["status"], "no_overlap");
        assert_eq!(one, run(2));
        assert_eq!(one, run(4));
    }
    #[test]
    fn cancellation_and_limits() {
        let tracks = [track(1, 0), track(2, 0)];
        assert!(sweep(&tracks, 1, &Budget::new(Duration::ZERO)).is_err());
        let budget = Budget::new(Duration::from_secs(5));
        budget.cancelled.store(true, Ordering::Relaxed);
        assert!(sweep(&tracks, 2, &budget).is_err());
        assert!(budget.reserve(MAX_EVENTS + 1).is_err());
        for (k, v) in [
            ("--workers", "0"),
            ("--workers", "5"),
            ("--timeout-ms", "0"),
            ("--radius", "1=NaN"),
            ("--radius", "1=-1"),
        ] {
            assert!(Options::parse(&[k.into(), v.into()]).is_err())
        }
    }
}
