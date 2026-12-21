//! Linearized Cartesian covariance transport. No process noise.
use crate::{
    Result,
    propagation::{State, cross, unit},
};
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

/// Axes of the position covariance at the state epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PositionFrame {
    Eme2000,
    Rtn,
}

/// Columns are radial, transverse, normal unit vectors in the state's frame.
pub fn rtn_axes(s: State) -> Result<Position> {
    s.validate()?;
    let r = unit(s.r)?;
    let n = unit(cross(s.r, s.v))?;
    let t = cross(n, r);
    Ok(from_fn(|i| [r[i], t[i], n[i]]))
}

/// Rotate Cartesian uncertainty by diag(R,R), without a velocity transport term.
/// This is the SpaceSafety OEM export convention, not a propagation model.
pub fn rotate_cartesian(r: Position, c: Matrix<6>) -> Option<Matrix<6>> {
    for i in 0..3 {
        for j in 0..=i {
            let dot: f64 = (0..3).map(|k| r[i][k] * r[j][k]).sum();
            if !dot.is_finite() || (dot - f64::from(i == j)).abs() > 1e-12 {
                return None;
            }
        }
    }
    if !positive(&c) {
        return None;
    }
    let a = from_fn(|i| from_fn(|j| if i / 3 == j / 3 { r[i % 3][j % 3] } else { 0. }));
    let out = transform(a, c);
    positive(&out).then_some(out)
}

/// Rotate a positive-definite position covariance (km²) into EME2000.
pub fn position(s: State, frame: PositionFrame, p: Position) -> Option<Position> {
    s.validate().ok()?;
    if !positive(&p) {
        return None;
    }
    match frame {
        PositionFrame::Rtn => Some(transform(rtn_axes(s).ok()?, p)),
        PositionFrame::Eme2000 => Some(p),
    }
}

pub fn transition(state: State, dt: f64) -> Result<Matrix<6>> {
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

/// Propagate a symmetric positive definite 6×6 covariance in [km, km/s] units over dt seconds.
pub fn transport(s: State, c: Matrix<6>, dt: f64) -> Result<Matrix<6>> {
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotation() {
        let s = State {
            r: [0., 6900., 0.],
            v: [-7., 0., 0.],
        };
        let c = position(
            s,
            PositionFrame::Rtn,
            [[1., 0.2, 0.], [0.2, 2., 0.], [0., 0., 3.]],
        )
        .unwrap();
        assert_eq!(c, [[2., -0.2, 0.], [-0.2, 1., 0.], [0., 0., 3.]]);
        assert!(
            position(
                s,
                PositionFrame::Rtn,
                [[1., 2., 0.], [2., 1., 0.], [0., 0., 1.]]
            )
            .is_none()
        );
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
