use super::*;
use crate::feeds::Track;
use std::thread;

#[derive(Default)]
pub(super) struct Scan {
    pub pairs: usize,
    pub disjoint: usize,
    pub peak_tracks: usize,
    pub peak_points: usize,
    pub hits: Vec<(usize, usize, Vec<CloseApproach>)>,
    pub events: usize,
}
fn compare(
    a: &Track,
    b: &Track,
    x: f64,
    y: f64,
    check: &impl Fn() -> spacesafety::Result<()>,
) -> std::result::Result<Option<Vec<CloseApproach>>, String> {
    let (a0, b0) = (&a.samples, &b.samples);
    if a0[0].epoch_ms.max(b0[0].epoch_ms)
        >= a0.last().unwrap().epoch_ms.min(b0.last().unwrap().epoch_ms)
    {
        return Ok(None);
    }
    // Match the worker's metres -> km -> metres conversion exactly.
    let radius = 1000. * (x / 1000. + y / 1000.);
    if !radius.is_finite() {
        return Err("invalid radius".into());
    }
    job::screen_loaded(
        a0,
        b0,
        (x > 0. && y > 0.).then_some(radius),
        a.borrowed > 0 || b.borrowed > 0,
        check,
    )
    .map(Some)
    .map_err(|e| e.to_string())
}
impl Scan {
    pub fn run(
        tx: &Transaction<'_>,
        targets: &[Target],
        opt: &Options,
        check: &(impl Fn() -> spacesafety::Result<()> + Sync),
    ) -> Result<Self> {
        let mut scan = Scan::default();
        let n = targets.len();
        let count = n
            .checked_mul(n.saturating_sub(1))
            .ok_or("pair count overflow")?
            / 2;
        let k = opt.chunk;
        for i in (0..n).step_by(k) {
            let left = targets::load(tx, &targets[i..n.min(i + k)], check)?;
            for j in (i..n).step_by(k) {
                let next = if i == j {
                    None
                } else {
                    Some(targets::load(tx, &targets[j..n.min(j + k)], check)?)
                };
                let right = next.as_ref().unwrap_or(&left);
                scan.peak_tracks = scan
                    .peak_tracks
                    .max(left.len() + next.as_ref().map_or(0, Vec::len));
                scan.peak_points = scan.peak_points.max(
                    left.iter()
                        .chain(next.iter().flatten())
                        .map(|t| t.samples.len())
                        .sum(),
                );
                let mut pairs = Vec::new();
                for (u, a) in left.iter().enumerate() {
                    for (v, b) in right.iter().enumerate() {
                        if i + u < j + v {
                            pairs.push((i + u, j + v, a, b))
                        }
                    }
                }
                if pairs.is_empty() {
                    continue;
                }
                let remaining = std::sync::atomic::AtomicUsize::new(4096 - scan.events);
                let compute = |batch: &[(usize, usize, &Track, &Track)]| {
                    let mut answers = Vec::new();
                    for &(x, y, a, b) in batch {
                        check().map_err(|e| e.to_string())?;
                        let answer = compare(a, b, targets[x].radius, targets[y].radius, check)?;
                        if let Some(hits) = &answer {
                            remaining
                                .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                                    v.checked_sub(hits.len())
                                })
                                .map_err(|_| {
                                    "over 4096 events; no results committed".to_string()
                                })?;
                        }
                        answers.push((x, y, answer));
                    }
                    Ok::<_, String>(answers)
                };
                let batches = if opt.threads == 1 || pairs.len() == 1 {
                    vec![compute(&pairs)]
                } else {
                    thread::scope(|scope| {
                        let handles = pairs
                            .chunks(pairs.len().div_ceil(opt.threads))
                            .map(|batch| scope.spawn(|| compute(batch)))
                            .collect::<Vec<_>>();
                        handles
                            .into_iter()
                            .map(|h| {
                                h.join()
                                    .unwrap_or_else(|_| Err("screening thread failed".into()))
                            })
                            .collect()
                    })
                };
                for batch in batches {
                    check()?;
                    for (x, y, result) in batch? {
                        scan.pairs += 1;
                        match result {
                            None => scan.disjoint += 1,
                            Some(events) if !events.is_empty() => {
                                scan.events += events.len();
                                scan.hits.push((x, y, events));
                            }
                            _ => (),
                        }
                    }
                }
            }
        }
        if count != scan.pairs {
            return Err("incomplete pair coverage".into());
        }
        scan.hits.sort_unstable_by_key(|(x, y, _)| (*x, *y));
        Ok(scan)
    }
}
