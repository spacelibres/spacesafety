//! Synthetic three-shell regression. The geometry reproduces the historical
//! benchmark population, not an operational propagation model.
use super::*;
use crate::{State, screen};
use std::f64::consts::TAU;

fn orbit(i: usize) -> Vec<Sample> {
    let (alt, inc) = [(485., 43_f64), (472.5, 70.), (462.5, 97.3)][i % 3];
    let j = (i / 3) as f64;
    let phase = TAU * (j * 0.618033988749895).fract();
    let e = 0.0008 + (j * 0.2360679775).fract() * 0.0004;
    let (si, ci) = inc.to_radians().sin_cos();
    let (so, co) = ((j % 24.) * 15. + (i % 3) as f64 * 1.8)
        .to_radians()
        .sin_cos();
    let rotate = |x: f64, y: f64| [co * x - so * ci * y, so * x + co * ci * y, si * y];
    let mu = 398600.4418_f64;
    let a = 6378.137_f64 + alt;
    let omega = (mu / a.powi(3)).sqrt();
    let v = (mu / (a * (1. - e * e))).sqrt();
    (0..2160)
        .map(|k| {
            let (s, c) = (phase + k as f64 * 60. * omega).sin_cos();
            let r = a * (1. - e * e) / (1. + e * c);
            Sample {
                epoch_ms: 1780272000000 + k * 60000,
                state: State {
                    r: rotate(r * c, r * s),
                    v: rotate(-v * s, v * (e + c)),
                },
                position_covariance_km2: None,
            }
        })
        .collect()
}

#[test]
fn geometry_and_sparse_sampling() {
    let sat = orbit(0);
    let short = WindowIndex::new(&sat, 600000).unwrap();
    let long = WindowIndex::new(&sat, 3600000).unwrap();
    assert_eq!((short.window_count(), long.window_count()), (216, 36));
    let width = |b: &Bounds| b.high[0] - b.low[0];
    assert!(width(&short.boxes[0]) < width(&long.boxes[0]));
    assert!(short.boxes.windows(2).all(|w| w[0].end == w[1].start));
    for ms in [1, 15000, 600000, 3600000] {
        let boxes = enclose(&sat, ms);
        assert_eq!(boxes[0].start, sat[0].epoch_ms);
        assert_eq!(boxes.last().unwrap().end, sat.last().unwrap().epoch_ms);
        for pair in sat.windows(2) {
            let b = &boxes[boxes.partition_point(|b| b.end <= pair[0].epoch_ms)];
            assert!(b.start <= pair[0].epoch_ms && b.end >= pair[1].epoch_ms);
            for p in pair {
                for axis in 0..3 {
                    assert!((b.low[axis]..=b.high[axis]).contains(&p.state.r[axis]));
                }
            }
        }
    }
    assert!(WindowIndex::new(&sat, -1).is_err());
    assert!(WindowIndex::new(&[], 0).is_err());
    let disabled = WindowIndex::new(&sat, 0).unwrap();
    assert_eq!(disabled.window_count(), 0);
    assert!(!disabled.excludes(&short));
    // A sparse chord must include its whole displacement, not a nominal speed.
    let span = |step| {
        let bounds = enclose(&[sat[0], sat[step]], 1);
        width(&bounds[0])
    };
    assert!(span(5) > span(1));
}

#[test]
fn equal_end_times_are_symmetric() {
    let track = |offset: f64| {
        [0, 1, 2].map(|k| Sample {
            epoch_ms: k * 60_000,
            state: State {
                r: [6900., offset + k as f64 * 100., 0.],
                v: [0., 100. / 60., 0.],
            },
            position_covariance_km2: None,
        })
    };
    let a = WindowIndex::new(&track(0.), 60_000).unwrap();
    let b = WindowIndex::new(&track(200.), 60_000).unwrap();
    assert!(a.excludes(&b));
    assert!(b.excludes(&a));
}
#[test]
fn overlap_and_threshold() {
    let bound = |start, x| Bounds {
        start,
        end: start + 1000,
        low: [x, 0., 0.],
        high: [x, 0., 0.],
    };
    let reach = crate::propagation::norm(BOX_KM);
    for (t, x, skip) in [
        (0, 0., false),
        (999, reach, false),
        (1000, 0., false),
        (1001, 0., true),
        (500, reach + 0.001, true),
    ] {
        assert_eq!(excluded(&[bound(0, 0.)], &[bound(t, x)]), skip);
        assert_eq!(excluded(&[bound(t, x)], &[bound(0, 0.)]), skip);
    }
}

#[test]
fn all_window_lengths_preserve_unfiltered_events() -> crate::Result<()> {
    let sats: Vec<_> = (0..60).map(orbit).collect();
    let mut baseline = Vec::new();
    for (i, a) in sats.iter().enumerate() {
        for (j, b) in sats.iter().enumerate().skip(i + 1) {
            let events = screen(a, b, Some(17.66))?.unwrap().events;
            let times: Vec<_> = events.iter().map(|e| e.approach.tca_epoch_ms).collect();
            baseline.push((i, j, times));
        }
    }
    assert_eq!(baseline.len(), 1770);
    let total: usize = baseline.iter().map(|(_, _, e)| e.len()).sum();
    assert_eq!(total, 64);
    let mut previous = None;
    for seconds in [
        15, 30, 60, 120, 180, 300, 450, 600, 1200, 2700, 5400, 10800, 450, 120,
    ] {
        let index = sats
            .iter()
            .map(|s| WindowIndex::new(s, seconds * 1000))
            .collect::<crate::Result<Vec<_>>>()?;
        let mut skipped = 0;
        let mut decisions = Vec::new();
        for (i, j, times) in &baseline {
            let skip = index[*i].excludes(&index[*j]);
            assert_eq!(skip, index[*j].excludes(&index[*i]));
            assert!(
                !skip || times.is_empty(),
                "{seconds}s dropped {i}/{j} at {times:?}"
            );
            skipped += usize::from(skip);
            decisions.push(skip);
            if !times.is_empty() {
                let again = screen(&sats[*i], &sats[*j], Some(17.66))?.unwrap();
                assert!(
                    again
                        .events
                        .iter()
                        .map(|e| e.approach.tca_epoch_ms)
                        .eq(times.iter().copied())
                );
            }
        }
        if seconds == 450 || seconds == 120 {
            let repeats = previous.get_or_insert_with(std::collections::BTreeMap::new);
            if let Some(old) = repeats.insert(seconds, decisions.clone()) {
                assert_eq!(decisions, old)
            }
        }
        if seconds <= 60 {
            assert!(skipped > 0)
        }
        eprintln!("{seconds}s: {skipped}/1770 excluded, {total} events retained");
    }
    Ok(())
}
