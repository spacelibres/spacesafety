//! Compare actual operator ephemeris sample times against one GP model.
//! No interpolation, covariance, measurement or collision interpretation.
use crate::{Error, Frame, MeanElements, Orbit, chrono::DateTime};

/// UTC Unix milliseconds and an EME2000 position, in kilometres.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Position {
    pub epoch_ms: i64,
    pub position_km: [f64; 3],
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Distances {
    pub samples: u64,
    pub rms_km: Option<f64>,
    pub max_km: Option<f64>,
    /// Earliest occurrence in the event of a tie.
    pub peak_epoch_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Profile {
    pub input_samples: u64,
    pub outside_time_domain: u64,
    pub decayed: u64,
    pub propagation_failed: u64,
    pub all: Distances,
    pub before_epoch: Distances,
    pub zero_to_under_six_hours: Distances,
    pub six_to_under_24_hours: Distances,
    pub day_to_week: Distances,
}

#[derive(Default)]
struct Accumulator {
    sum_squares: f64,
    result: Distances,
}
impl Accumulator {
    fn add(&mut self, ms: i64, d: f64) -> Result<(), Error> {
        self.sum_squares = d.mul_add(d, self.sum_squares);
        if !self.sum_squares.is_finite() {
            return Err(Error::Propagation);
        }
        self.result.samples += 1;
        if self.result.max_km.is_none_or(|m| m < d) {
            self.result.max_km = Some(d);
            self.result.peak_epoch_ms = Some(ms);
        }
        Ok(())
    }
    fn finish(mut self) -> Distances {
        if self.result.samples > 0 {
            self.result.rms_km = Some((self.sum_squares / self.result.samples as f64).sqrt());
        }
        self.result
    }
}

impl MeanElements {
    /// Compare each supplied vertex with SGP4 at its original time. Uses
    /// constant auxiliary memory. RMS weights individual samples equally.
    /// Invalid geometry, mismatched identity or unordered times reject the arc.
    /// Out-of-domain and failed propagations never enter distance statistics.
    pub fn compare_arc(
        &self,
        operator_norad_id: u64,
        points: impl IntoIterator<Item = Position>,
    ) -> Result<Profile, Error> {
        if self.norad_id == 0 || self.norad_id != operator_norad_id {
            return Err(Error::Elements);
        }
        let orbit = Orbit::from_gp(self)?;
        let mut profile = Profile::default();
        let mut all = Accumulator::default();
        let mut bands: [Accumulator; 4] = Default::default();
        let mut previous = None;
        for Position {
            epoch_ms,
            position_km: p,
        } in points
        {
            if previous.is_some_and(|m| epoch_ms <= m) {
                return Err(Error::Time);
            }
            previous = Some(epoch_ms);
            let radius = p[0].hypot(p[1]).hypot(p[2]);
            if !radius.is_finite() || radius < 6378.135 {
                return Err(Error::Elements);
            }
            let t = DateTime::from_timestamp_millis(epoch_ms).ok_or(Error::Time)?;
            profile.input_samples += 1;
            let delta = t - self.epoch;
            if delta
                .num_nanoseconds()
                .is_none_or(|ns| ns.unsigned_abs() > 604_800_000_000_000)
            {
                profile.outside_time_domain += 1;
                continue;
            }
            let q = match orbit.at_utc(t, Frame::Eme2000) {
                Ok(s) => s.position_km,
                Err(Error::Decayed) => {
                    profile.decayed += 1;
                    continue;
                }
                Err(_) => {
                    profile.propagation_failed += 1;
                    continue;
                }
            };
            let d = (q[0] - p[0]).hypot(q[1] - p[1]).hypot(q[2] - p[2]);
            let i = match delta.num_nanoseconds().ok_or(Error::Time)? {
                ..0 => 0,
                0..21_600_000_000_000 => 1,
                21_600_000_000_000..86_400_000_000_000 => 2,
                _ => 3,
            };
            all.add(epoch_ms, d)?;
            bands[i].add(epoch_ms, d)?;
        }
        if profile.input_samples == 0 {
            return Err(Error::Time);
        }
        profile.all = all.finish();
        [
            profile.before_epoch,
            profile.zero_to_under_six_hours,
            profile.six_to_under_24_hours,
            profile.day_to_week,
        ] = bands.map(Accumulator::finish);
        Ok(profile)
    }
}

#[cfg(test)]
mod tests;
