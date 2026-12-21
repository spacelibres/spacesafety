//! GP propagation without I/O.
#![forbid(unsafe_code)]
use chrono::{Datelike, NaiveDateTime};
pub use sgp4::{Classification, Elements, chrono};
use sofars::{
    erst::eqeq94,
    pnp::pnm80,
    ts::dat,
    vm::{rz, trxp},
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Frame {
    Teme,
    Eme2000,
}

#[derive(Debug, Clone, Copy)]
pub struct State {
    pub utc: NaiveDateTime,
    pub frame: Frame,
    pub position_km: [f64; 3],
    pub velocity_km_s: [f64; 3],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Error {
    Elements,
    Time,
    Propagation,
    Decayed,
}

/// WGS-72 SGP4, with deep-space terms selected by the model.
pub struct Orbit {
    constants: sgp4::Constants,
    epoch: NaiveDateTime,
}
impl Orbit {
    pub fn new(e: &Elements) -> Result<Self, Error> {
        if !(0.0..1.0).contains(&e.eccentricity)
            || !(0.0..=180.).contains(&e.inclination)
            || !e.mean_motion.is_finite()
            || e.mean_motion <= 0.
            || !e.drag_term.is_finite()
            || !e.mean_motion_dot.is_finite()
            || !e.mean_motion_ddot.is_finite()
            || [e.right_ascension, e.argument_of_perigee, e.mean_anomaly]
                .iter()
                .any(|v| !(0.0..=360.).contains(v))
            || !matches!(e.ephemeris_type, 0 | 2 | 3)
        {
            return Err(Error::Elements);
        }
        Ok(Self {
            constants: sgp4::Constants::from_elements_afspc_compatibility_mode(e)
                .map_err(|_| Error::Elements)?,
            epoch: e.datetime,
        })
    }

    /// UTC offset relative to GP epoch. Valid for offsets within seven days.
    pub fn at(&self, offset_ms: i64, frame: Frame) -> Result<State, Error> {
        if offset_ms.unsigned_abs() > 604800000 {
            return Err(Error::Time);
        }
        let utc = self
            .epoch
            .checked_add_signed(chrono::Duration::milliseconds(offset_ms))
            .ok_or(Error::Time)?;
        let pv = self
            .constants
            .propagate_afspc_compatibility_mode(sgp4::MinutesSinceEpoch(offset_ms as f64 / 60000.))
            .map_err(|_| Error::Propagation)?;
        let (mut p, mut v) = (pv.position, pv.velocity);
        if p.iter().map(|x| x * x).sum::<f64>() < 6378.135_f64.powi(2) {
            return Err(Error::Decayed);
        }
        if frame == Frame::Eme2000 {
            let (jd, tt) = tt(utc)?;
            // J2000 -> true of date -> TEME. Rotate inertial velocity as a vector.
            let mut m = pnm80(jd, tt);
            rz(eqeq94(jd, tt), &mut m);
            trxp(&m, &pv.position, &mut p);
            trxp(&m, &pv.velocity, &mut v);
        }
        if !p.iter().chain(&v).all(|n| n.is_finite()) {
            return Err(Error::Propagation);
        }
        Ok(State {
            utc,
            frame,
            position_km: p,
            velocity_km_s: v,
        })
    }
}
fn tt(t: NaiveDateTime) -> Result<(f64, f64), Error> {
    let seconds = t
        .signed_duration_since(t.date().into())
        .num_nanoseconds()
        .ok_or(Error::Time)? as f64
        / 1e9;
    let leap = dat(t.year(), t.month() as i32, t.day() as i32, seconds / 86400.)
        .map_err(|_| Error::Time)?;
    Ok((
        t.num_days_from_ce() as f64 + 1721424.5,
        (seconds + leap + 32.184) / 86400.,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn vanguard() -> Orbit {
        let e = Elements::from_tle(
            None,
            b"1 00005U 58002B   00179.78495062  .00000023  00000-0  28098-4 0  4753",
            b"2 00005  34.2682 348.7242 1859667 331.7664  19.3264 10.82419157413667",
        )
        .unwrap();
        Orbit::new(&e).unwrap()
    }
    #[test]
    fn vallado_case_5() {
        let orbit = vanguard();
        let s = orbit.at(21600000, Frame::Teme).unwrap();
        for (v, reference) in
            s.position_km
                .into_iter()
                .zip([-7154.03120202, -3783.17682504, -3536.19412294])
        {
            assert!((v - reference).abs() < 1e-6);
        }
        for (v, reference) in
            s.velocity_km_s
                .into_iter()
                .zip([4.741887409, -4.151817765, -2.093935425])
        {
            assert!((v - reference).abs() < 1e-8);
        }
        assert_eq!(orbit.at(i64::MIN, Frame::Teme).unwrap_err(), Error::Time);
    }
    #[test]
    fn sidereal_paths_agree() {
        use sofars::{
            erst::{gmst82, gst94},
            vm::rxp,
        };
        let orbit = vanguard();
        let s = orbit.at(0, Frame::Eme2000).unwrap();
        let (jd, f) = tt(s.utc).unwrap();
        assert_eq!(jd, 2451722.5);
        let mut m = pnm80(jd, f);
        rz(gst94(jd, f) - gmst82(jd, f), &mut m);
        let mut p = [0.; 3];
        rxp(&m, &s.position_km, &mut p);
        for (v, reference) in p
            .into_iter()
            .zip([7022.46529266, -1400.08296755, 0.03995155])
        {
            assert!((v - reference).abs() < 1e-6);
        }
    }
}
