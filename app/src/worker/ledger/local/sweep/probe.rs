//! Read-only, single-threaded timing of the production catalogue kernel.
use super::*;
use crate::feeds::Track;
use spacesafety::Sample;

fn options(args: &[String]) -> Result<(Options, bool)> {
    let (mut shuffle, mut limit) = (false, None);
    let mut flags = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str(){
            "--shuffle" if !shuffle=>shuffle=true,
            "--window"|"--block"|"--timeout-ms"=>{
                flags.push(arg.clone());
                flags.push(iter.next().ok_or("expected option value")?.clone());
            }
            s if limit.is_none() && !s.is_empty() && s.bytes().all(|b|b.is_ascii_digit())=>limit=Some(s.parse::<usize>()?),
            _=>return Err("expected probe-screen [2..1024] [--shuffle] [--block N] [--window MS] [--timeout-ms MS]".into())
        }
    }
    let mut opt = Options::parse(&flags)?;
    opt.limit = limit.unwrap_or(300);
    if !(2..=1024).contains(&opt.limit) {
        return Err("probe size must be 2..1024".into());
    }
    if !flags.iter().any(|s| s == "--window") {
        opt.window_ms = 120000;
    }
    Ok((opt, shuffle))
}

fn distribution(mut times: Vec<u64>) -> Value {
    times.sort_unstable();
    let n = times.len();
    let total = times.iter().sum::<u64>();
    let ms = |ns: u64| ns as f64 / 1e6;
    let q = |p: usize| ms(times[(n * p / 100).min(n - 1)]);
    let mut bands = Vec::new();
    let mut start = 0;
    for bound in [
        Some(200000),
        Some(1000000),
        Some(3000000),
        Some(5000000),
        None,
    ] {
        let end = bound.map_or(n, |b| times.partition_point(|&t| t < b));
        let sum = times[start..end].iter().sum::<u64>();
        bands.push(
            json!({"below_ms":bound.map(ms),"pairs":end-start,"total_ms":ms(sum),
            "time_fraction":sum as f64/total.max(1) as f64}),
        );
        start = end;
    }
    json!({"total_ms":ms(total),"mean_ms":ms(total)/n as f64,"p50_ms":q(50),"p90_ms":q(90),
        "p99_ms":q(99),"max_ms":q(100),"bands":bands})
}

// Count the union of sample boundaries in the open overlap interval, outside the timer.
fn segments(a: &[Sample], b: &[Sample]) -> u64 {
    let from = a[0].epoch_ms.max(b[0].epoch_ms);
    let to = a.last().unwrap().epoch_ms.min(b.last().unwrap().epoch_ms);
    if from >= to {
        return 0;
    }
    let (mut i, mut j) = (
        a.partition_point(|p| p.epoch_ms <= from),
        b.partition_point(|p| p.epoch_ms <= from),
    );
    let mut count = 1;
    loop {
        let next = a[i].epoch_ms.min(b[j].epoch_ms);
        if next >= to {
            return count;
        }
        count += 1;
        i += usize::from(a[i].epoch_ms == next);
        j += usize::from(b[j].epoch_ms == next);
    }
}

#[derive(Default)]
struct Stats {
    loads: usize,
    states: usize,
    covariance_states: usize,
    peak_tracks: usize,
    loading: Duration,
    indexing: Duration,
    pruned: usize,
    disjoint: usize,
    events: usize,
    walked: u64,
    skipped: u64,
    times: Vec<u64>,
}
struct Block {
    tracks: Vec<Track>,
    boxes: Vec<Vec<windows::Bounds>>,
}
impl Stats {
    fn load(
        &mut self,
        tx: &Transaction<'_>,
        group: &[Target],
        opt: &Options,
        check: &impl Fn() -> spacesafety::Result<()>,
    ) -> Result<Block> {
        let start = Instant::now();
        let tracks = targets::load(tx, group, check)?;
        self.loading += start.elapsed();
        self.loads += tracks.len();
        for t in &tracks {
            self.states += t.samples.len();
            self.covariance_states += t
                .samples
                .iter()
                .filter(|s| s.position_covariance_km2.is_some())
                .count();
        }
        let start = Instant::now();
        let boxes = windows::build(&tracks, opt.window_ms);
        self.indexing += start.elapsed();
        Ok(Block { tracks, boxes })
    }
}

