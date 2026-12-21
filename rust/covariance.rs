//! Linearized Cartesian covariance transport. No process noise.
use crate::{
    Result,
    propagation::{State, Vector, cross, unit},
};
use serde_json::{Value, json};
use std::array::from_fn;

pub type Matrix<const N: usize> = [[f64; N]; N];
pub type Position = Matrix<3>;

// Strict Cholesky on the correlation matrix. Never add diagonal jitter.
pub fn positive<const N: usize>(c: &Matrix<N>) -> bool {
    let mut l = [[0.; N]; N];
    for i in 0..N {
        if !c[i][i].is_finite() || c[i][i] <= 0. {
            return false;
        }
        for j in 0..=i {
            let scale = c[i][i].sqrt() * c[j][j].sqrt();
            if !c[i][j].is_finite()
                || !c[j][i].is_finite()
                || (c[i][j] - c[j][i]).abs() > 1e-12 * scale
            {
                return false;
            }
            let x = c[i][j] / scale - (0..j).map(|k| l[i][k] * l[j][k]).sum::<f64>();
            if !x.is_finite() {
                return false;
            }
            l[i][j] = if i == j {
                if x <= 1e-14 {
                    return false;
                }
                x.sqrt()
            } else {
                x / l[j][j]
            };
        }
    }
    true
}

fn transform<const N: usize>(a: Matrix<N>, c: Matrix<N>) -> Matrix<N> {
    let ac: Matrix<N> = from_fn(|i| from_fn(|j| (0..N).map(|k| a[i][k] * c[k][j]).sum()));
    let mut out = [[0.; N]; N];
    for i in 0..N {
        for j in 0..=i {
            out[i][j] = (0..N).map(|k| ac[i][k] * a[j][k]).sum();
            out[j][i] = out[i][j];
        }
    }
    out
}

pub fn position(s: State, frame: &str, [a, b, c, d, e, f, _]: [f64; 7]) -> Option<Position> {
    let p = [[a, b, d], [b, c, e], [d, e, f]];
    if !positive(&p) {
        return None;
    }
    match frame {
        "UVW" | "RTN" | "RSW" => {
            let r = unit(s.r).ok()?;
            let n = unit(cross(s.r, s.v)).ok()?;
            let t = cross(n, r);
            Some(transform(from_fn(|i| [r[i], t[i], n[i]]), p))
        }
        "EME2000" | "J2000" => Some(p),
        _ => None,
    }
}

fn transition(state: State, dt: f64) -> Result<Matrix<6>> {
    let mut phi = [[0.; 6]; 6];
    let eps = 1e-4;
    for j in 0..6 {
        let shifted = |delta: f64| -> Result<[f64; 6]> {
            let mut s = state;
            if j < 3 {
                s.r[j] += delta
            } else {
                s.v[j - 3] += delta
            }
            let end = s.propagate(dt, 30.)?;
            Ok(from_fn(|i| if i < 3 { end.r[i] } else { end.v[i - 3] }))
        };
        let p = shifted(eps)?;
        let m = shifted(-eps)?;
        for i in 0..6 {
            phi[i][j] = (p[i] - m[i]) / (2. * eps)
        }
    }
    Ok(phi)
}

fn transport(s: State, c: Matrix<6>, dt: f64) -> Result<Matrix<6>> {
    s.validate()?;
    if !positive(&c) {
        return Err("expected positive definite symmetric covariance".into());
    }
    if dt == 0. {
        return Ok(c);
    }
    let out = transform(transition(s, dt)?, c);
    if !positive(&out) {
        return Err("unresolved propagated covariance".into());
    }
    Ok(out)
}

pub fn run(body: &str) -> Result<Value> {
    let v: Value = serde_json::from_str(body)?;
    if v["frame"] != "EME2000" {
        return Err("expected EME2000 coordinates".into());
    }
    let vector = |k: &str| serde_json::from_value::<Vector>(v[k].clone());
    let state = State {
        r: vector("position_km")?,
        v: vector("velocity_km_s")?,
    };
    let dt = v["elapsed_s"].as_f64().ok_or("missing elapsed_s")?;
    let c = transport(
        state,
        serde_json::from_value(v["covariance_km_s"].clone())?,
        dt,
    )?;
    let end = state.propagate(dt, 30.)?;
    Ok(
        json!({"frame":"EME2000","elapsed_s":dt,"position_km":end.r,"velocity_km_s":end.v,"covariance_km_s":c,"process_noise":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotation() {
        let s = State {
            r: [0., 6900., 0.],
            v: [-7., 0., 0.],
        };
        let c = position(s, "UVW", [1., 0.2, 2., 0., 0., 3., 0.]).unwrap();
        assert_eq!(c, [[2., -0.2, 0.], [-0.2, 1., 0.], [0., 0., 3.]]);
        assert!(position(s, "RTN", [1., 2., 1., 0., 0., 1., 0.]).is_none());
    }
    #[test]
    fn stm() {
        let s = State {
            r: [6900., 0., 0.],
            v: [0., 5.3, 5.4],
        };
        let mut c: Matrix<6> = from_fn(|i| {
            from_fn(|j| {
                if i != j {
                    0.
                } else if i < 3 {
                    1e-4
                } else {
                    1e-10
                }
            })
        });
        assert_eq!(transport(s, c, 0.).unwrap(), c);
        let p = transition(s, 0.1).unwrap();
        for (i, row) in p.iter().take(3).enumerate() {
            assert!((row[i + 3] - 0.1).abs() < 1e-7)
        }
        let end = transport(s, c, 600.).unwrap();
        assert!((end[0][0] - 0.00024929722789982834).abs() < 1e-10);
        for i in 0..6 {
            for j in 0..6 {
                assert_eq!(end[i][j], end[j][i])
            }
        }
        c[0][1] = 1.;
        assert!(transport(s, c, 0.).is_err());
    }
}
