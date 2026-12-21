//! Closest point over the union of two grids, restricted to their overlap.
use crate::{
    Result,
    covariance::{Position, positive},
    propagation::{State, Vector, cross, dot, norm, unit},
};
use serde_json::{Value, json};
use std::array::from_fn;

#[derive(Clone, Copy)]
pub struct Sample {
    pub ms: i64,
    pub s: State,
    pub cov: Option<Position>,
}

fn sub(a: Vector, b: Vector) -> Vector {
    from_fn(|i| a[i] - b[i])
}
fn blend(a: Vector, b: Vector, f: f64) -> Vector {
    from_fn(|i| a[i] + (b[i] - a[i]) * f)
}

impl Sample {
    fn at(self, next: Self, t: f64) -> Self {
        if t == self.ms as f64 {
            return self;
        }
        if t == next.ms as f64 {
            return next;
        }
        let f = (t - self.ms as f64) / (next.ms - self.ms) as f64;
        Self {
            ms: t.round() as i64,
            s: State {
                r: blend(self.s.r, next.s.r, f),
                v: blend(self.s.v, next.s.v, f),
            },
            cov: self
                .cov
                .zip(next.cov)
                .map(|(a, b)| from_fn(|i| blend(a[i], b[i], f))),
        }
    }
}

struct Minimum {
    t: f64,
    a: Sample,
    b: Sample,
    range: f64,
    boundary: bool,
}

fn minimum(a: &[Sample], b: &[Sample]) -> Result<Minimum> {
    for track in [a, b] {
        if track.len() < 2 || track.windows(2).any(|w| w[0].ms >= w[1].ms) {
            return Err("invalid time grid".into());
        }
    }
    let start = a[0].ms.max(b[0].ms);
    let end = a[a.len() - 1].ms.min(b[b.len() - 1].ms);
    if start >= end {
        return Err("no positive-duration overlap".into());
    }
    let mut i = 0;
    let mut j = 0;
    let mut lo = start;
    let mut best: Option<Minimum> = None;
    while lo < end {
        while a[i + 1].ms <= lo {
            i += 1
        }
        while b[j + 1].ms <= lo {
            j += 1
        }
        let hi = a[i + 1].ms.min(b[j + 1].ms);
        let at = |t| (a[i].at(a[i + 1], t), b[j].at(b[j + 1], t));
        let gap = |t| {
            let (x, y) = at(t);
            sub(y.s.r, x.s.r)
        };
        let r = gap(lo as f64);
        let d = sub(gap(hi as f64), r);
        let dd = dot(d, d);
        let f = if dd > 0. {
            (-dot(r, d) / dd).clamp(0., 1.)
        } else {
            0.
        };
        let t = lo as f64 + f * (hi - lo) as f64;
        let (x, y) = at(t);
        let range = norm(sub(y.s.r, x.s.r));
        if best.as_ref().is_none_or(|prev| range < prev.range) {
            best = Some(Minimum {
                t,
                a: x,
                b: y,
                range,
                boundary: t == start as f64 || t == end as f64,
            });
        }
        lo = hi;
    }
    best.ok_or_else(|| "missing minimum".into())
}

struct Plane {
    miss: [f64; 2],
    cov: [f64; 3],
}
impl Plane {
    fn project(r: Vector, v: Vector, c: Position) -> Result<Self> {
        if !positive(&c) {
            return Err("invalid combined covariance".into());
        }
        let z = unit(v)?;
        let perp = from_fn(|i| r[i] - dot(r, z) * z[i]);
        let seed = if norm(perp) > 1e-9 {
            perp
        } else if z[0].abs() < 0.8 {
            [1., 0., 0.]
        } else {
            [0., 1., 0.]
        };
        let y = unit(cross(z, seed))?;
        let x = cross(y, z);
        let apply = |u| c.map(|row| dot(row, u));
        Ok(Self {
            miss: [dot(r, x), dot(r, y)],
            cov: [dot(x, apply(x)), dot(y, apply(x)), dot(y, apply(y))],
        })
    }

    fn probability(&self, radius: f64) -> Result<f64> {
        let [a, b, c] = self.cov;
        let det = a * c - b * b;
        let [mx, my] = self.miss;
        if !(a > 0. && c > 0. && det.is_finite() && det > 1e-14 * a.max(c).powi(2)) {
            return Err("singular encounter plane".into());
        }
        let major = ((a + c + (a - c).hypot(2. * b)) * 0.5).sqrt();
        let minor = det.sqrt() / major;
        if radius - mx.hypot(my) >= 9. * major {
            return Ok(1.);
        }
        if radius > 32. * minor {
            return Err("narrow distribution beyond quadrature resolution".into());
        }
        // Angular midpoint and radial Simpson integration of the normalized bivariate density.
        let integrate = |n: usize| {
            let h = radius / n as f64;
            let mut sum = 0.;
            for j in 0..4 * n {
                let theta = std::f64::consts::TAU * (j as f64 + 0.5) / (4 * n) as f64;
                let (sin, cos) = theta.sin_cos();
                for i in 1..=n {
                    let w = if i == n {
                        1.
                    } else if i % 2 == 0 {
                        2.
                    } else {
                        4.
                    };
                    let r = h * i as f64;
                    let x = r * cos - mx;
                    let y = r * sin - my;
                    let q = x * x / a + (y - b * x / a).powi(2) * a / det;
                    sum += w * r * (-0.5 * q).exp();
                }
            }
            sum * h / (3. * (4 * n) as f64 * det.sqrt())
        };
        let mut last = integrate(64);
        for n in [128, 256, 512] {
            let p = integrate(n);
            if (f64::MIN_POSITIVE..=1.).contains(&p) && (last - p).abs() <= 1e-6 * p {
                return Ok(p);
            }
            last = p;
        }
        Err("probability underflow or unresolved quadrature".into())
    }
}