pub fn run(args: &[String]) -> Result<Value> {
    let (opt, shuffle) = options(args)?;
    let mut db = store::maintenance(false)?;
    let start = Instant::now();
    let check = || {
        if start.elapsed() >= opt.budget {
            Err(spacesafety::Error::Deadline)
        } else {
            Ok(())
        }
    };
    let tx = db.transaction()?;
    gate(&tx, false)?;
    let mut selected = Selection::read(&tx, opt.limit, &check)?;
    let selection_ms = start.elapsed().as_secs_f64() * 1000.;
    let fingerprint = snapshot(&selected);
    let targets = &mut selected.targets;
    let n = targets.len();
    if n < 2 {
        return Err("need two eligible catalogue trajectories".into());
    }
    let mut order: Vec<_> = (0..n).collect();
    if shuffle {
        let mut seed = 987654321_u64;
        for i in (1..n).rev() {
            seed = (seed * 1103515245 + 12345) & 0x7fffffff;
            let j = seed as usize % (i + 1);
            targets.swap(i, j);
            order.swap(i, j);
        }
    }
    let mut stats = Stats::default();
    let k = opt.chunk;
    for (i, left) in targets.chunks(k).enumerate() {
        let a = stats.load(&tx, left, &opt, &check)?;
        for (j, right) in targets.chunks(k).enumerate().skip(i) {
            let other = if i == j {
                None
            } else {
                Some(stats.load(&tx, right, &opt, &check)?)
            };
            let b = other.as_ref().unwrap_or(&a);
            stats.peak_tracks = stats
                .peak_tracks
                .max(left.len() + if i == j { 0 } else { right.len() });
            for (u, x) in a.tracks.iter().enumerate() {
                for (v, y) in b.tracks.iter().enumerate() {
                    if i == j && u >= v {
                        continue;
                    }
                    check()?;
                    let t = Instant::now();
                    let disjoint =
                        left[u].start.max(right[v].start) >= left[u].end.min(right[v].end);
                    let pruned = !disjoint && windows::excluded(&a.boxes[u], &b.boxes[v]);
                    if disjoint {
                        stats.disjoint += 1
                    } else if pruned {
                        stats.pruned += 1
                    } else {
                        // Preserve the production primary even when visiting pairs out of order.
                        let (p, q, r, s) = if order[i * k + u] < order[j * k + v] {
                            (x, y, left[u].radius, right[v].radius)
                        } else {
                            (y, x, right[v].radius, left[u].radius)
                        };
                        stats.events += engine::compare(p, q, r, s, &check)?
                            .ok_or("unexpected empty overlap")?
                            .len();
                    }
                    stats.times.push(t.elapsed().as_nanos() as u64);
                    let count = segments(&x.samples, &y.samples);
                    if pruned {
                        stats.skipped += count
                    } else {
                        stats.walked += count
                    }
                }
            }
        }
    }
    check()?;
    let pairs = stats.times.len();
    if pairs != n * (n - 1) / 2 {
        return Err("incomplete profile".into());
    }
    let ms = |d: Duration| d.as_secs_f64() * 1000.;
    let timing = distribution(stats.times);
    check()?;
    Ok(
        json!({"read_only":true,"debug_assertions":cfg!(debug_assertions),"snapshot":fingerprint,
        "shuffle":shuffle,"catalogue":selected.total,"excluded":selected.excluded,"targets":n,"block":k,
        "window_ms":opt.window_ms,"selection_ms":selection_ms,"loads":stats.loads,"loaded_states":stats.states,
        "loaded_covariance_states":stats.covariance_states,"peak_tracks":stats.peak_tracks,
        "load_ms":ms(stats.loading),"window_build_ms":ms(stats.indexing),"pairs":pairs,
        "pruned":stats.pruned,"disjoint":stats.disjoint,"event_count":stats.events,
        "overlap_segments_screened":stats.walked,"overlap_segments_pruned":stats.skipped,
        "pair_timing":timing,"elapsed_ms":ms(start.elapsed())}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundary_accounting() {
        let t = distribution(vec![5000000, 0, 200000, 3000000, 1000000]);
        assert_eq!(t["p50_ms"], 1.);
        assert_eq!(t["p99_ms"], 5.);
        for b in t["bands"].as_array().unwrap() {
            assert_eq!(b["pairs"], 1);
        }
        let sample = |epoch_ms| Sample {
            epoch_ms,
            state: spacesafety::State {
                r: [6900., 0., 0.],
                v: [0., 0., 7.],
            },
            position_covariance_km2: None,
        };
        let a = [0, 10, 20, 35].map(sample);
        let b = [5, 10, 15, 30].map(sample);
        assert_eq!(segments(&a, &b), 4);
        assert_eq!(segments(&b, &a), 4);
        assert_eq!(segments(&a, &[35, 40].map(sample)), 0);
    }
}
