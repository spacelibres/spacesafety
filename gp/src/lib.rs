//! GP propagation without I/O.
#![forbid(unsafe_code)]
pub mod agreement;
pub mod arc;
mod differences;
mod joint;
pub mod sweep;
pub use joint::JointComparison;
pub mod tle;
mod tle_epoch;
use chrono::{Datelike, NaiveDateTime};
pub use sgp4::{Classification, Elements, chrono};
use sofars::{
    erst::eqeq94,
    pnp::pnm80,
    ts::dat,
    vm::{rz, trxp},
};
pub use tle_epoch::{TleEpochError, checked_tle_epoch};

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

/// Minimal GP input used by SGP4. The epoch retains sub-millisecond precision.
#[derive(Clone, Debug, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Deserialize, serde::Serialize),
    serde(deny_unknown_fields)
)]
pub struct MeanElements {
    pub norad_id: u64,
    pub epoch: chrono::DateTime<chrono::Utc>,
    pub ephemeris_type: u8,
    pub inclination_deg: f64,
    pub raan_deg: f64,
    pub eccentricity: f64,
    pub arg_perigee_deg: f64,
    pub mean_anomaly_deg: f64,
    pub mean_motion_rev_per_day: f64,
    pub bstar: f64,
}
/// Whole-set comparison, independent of the catalogues supplying the records.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EpochComparison {
    Earlier,
    Later,
    Identical,
    Conflict,
}
impl MeanElements {
    /// Compare UTC instants at full precision. No interpolation or propagation.
    /// Different objects and invalid GP inputs cannot be compared.
    pub fn compare_epoch(&self, other: &Self) -> Result<EpochComparison, Error> {
        use std::cmp::Ordering;
        if self.norad_id == 0 || self.norad_id != other.norad_id {
            return Err(Error::Elements);
        }
        Orbit::from_gp(self)?;
        Orbit::from_gp(other)?;
        Ok(match self.epoch.cmp(&other.epoch) {
            Ordering::Less => EpochComparison::Earlier,
            Ordering::Greater => EpochComparison::Later,
            Ordering::Equal if self == other => EpochComparison::Identical,
            Ordering::Equal => EpochComparison::Conflict,
        })
    }
}

impl From<&Elements> for MeanElements {
    fn from(e: &Elements) -> Self {
        Self {
            norad_id: e.norad_id,
            epoch: e.datetime.and_utc(),
            ephemeris_type: e.ephemeris_type,
            inclination_deg: e.inclination,
            raan_deg: e.right_ascension,
            eccentricity: e.eccentricity,
            arg_perigee_deg: e.argument_of_perigee,
            mean_anomaly_deg: e.mean_anomaly,
            mean_motion_rev_per_day: e.mean_motion,
            bstar: e.drag_term,
        }
    }
}

/// WGS-72 SGP4, with deep-space terms selected by the model.
pub struct Orbit {
    constants: sgp4::Constants,
    epoch: NaiveDateTime,
}
impl Orbit {
    pub fn new(e: &Elements) -> Result<Self, Error> {
        if !e.mean_motion_dot.is_finite() || !e.mean_motion_ddot.is_finite() {
            return Err(Error::Elements);
        }
        Self::from_gp(&e.into())
    }

    pub fn from_gp(e: &MeanElements) -> Result<Self, Error> {
        if !(0.0..1.0).contains(&e.eccentricity)
            || !(0.0..=180.).contains(&e.inclination_deg)
            || !e.mean_motion_rev_per_day.is_finite()
            || e.mean_motion_rev_per_day <= 0.
            || !e.bstar.is_finite()
            || [e.raan_deg, e.arg_perigee_deg, e.mean_anomaly_deg]
                .iter()
                .any(|v| !(0.0..=360.).contains(v))
            || !matches!(e.ephemeris_type, 0 | 2 | 3)
            || !(1957..=9999).contains(&e.epoch.year())
            || e.epoch.timestamp_subsec_nanos() >= 1_000_000_000
        {
            return Err(Error::Elements);
        }
        let epoch = e.epoch.naive_utc();
        let orbit = sgp4::Orbit::from_kozai_elements(
            &sgp4::WGS72,
            e.inclination_deg.to_radians(),
            e.raan_deg.to_radians(),
            e.eccentricity,
            e.arg_perigee_deg.to_radians(),
            e.mean_anomaly_deg.to_radians(),
            e.mean_motion_rev_per_day * (std::f64::consts::PI / 720.),
        )
        .map_err(|_| Error::Elements)?;
        Ok(Self {
            constants: sgp4::Constants::new(
                sgp4::WGS72,
                sgp4::afspc_epoch_to_sidereal_time,
                sgp4::julian_years_since_j2000_afspc_compatibility_mode(&epoch),
                e.bstar,
                orbit,
            )
            .map_err(|_| Error::Elements)?,
            epoch,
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
        self.at_utc(utc.and_utc(), frame)
    }

    /// Propagate to a shared instant, retaining the fractional GP epoch in the interval.
    pub fn at_utc(
        &self,
        instant: chrono::DateTime<chrono::Utc>,
        frame: Frame,
    ) -> Result<State, Error> {
        let utc = instant.naive_utc();
        let ns = (utc - self.epoch).num_nanoseconds().ok_or(Error::Time)?;
        if ns.unsigned_abs() > 604_800_000_000_000
            || instant.timestamp_subsec_nanos() >= 1_000_000_000
        {
            return Err(Error::Time);
        }
        let pv = self
            .constants
            .propagate_afspc_compatibility_mode(sgp4::MinutesSinceEpoch(
                ns as f64 / 60_000_000_000.,
            ))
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
    fn absolute_utc_retains_fractional_epoch() {
        let orbit = vanguard();
        let exact = orbit.epoch.and_utc();
        let floor = chrono::DateTime::from_timestamp_millis(exact.timestamp_millis()).unwrap();
        let p = orbit.at_utc(exact, Frame::Teme).unwrap();
        assert_eq!(p.position_km, orbit.at(0, Frame::Teme).unwrap().position_km);
        let earlier = orbit.at_utc(floor, Frame::Teme).unwrap();
        assert_eq!(earlier.utc, floor.naive_utc());
        let dt = (exact - floor).num_nanoseconds().unwrap() as f64 / 1e9;
        assert!(dt > 0.0005);
        assert!((p.position_km[1] - earlier.position_km[1] - dt * p.velocity_km_s[1]).abs() < 1e-6);
        for sign in [-1, 1] {
            let edge = exact + chrono::Duration::days(7 * sign);
            assert!(orbit.at_utc(edge, Frame::Teme).is_ok());
            assert_eq!(
                orbit
                    .at_utc(edge + chrono::Duration::nanoseconds(sign), Frame::Teme)
                    .unwrap_err(),
                Error::Time
            );
        }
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
