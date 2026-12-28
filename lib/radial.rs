//! Conservative Earth-centred radius bounds for piecewise linear EME2000 tracks.
use crate::{
    Result, Sample,
    encounter::{BOX_KM, validate_track},
    propagation::{dot, norm},
};

/// Inclusive radius extrema in kilometres, including the interior of every chord.
/// Bounds belong to the input track and must be recomputed after any state change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadialEnvelope {
    min_km: f64,
    max_km: f64,
}
impl RadialEnvelope {
    /// Validate the same time grid and states as the encounter kernel.
    pub fn from_samples(samples: &[Sample]) -> Result<Self> {
        validate_track(samples)?;
        let mut min_km = norm(samples[0].state.r);
        let mut max_km = min_km;
        for w in samples.windows(2) {
            let a = w[0].state.r;
            let b = w[1].state.r;
            let delta = std::array::from_fn(|i| b[i] - a[i]);
            let d2 = dot(delta, delta);
            let radius = norm(b);
            min_km = min_km.min(radius);
            max_km = max_km.max(radius);
            // Squared radius is convex on the chord. A stationary segment
            // already has both extrema at its endpoints.
            if d2 > 0. {
                let t = -dot(a, delta) / d2;
                if t > 0. && t < 1. {
                    min_km = min_km.min(norm(std::array::from_fn(|i| a[i] + delta[i] * t)));
                }
            }
        }
        Ok(Self { min_km, max_km })
    }
    pub fn min_km(self) -> f64 {
        self.min_km
    }
    pub fn max_km(self) -> f64 {
        self.max_km
    }
    /// True rules out both RTN boxes by the reverse triangle inequality.
    /// False only means that screening must continue. Allow 1 mm for roundoff.
    pub fn excludes(self, other: Self) -> bool {
        let reach = norm(BOX_KM) + 1e-6;
        self.min_km > other.max_km + reach || other.min_km > self.max_km + reach
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{State, screen};
    fn point(epoch_ms: i64, x: f64, y: f64) -> Sample {
        Sample {
            epoch_ms,
            state: State {
                r: [x, y, 0.],
                v: [0., 7., 0.],
            },
            position_covariance_km2: None,
        }
    }
    fn fixed(r: f64) -> [Sample; 2] {
        [point(0, r, 0.), point(600000, r, 0.)]
    }
    fn bounds(s: &[Sample]) -> RadialEnvelope {
        RadialEnvelope::from_samples(s).unwrap()
    }
    #[test]
    fn interior_minimum_must_not_hide_a_conjunction() {
        let a = fixed(6900.);
        let b = [point(0, 6900.01, -1200.), point(600000, 6900.01, 1200.)];
        let r = bounds(&b);
        assert!(r.max_km() - 6900. > norm(BOX_KM));
        assert!((r.min_km() - 6900.01).abs() < 1e-9);
        assert!(!bounds(&a).excludes(r));
        assert!(!screen(&a, &b, None).unwrap().unwrap().events.is_empty());
        assert!(RadialEnvelope::from_samples(&[a[0], a[0]]).is_err());
        assert!(RadialEnvelope::from_samples(&[]).is_err());
        assert!(RadialEnvelope::from_samples(&fixed(f64::NAN)).is_err());
    }
    fn shell(alt: f64, e: f64, angle: f64) -> Vec<Sample> {
        (0..=720)
            .map(|i| {
                let f = i as f64 * std::f64::consts::TAU / 720.;
                let r = (6378.137 + alt) * (1. - e * e) / (1. + e * f.cos());
                let mut s = point(i * 8000, r * f.cos(), r * f.sin() * angle.cos());
                s.state.r[2] = r * f.sin() * angle.sin();
                s.state.v = [
                    -7. * f.sin(),
                    7. * f.cos() * angle.cos(),
                    7. * f.cos() * angle.sin(),
                ];
                s
            })
            .collect()
    }
    #[test]
    fn planes_shells_and_reach() {
        let base = bounds(&shell(472.5, 0., 0.));
        assert!(base.excludes(bounds(&shell(550., 0., 0.))));
        for deg in [5_f64, 180.] {
            for alt in [472.5, 485.] {
                assert!(!base.excludes(bounds(&shell(alt, 0., deg.to_radians()))));
            }
        }
        let near = [485., 472.5, 462.5].map(|h| bounds(&shell(h, 0.001, 0.)));
        for a in near {
            for b in near {
                assert!(!a.excludes(b))
            }
            for (h, e) in [
                (1200., 0.0005),
                (780., 0.0002),
                (20200., 0.01),
                (35786., 0.0001),
                (800., 0.006),
            ] {
                let b = bounds(&shell(h, e, 1.));
                assert!(a.excludes(b) && b.excludes(a));
            }
        }
        let a = bounds(&fixed(6900.));
        for (offset, reject) in [(-0.1, false), (0., false), (0.1, true)] {
            let b = bounds(&fixed(6900. + norm(BOX_KM) + offset));
            assert_eq!(a.excludes(b), reject);
        }
        let (a, b) = (shell(485., 0., 0.), shell(473., 0., 0.));
        assert!(!bounds(&a).excludes(bounds(&b)));
        assert!(screen(&a, &b, None).unwrap().unwrap().events.is_empty());
    }
}
