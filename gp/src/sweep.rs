//! Bounded public GP proximity search, independent of incoming alerts.
//! The grid is exact for the padded chords. SGP4 curvature and local refinement
//! are screening approximations, not a proof of separation or a probability.
use crate::{
    Frame, MeanElements, Orbit,
    chrono::{DateTime, Duration, Utc},
};
use std::collections::BTreeSet;
type Time = DateTime<Utc>;
type V = [f64; 3];
const STRIDE: i64 = 20;
const CELL: f64 = 256.;
const SIDE: usize = 84;
const NONE: usize = usize::MAX;
#[derive(Debug, PartialEq, Eq)]
pub enum SweepError {
    Input,
    Capacity,
    Cancelled,
    Propagation,
}
#[derive(Debug, Clone, Copy)]
pub struct Encounter {
    pub indices: [usize; 2],
    pub tca: Time,
    pub miss_km: f64,
    pub speed_km_s: f64,
    pub altitude_km: f64,
}
#[derive(Debug)]
pub struct Sweep {
    pub excluded_indices: Vec<usize>,
    pub chord_candidates: u64,
    pub events: Vec<Encounter>,
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
#[derive(Clone, Copy, Default)]
struct Segment {
    start: V,
    delta: V,
}
impl Segment {
    fn cell(self) -> Option<usize> {
        if dot(self.delta, self.delta) > 250. * 250. {
            return None;
        }
        let mut key = 0;
        for i in 0..3 {
            let k = (self.start[i] + 0.5 * self.delta[i]) / CELL;
            if !(-40.0..40.0).contains(&k) {
                return None;
            }
            key = key * SIDE + (k.floor() as isize + 42) as usize;
        }
        Some(key)
    }
    fn near(self, b: Self) -> bool {
        let x = sub(self.start, b.start);
        let v = sub(self.delta, b.delta);
        let u = (-dot(x, v) / dot(v, v).max(1e-30)).clamp(0., 1.);
        let p = std::array::from_fn(|i| x[i] + v[i] * u);
        dot(p, p) <= 16.
    }
}
struct Grid {
    head: Vec<usize>,
    next: Vec<usize>,
    spans: Vec<Segment>,
    visits: usize,
}
impl Grid {
    fn new(n: usize) -> Self {
        Self {
            head: vec![NONE; SIDE.pow(3)],
            next: vec![NONE; n],
            spans: vec![Segment::default(); n],
            visits: 0,
        }
    }
    // Midpoints of two segments of length <=250 km coming within 4 km
    // differ by at most 254 km. One neighbouring layer suffices on every axis.
    fn insert(
        &mut self,
        i: usize,
        span: Segment,
        cell: usize,
        mut visit: impl FnMut(usize) -> Result<(), SweepError>,
    ) -> Result<(), SweepError> {
        for x in [cell - SIDE * SIDE, cell, cell + SIDE * SIDE] {
            for y in [x - SIDE, x, x + SIDE] {
                for z in [y - 1, y, y + 1] {
                    let mut j = self.head[z];
                    while j != NONE {
                        self.visits += 1;
                        if self.visits > 250_000_000 {
                            return Err(SweepError::Capacity);
                        }
                        if span.near(self.spans[j]) {
                            visit(j)?
                        }
                        j = self.next[j];
                    }
                }
            }
        }
        self.next[i] = self.head[cell];
        self.head[cell] = i;
        self.spans[i] = span;
        Ok(())
    }
}
fn state(o: &Orbit, t: Time) -> Result<crate::State, SweepError> {
    let s = o
        .at_utc(t, Frame::Teme)
        .map_err(|_| SweepError::Propagation)?;
    if s.position_km
        .into_iter()
        .chain(s.velocity_km_s)
        .any(|x| !x.is_finite())
    {
        return Err(SweepError::Propagation);
    }
    Ok(s)
}
fn refine(
    a: &Orbit,
    b: &Orbit,
    indices: [usize; 2],
    start: Time,
) -> Result<Option<Encounter>, SweepError> {
    let sample = |us: i64| {
        let t = start + Duration::microseconds(us);
        let (a, b) = (state(a, t)?, state(b, t)?);
        let d = sub(a.position_km, b.position_km);
        let v = sub(a.velocity_km_s, b.velocity_km_s);
        Ok::<_, SweepError>((
            dot(d, d),
            dot(v, v),
            dot(a.position_km, a.position_km),
            dot(b.position_km, b.position_km),
        ))
    };
    // Pad both ends to capture minima at shared sample times. The global
    // window is still open at both ends. Reject unbracketed or flat minima.
    let (mut l, mut h) = (-1_000_000, (STRIDE + 1) * 1_000_000);
    while h - l > 4 {
        let d = (h - l) / 3;
        if sample(l + d)?.0 < sample(h - d)?.0 {
            h -= d
        } else {
            l += d
        }
    }
    let t = (l + h) / 2;
    let (d, v, ra, rb) = sample(t)?;
    if d > 1. || d >= sample(t - 100_000)?.0 || d >= sample(t + 100_000)?.0 {
        return Ok(None);
    }
    Ok(Some(Encounter {
        indices,
        tca: start + Duration::microseconds(t),
        miss_km: d.sqrt(),
        speed_km_s: v.sqrt(),
        altitude_km: (ra.sqrt() + rb.sqrt()) / 2. - 6371.,
    }))
}
/// Compare all unique objects for one hour using 20-second TEME chords.
/// Input epochs must precede the start and remain within the seven-day model
/// horizon through the padded final interval. Indices refer to the input slice.
pub fn one_hour(
    inputs: &[MeanElements],
    start: Time,
    cancel: impl Fn() -> bool,
) -> Result<Sweep, SweepError> {
    if !(2..=50_000).contains(&inputs.len()) {
        return Err(SweepError::Input);
    }
    let end = start
        .checked_add_signed(Duration::hours(1))
        .ok_or(SweepError::Input)?;
    let mut ids = BTreeSet::new();
    let mut tracks = Vec::new();
    let mut excluded = BTreeSet::new();
    for (i, e) in inputs.iter().enumerate() {
        if e.norad_id == 0 || !ids.insert(e.norad_id) {
            return Err(SweepError::Input);
        }
        let init = || {
            if e.epoch > start || end - e.epoch > Duration::days(7) - Duration::seconds(2) {
                return None;
            }
            let orbit = Orbit::from_gp(e).ok()?;
            let r = state(&orbit, start).ok()?.position_km;
            Some((orbit, r))
        };
        let entry = init();
        if entry.is_none() {
            excluded.insert(i);
        }
        tracks.push(entry);
    }
    let mut grid = Grid::new(inputs.len());
    let mut found = Vec::new();
    let mut candidates = 0;
    for step in 0..(3600 / STRIDE) {
        let t = start + Duration::seconds(step * STRIDE);
        grid.head.fill(NONE);
        for i in 0..tracks.len() {
            if i % 512 == 0 && cancel() {
                return Err(SweepError::Cancelled);
            }
            let Some((o, r)) = &tracks[i] else { continue };
            let Ok(p) = state(o, t + Duration::seconds(STRIDE)) else {
                excluded.insert(i);
                tracks[i] = None;
                continue;
            };
            let segment = Segment {
                start: *r,
                delta: sub(p.position_km, *r),
            };
            let Some(cell) = segment.cell() else {
                excluded.insert(i);
                tracks[i] = None;
                continue;
            };
            grid.insert(i, segment, cell, |j| {
                candidates += 1;
                if candidates > 150_000 || found.len() > 4096 {
                    return Err(SweepError::Capacity);
                }
                let old = &tracks[j].as_ref().ok_or(SweepError::Input)?.0;
                if let Some(event) = refine(old, o, [j, i], t)?
                    && event.tca > start
                    && event.tca < end
                {
                    found.push(event)
                }
                Ok(())
            })?;
            tracks[i].as_mut().unwrap().1 = p.position_km;
        }
    }
    found.retain(|e| !e.indices.iter().any(|i| excluded.contains(i)));
    found.sort_by_key(|e| (e.indices, e.tca));
    found.dedup_by(|a, b| a.indices == b.indices && (a.tca - b.tca).abs() < Duration::seconds(1));
    found.sort_by_key(|e| e.tca);
    if found.len() > 2048 {
        return Err(SweepError::Capacity);
    }
    Ok(Sweep {
        excluded_indices: excluded.into_iter().collect(),
        chord_candidates: candidates,
        events: found,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grid_matches_exhaustive() {
        let mut spans = vec![
            Segment {
                start: [-125., 0., 0.],
                delta: [250., 0., 0.],
            },
            Segment {
                start: [125., 0., 0.],
                delta: [-250., 0., 0.],
            },
            Segment {
                start: [-125., 4., 0.],
                delta: [250., 0., 0.],
            },
        ];
        for i in 0..512 {
            spans.push(Segment {
                start: [
                    ((i * 37) % 901) as f64 - 450.,
                    ((i * 79) % 509) as f64 - 255.,
                    (i % 3) as f64,
                ],
                delta: [(i % 91) as f64, -100., 1.],
            })
        }
        let mut grid = Grid::new(spans.len());
        let mut brute = BTreeSet::new();
        let mut hits = BTreeSet::new();
        for (i, &s) in spans.iter().enumerate() {
            for (j, &a) in spans[..i].iter().enumerate() {
                if s.near(a) {
                    brute.insert((j, i));
                }
            }
            grid.insert(i, s, s.cell().unwrap(), |j| {
                assert!(hits.insert((j, i)));
                Ok(())
            })
            .unwrap();
        }
        assert!(hits.contains(&(0, 1)) && hits.contains(&(0, 2)));
        assert_eq!(brute, hits);
    }
    #[test]
    fn counter_rotating() {
        let t = "2026-05-10T00:00:00Z".parse::<Time>().unwrap();
        let a = MeanElements {
            norad_id: 1,
            epoch: t,
            ephemeris_type: 0,
            inclination_deg: 90.,
            raan_deg: 0.,
            eccentricity: 0.001,
            arg_perigee_deg: 0.,
            mean_anomaly_deg: 60.,
            mean_motion_rev_per_day: 15.,
            bstar: 0.,
        };
        let b = MeanElements {
            norad_id: 2,
            raan_deg: 180.,
            ..a
        };
        assert_eq!(
            one_hour(&[a, a], t, || false).unwrap_err(),
            SweepError::Input
        );
        assert_eq!(
            one_hour(&[a, b], t, || true).unwrap_err(),
            SweepError::Cancelled
        );
        let c = MeanElements {
            norad_id: 3,
            epoch: t + Duration::seconds(1),
            ..a
        };
        let sweep = one_hour(&[a, b, c], t, || false).unwrap();
        assert_eq!(sweep.excluded_indices, [2]);
        assert_eq!(sweep.events.len(), 2);
        for e in sweep.events {
            assert!(e.speed_km_s > 14. && e.miss_km < 0.001);
            assert!(e.tca > t && e.tca < t + Duration::hours(1));
        }
    }
}
