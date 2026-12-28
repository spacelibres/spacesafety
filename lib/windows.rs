//! Bounds for the same piecewise linear positions used by encounter::screen_with.
use crate::{Sample, Vector, encounter::BOX_KM};

struct Bounds {
    start: i64,
    end: i64,
    low: Vector,
    high: Vector,
}
impl Bounds {
    fn extend(&mut self, p: &Sample) {
        self.end = p.epoch_ms;
        for (i, x) in p.state.r.into_iter().enumerate() {
            self.low[i] = self.low[i].min(x);
            self.high[i] = self.high[i].max(x);
        }
    }
    fn overlaps(&self, b: &Self, reach: f64) -> bool {
        (0..3).all(|i| self.low[i] <= b.high[i] + reach && b.low[i] <= self.high[i] + reach)
    }
}
/// Conservative space-time bounds for a single piecewise linear EME2000 track.
/// Rebuild if the input changes. Does not retain the input samples.
pub struct WindowIndex {
    radial: Option<crate::radial::RadialEnvelope>,
    boxes: Vec<Bounds>,
}
impl WindowIndex {
    /// UTC window length in milliseconds. Zero disables both prefilters.
    pub fn new(samples: &[Sample], ms: i64) -> crate::Result<Self> {
        if ms < 0 {
            return Err("negative window length".into());
        }
        if ms == 0 {
            crate::encounter::validate_track(samples)?;
        }
        Ok(Self {
            radial: if ms == 0 {
                None
            } else {
                Some(crate::radial::RadialEnvelope::from_samples(samples)?)
            },
            boxes: enclose(samples, ms),
        })
    }
    /// Actual number of occupied time slots, with no allocation for gaps.
    pub fn window_count(&self) -> usize {
        self.boxes.len()
    }
    /// True rules out an encounter under the same model as crate::screen.
    /// False requires further screening and does not indicate a conjunction.
    pub fn excludes(&self, other: &Self) -> bool {
        self.radial
            .zip(other.radial)
            .is_some_and(|(a, b)| a.excludes(b))
            || excluded(&self.boxes, &other.boxes)
    }
}
fn enclose(samples: &[Sample], ms: i64) -> Vec<Bounds> {
    if ms == 0 {
        return vec![];
    }
    let mut boxes = Vec::<Bounds>::new();
    // Assign each whole segment to its start slot. The box can extend past a
    // grid boundary, so comparisons below always use the actual time range.
    for pair in samples.windows(2) {
        let p = &pair[0];
        if boxes
            .last()
            .is_none_or(|b| b.start.div_euclid(ms) != p.epoch_ms.div_euclid(ms))
        {
            boxes.push(Bounds {
                start: p.epoch_ms,
                end: p.epoch_ms,
                low: p.state.r,
                high: p.state.r,
            })
        }
        boxes.last_mut().unwrap().extend(&pair[1]);
    }
    boxes
}
fn excluded(a: &[Bounds], b: &[Bounds]) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    // The half-diagonal bounds both RTN orientations. Keep a rounding margin.
    let reach = BOX_KM[0].hypot(BOX_KM[1]).hypot(BOX_KM[2]) + 1e-6;
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let (x, y) = (&a[i], &b[j]);
        if x.start <= y.end && y.start <= x.end && x.overlaps(y, reach) {
            return false;
        }
        // Equal end times close both intervals. Their shared endpoint was
        // checked above. Advancing just one side would compare the old box
        // with a neighbouring box only in one ordering of the inputs.
        i += usize::from(x.end <= y.end);
        j += usize::from(y.end <= x.end);
    }
    true
}
#[cfg(test)]
mod regression;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::State;
    fn point(t: i64, y: f64) -> Sample {
        Sample {
            epoch_ms: t,
            state: State {
                r: [6900., y, 0.],
                v: [0., 0., 7.],
            },
            position_covariance_km2: None,
        }
    }
    #[test]
    fn radial_test_only_when_enabled() {
        let a = [point(0, 0.), point(60000, 0.)];
        let mut b = a;
        // Oblique separation exceeds the RTN diagonal but not any single axis bound.
        let mut c = a;
        for (pair, r) in [(&mut b, 6980.), (&mut c, 6900.)] {
            for sample in pair {
                sample.state.r = [r / 2_f64.sqrt(), r / 2_f64.sqrt(), 0.];
            }
        }
        let x = WindowIndex::new(&b, 120000).unwrap();
        let y = WindowIndex::new(&c, 120000).unwrap();
        assert!(!excluded(&x.boxes, &y.boxes));
        assert!(x.excludes(&y));
        assert!(
            !WindowIndex::new(&b, 0)
                .unwrap()
                .excludes(&WindowIndex::new(&c, 0).unwrap())
        );
    }
    #[test]
    fn equal_ends_do_not_compare_stale_boxes_in_one_order() {
        let a = enclose(&[point(0, 0.), point(10, 100.), point(20, 200.)], 10);
        let b = enclose(&[point(0, -200.), point(10, -100.), point(20, 0.)], 10);
        assert!(excluded(&a, &b));
        assert!(excluded(&b, &a));
    }
    #[test]
    fn segment_straddling_grid_cannot_be_pruned() {
        let a = [point(-1, 0.), point(61_001, 0.)];
        let b = [point(5_000, -100.), point(55_000, 100.)];
        let c = [point(5_000, 100.), point(55_000, 101.)];
        for step in [1, 3_001, 30_000, 60_000] {
            let x = enclose(&a, step);
            assert!(!excluded(&x, &enclose(&b, step)));
            assert!(excluded(&x, &enclose(&c, step)));
            assert!(!excluded(&x, &enclose(&c, 0)));
        }
    }
}