pub fn closest(a: &[Sample], b: &[Sample], radius_m: Option<f64>) -> Result<Value> {
    if radius_m.is_some_and(|r| !r.is_finite() || r <= 0.) {
        return Err("expected positive combined radius in metres".into());
    }
    let m = minimum(a, b)?;
    let r = sub(m.b.s.r, m.a.s.r);
    let v = sub(m.b.s.v, m.a.s.v);
    let speed = norm(v);
    let mut result = json!({
        "tca_epoch_ms":m.t.round() as i64,
        "distance_m":m.range*1000.,
        "relative_speed_km_s":speed,
        "overlap_boundary":m.boundary,
        "low_relative_speed":speed<0.1,
        "combined_radius_m":radius_m,
        "pc":null,
        "interpolation":"linear EME2000",
        "model":"independent position errors, short encounter, Gaussian 2D"
    });
    let assess = || -> Result<Plane> {
        if m.boundary {
            return Err("minimum at overlap boundary".into());
        }
        if speed < 0.1 {
            return Err("low relative speed".into());
        }
        let (ca, cb) =
            m.a.cov
                .zip(m.b.cov)
                .ok_or("missing or invalid position covariance")?;
        Plane::project(r, v, from_fn(|i| from_fn(|j| ca[i][j] + cb[i][j])))
    };
    let pc = assess().and_then(|plane| {
        result["plane_covariance_km2"] = json!(plane.cov);
        result["plane_miss_m"] = json!(1000. * plane.miss[0].hypot(plane.miss[1]));
        plane.probability(radius_m.ok_or("missing combined radius")? / 1000.)
    });
    match pc {
        Ok(p) => result["pc"] = json!(p),
        Err(e) => result["pc_unavailable"] = json!(e.to_string()),
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(ms: i64, x: f64, v: f64) -> Sample {
        Sample {
            ms,
            s: State {
                r: [6900., x, 0.],
                v: [0., v, 0.],
            },
            cov: Some([[0.001, 0., 0.], [0., 0.001, 0.], [0., 0., 0.001]]),
        }
    }
    #[test]
    fn staggered() {
        let a = [sample(0, 0., 0.), sample(700, 0., 0.), sample(2000, 0., 0.)];
        let mut b = [sample(200, -1., 1.), sample(2200, 1., 1.)];
        for p in &mut b {
            p.s.r[2] = 0.003
        }
        let m = closest(&a, &b, Some(2.)).unwrap();
        assert_eq!(m["tca_epoch_ms"], 1200);
        assert!((m["distance_m"].as_f64().unwrap() - 3.).abs() < 0.001);
        assert!(m["pc"].as_f64().unwrap() > 0.);
        assert!(closest(&a, &b, None).unwrap()["pc"].is_null());
        b[0].cov = None;
        assert!(closest(&a, &b, Some(2.)).unwrap()["pc"].is_null());
        assert!(closest(&a, &[sample(2000, 0., 1.), sample(3000, 0., 1.)], None).is_err());
    }
    #[test]
    fn boundaries_and_speed() {
        let a = [sample(0, 0., 0.), sample(1000, 0., 0.)];
        for b in [
            [sample(0, 1., 1.), sample(1000, 2., 1.)],
            [sample(0, -0.01, 0.02), sample(1000, 0.01, 0.02)],
        ] {
            let m = closest(&a, &b, Some(1.)).unwrap();
            assert!(m["pc"].is_null() && m["pc_unavailable"].is_string());
        }
    }
    #[test]
    fn exact_knot_and_earliest_tie() {
        let a = [sample(0, 0., 0.), sample(4000, 0., 0.)];
        let mut b = [
            sample(0, -1., 1.),
            sample(1000, 0., 1.),
            sample(2000, 1., 1.),
            sample(4000, -1., -1.),
        ];
        b[0].cov = None;
        b[2].cov = None;
        let result = closest(&a, &b, Some(2.)).unwrap();
        assert_eq!(result["tca_epoch_ms"], 1000);
        assert_eq!(result["distance_m"], 0.);
        assert!(result["pc"].as_f64().unwrap() > 0.);
        assert!(closest(&a, &b, Some(-1.)).is_err());
    }
    #[test]
    fn disk() {
        let p = Plane {
            miss: [0., 0.],
            cov: [0.001, 0., 0.001],
        };
        let expected = 1. - (-0.5_f64).exp();
        assert!((p.probability(0.001_f64.sqrt()).unwrap() - expected).abs() < 1e-6);
        let plane = Plane::project(
            [0.01, 0.02, 0.],
            [0., 0., 12.],
            [[0.001, 0.0002, 0.], [0.0002, 0.002, 0.], [0., 0., 0.003]],
        )
        .unwrap();
        assert!((plane.probability(0.005).unwrap() - 0.007785760489206689).abs() < 1e-6);
        assert!(
            Plane {
                miss: [200., 0.],
                ..p
            }
            .probability(0.01)
            .is_err()
        );
    }
}
