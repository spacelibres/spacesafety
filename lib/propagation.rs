//! EME2000 Cartesian states in km and km/s. Elapsed time in seconds.
mod elements;
use crate::Result;
pub use elements::OrbitalElements;
use std::array::from_fn;

const MU: f64 = 398600.4418;
const RE: f64 = 6378.137;
const J2: f64 = 1.08262668e-3;
pub type Vector = [f64; 3];

pub(crate) fn dot(a: Vector, b: Vector) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn norm(a: Vector) -> f64 {
    dot(a, a).sqrt()
}
pub(crate) fn cross([x, y, z]: Vector, [a, b, c]: Vector) -> Vector {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}
pub(crate) fn unit(a: Vector) -> Result<Vector> {
    let n = norm(a);
    if !n.is_finite() || n <= 1e-12 {
        return Err("undefined RTN basis".into());
    }
    Ok(a.map(|x| x / n))
}

#[derive(Clone, Copy, Debug)]
pub struct State {
    /// EME2000 position in kilometres.
    pub r: Vector,
    /// EME2000 velocity in kilometres per second.
    pub v: Vector,
}

#[derive(Clone, Copy, Debug)]
pub struct Residual {
    pub position_m: f64,
    pub velocity_m_s: f64,
    pub rtn_m: Vector,
}

impl State {
    pub fn validate(self) -> Result<Self> {
        if !(RE..=1e6).contains(&norm(self.r)) || !(0.0..=100.).contains(&norm(self.v)) {
            return Err("outside Earth orbit propagation domain".into());
        }
        Ok(self)
    }
    fn derivative(self) -> Result<Self> {
        self.validate()?;
        let d = norm(self.r);
        let f = 1.5 * J2 * MU * RE * RE / d.powi(5);
        let z = 5. * (self.r[2] / d).powi(2);
        Ok(Self {
            r: self.v,
            v: from_fn(|i| self.r[i] * (-MU / d.powi(3) + f * (z - if i == 2 { 3. } else { 1. }))),
        })
    }
    fn offset(self, b: Self, h: f64) -> Self {
        Self {
            r: from_fn(|i| self.r[i] + h * b.r[i]),
            v: from_fn(|i| self.v[i] + h * b.v[i]),
        }
    }
    /// Two-body + J2 RK4. Signed duration and positive step (0.01–30) in seconds.
    pub fn propagate(mut self, seconds: f64, step: f64) -> Result<Self> {
        self.validate()?;
        if !seconds.is_finite() || !(0.01..=30.).contains(&step) || seconds.abs() / step > 100000. {
            return Err("invalid or excessive propagation interval".into());
        }
        let mut remaining = seconds.abs();
        while remaining > 0. {
            let h = remaining.min(step).copysign(seconds);
            let a = self.derivative()?;
            let b = self.offset(a, h / 2.).derivative()?;
            let c = self.offset(b, h / 2.).derivative()?;
            let d = self.offset(c, h).derivative()?;
            let weighted = a.offset(b, 2.).offset(c, 2.).offset(d, 1.);
            self = self.offset(weighted, h / 6.).validate()?;
            remaining -= h.abs();
        }
        Ok(self)
    }
    pub fn residual(self, reference: Self) -> Result<Residual> {
        self.validate()?;
        reference.validate()?;
        let radial = unit(reference.r)?;
        let normal = unit(cross(reference.r, reference.v))?;
        let transverse = cross(normal, radial);
        let dr = from_fn(|i| 1000. * (self.r[i] - reference.r[i]));
        let dv = from_fn(|i| 1000. * (self.v[i] - reference.v[i]));
        Ok(Residual {
            position_m: norm(dr),
            velocity_m_s: norm(dv),
            rtn_m: [radial, transverse, normal].map(|axis| dot(axis, dr)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const START: State = State {
        r: [6900., 0., 0.],
        v: [0., 5.3, 5.4],
    };
    #[test]
    fn legacy_hour() {
        let expected = State {
            r: [-4221.536285754656, -3718.307961812606, -3800.354358981456],
            v: [5.984301201938574, -3.3917806545185663, -3.4312861346872365],
        };
        let e = START
            .propagate(3600., 30.)
            .unwrap()
            .residual(expected)
            .unwrap();
        assert!(e.position_m < 0.001 && e.velocity_m_s < 1e-6);
    }
    #[test]
    fn analytic_equator_and_reverse() {
        let radius = 6900.;
        let speed = (MU / radius * (1. + 1.5 * J2 * (RE / radius).powi(2))).sqrt();
        let start = State {
            v: [0., speed, 0.],
            ..START
        };
        let period = std::f64::consts::TAU * radius / speed;
        for dt in [period, -period] {
            let end = start.propagate(dt, 5.).unwrap();
            assert!(end.residual(start).unwrap().position_m < 0.1);
        }
        let delta = State {
            r: [6900.001, -0.002, 0.003],
            ..start
        }
        .residual(start)
        .unwrap();
        assert!(norm(from_fn(|i| delta.rtn_m[i] - [1., -2., 3.][i])) < 1e-8);
    }
    #[test]
    fn rejects_invalid() {
        for dt in [f64::NAN, 1e10] {
            assert!(START.propagate(dt, 5.).is_err())
        }
        assert!(START.propagate(60., 0.).is_err());
        assert!(
            State {
                r: [0.; 3],
                ..START
            }
            .propagate(0., 5.)
            .is_err()
        );
        assert!(
            START
                .residual(State {
                    v: [0.; 3],
                    ..START
                })
                .is_err()
        );
    }
}
