use super::{MU, RE, State, cross, dot, norm};
use crate::Result;
use std::{array::from_fn, f64::consts::TAU};

/// Osculating elements of an elliptic EME2000 state, not SGP4 mean elements.
/// Angles are in degrees. Undefined angles are absent rather than set to zero.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrbitalElements {
    pub semi_major_axis_km: f64,
    /// Semi-major axis minus the equatorial reference radius (6378.137 km).
    pub sma_altitude_km: f64,
    /// Instantaneous geocentric radius minus the same reference radius.
    pub altitude_km: f64,
    pub eccentricity: f64,
    pub inclination_deg: f64,
    pub raan_deg: Option<f64>,
    pub argument_of_perigee_deg: Option<f64>,
    pub mean_anomaly_deg: Option<f64>,
    pub period_s: f64,
}

fn degrees(rad: f64) -> f64 {
    rad.to_degrees().rem_euclid(360.) % 360.
}
impl State {
    /// Two-body state conversion. Requires a bound, non-radial orbit.
    /// Treat e or sin(i) <= 1e-10 as singular for the associated angles.
    pub fn orbital_elements(self) -> Result<OrbitalElements> {
        let State { r, v } = self.validate()?;
        let radius = norm(r);
        let h = cross(r, v);
        let momentum = norm(h);
        let inv_a = 2. / radius - dot(v, v) / MU;
        if momentum <= 1e-12 || inv_a <= 0. {
            return Err("expected non-radial elliptic orbit".into());
        }
        let a = 1. / inv_a;
        let vxh = cross(v, h);
        let ev = from_fn(|i| vxh[i] / MU - r[i] / radius);
        let e = norm(ev);
        if e >= 1. {
            return Err("expected eccentricity below one".into());
        }
        let node = [-h[1], h[0], 0.];
        let inclined = norm(node) > 1e-10 * momentum;
        let eccentric = e > 1e-10;
        let argument_of_perigee_deg = (inclined && eccentric)
            .then(|| degrees((dot(cross(node, ev), h) / momentum).atan2(dot(node, ev))));
        let mean_anomaly_deg = eccentric.then(|| {
            let eccentric_anomaly = (dot(r, v) / (a * MU).sqrt()).atan2(1. - radius / a);
            degrees(eccentric_anomaly - e * eccentric_anomaly.sin())
        });
        Ok(OrbitalElements {
            semi_major_axis_km: a,
            sma_altitude_km: a - RE,
            altitude_km: radius - RE,
            eccentricity: e,
            inclination_deg: norm(node).atan2(h[2]).to_degrees(),
            raan_deg: inclined.then(|| degrees(node[1].atan2(node[0]))),
            argument_of_perigee_deg,
            mean_anomaly_deg,
            period_s: TAU * (a.powi(3) / MU).sqrt(),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn near(x: f64, y: f64) {
        assert!((x - y).abs() < 1e-8, "{x} != {y}")
    }
    #[test]
    fn circular_equatorial() {
        for sign in [-1., 1.] {
            let el = State {
                r: [7000., 0., 0.],
                v: [0., sign * (MU / 7000.).sqrt(), 0.],
            }
            .orbital_elements()
            .unwrap();
            near(el.semi_major_axis_km, 7000.);
            near(el.period_s, 5828.516637686015);
            near(el.inclination_deg, if sign > 0. { 0. } else { 180. });
            assert_eq!(
                (el.raan_deg, el.argument_of_perigee_deg, el.mean_anomaly_deg),
                (None, None, None)
            );
        }
    }
    #[test]
    fn polar_ellipse_inbound() {
        // Node points to -Y, perigee points to +Z. E = 270 degrees.
        let a = 8000.;
        let e = 0.1_f64;
        let el = State {
            r: [0., -a * (1. - e * e).sqrt(), -a * e],
            v: [0., 0., (MU / a).sqrt()],
        }
        .orbital_elements()
        .unwrap();
        near(el.semi_major_axis_km, a);
        near(el.eccentricity, e);
        near(el.raan_deg.unwrap(), 270.);
        near(el.inclination_deg, 90.);
        near(el.argument_of_perigee_deg.unwrap(), 90.);
        near(el.mean_anomaly_deg.unwrap(), 270. + e.to_degrees());
        near(degrees(-TAU), 0.);
    }
    #[test]
    fn unsupported_states() {
        for v in [[7., 0., 0.], [0., 12., 0.], [0., f64::NAN, 0.]] {
            assert!(
                State {
                    r: [7000., 0., 0.],
                    v
                }
                .orbital_elements()
                .is_err()
            )
        }
    }
}
