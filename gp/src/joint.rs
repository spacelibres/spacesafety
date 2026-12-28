//! Compare two fitted element sets of the same object at one physical instant.
use super::{
    Error, Frame, MeanElements, Orbit,
    chrono::{DateTime, Utc},
};

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct JointComparison {
    pub norad_id: u64,
    pub first_epoch: DateTime<Utc>,
    pub second_epoch: DateTime<Utc>,
    /// Newer of the two original epochs. Never rounded to a millisecond.
    pub joint_epoch: DateTime<Utc>,
    /// Second minus first, at full element-set precision.
    pub epoch_offset_ns: i64,
    pub first_position_km: [f64; 3],
    pub second_position_km: [f64; 3],
    pub delta_position_m: [f64; 3],
    pub separation_m: f64,
    pub delta_inclination_deg: f64,
    pub delta_mean_motion_rev_per_day: f64,
    /// Separation divided by speed at the newer epoch (first input breaks ties).
    /// A length expressed in equivalent travel time, not an orbital phase angle.
    pub equivalent_seconds: Option<f64>,
    /// Separation scaled by the element epoch gap, available only from six hours.
    /// This is not a measured velocity or a trajectory error against truth.
    pub separation_km_per_day: Option<f64>,
}

impl MeanElements {
    /// Both input sets and all returned positions refer to the same object.
    /// Positions are EME2000. The signed differences use second minus first.
    pub fn compare_joint(&self, other: &Self) -> Result<JointComparison, Error> {
        if self.norad_id == 0 || self.norad_id != other.norad_id {
            return Err(Error::Elements);
        }
        let t = self.epoch.max(other.epoch);
        let a = Orbit::from_gp(self)?.at_utc(t, Frame::Eme2000)?;
        let b = Orbit::from_gp(other)?.at_utc(t, Frame::Eme2000)?;
        let offset = (other.epoch - self.epoch)
            .num_nanoseconds()
            .ok_or(Error::Time)?;
        let delta = std::array::from_fn(|i| 1000. * (b.position_km[i] - a.position_km[i]));
        let length = |v: [f64; 3]| v[0].hypot(v[1]).hypot(v[2]);
        let separation_m = length(delta);
        let speed = length(if offset > 0 {
            b.velocity_km_s
        } else {
            a.velocity_km_s
        });
        let gap = offset.unsigned_abs();
        let equivalent_seconds = (speed > 0.).then(|| separation_m / 1000. / speed);
        let separation_km_per_day = (gap >= 21_600_000_000_000)
            .then(|| separation_m / 1000. * 86_400_000_000_000. / gap as f64);
        if !separation_m.is_finite()
            || !speed.is_finite()
            || equivalent_seconds.is_some_and(|v| !v.is_finite())
            || separation_km_per_day.is_some_and(|v| !v.is_finite())
        {
            return Err(Error::Propagation);
        }
        Ok(JointComparison {
            norad_id: self.norad_id,
            first_epoch: self.epoch,
            second_epoch: other.epoch,
            joint_epoch: t,
            epoch_offset_ns: offset,
            first_position_km: a.position_km,
            second_position_km: b.position_km,
            delta_position_m: delta,
            separation_m,
            delta_inclination_deg: other.inclination_deg - self.inclination_deg,
            delta_mean_motion_rev_per_day: other.mean_motion_rev_per_day
                - self.mean_motion_rev_per_day,
            equivalent_seconds,
            separation_km_per_day,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrono::Duration;
    fn gp() -> MeanElements {
        MeanElements {
            norad_id: 42,
            epoch: "2026-02-01T23:59:59.999999999Z".parse().unwrap(),
            mean_motion_rev_per_day: 15.4,
            eccentricity: 0.0005,
            raan_deg: 33.,
            inclination_deg: 52.,
            mean_anomaly_deg: 29.,
            arg_perigee_deg: 88.,
            bstar: 0.0001,
            ephemeris_type: 0,
        }
    }
    #[test]
    fn equal_epochs_and_direction() {
        let a = gp();
        let mut b = a;
        assert_eq!(a.compare_joint(&b).unwrap().separation_m, 0.);
        b.mean_anomaly_deg += 0.5;
        b.inclination_deg += 1.;
        let x = a.compare_joint(&b).unwrap();
        assert!((x.separation_m - a.separation_m(&b, 0).unwrap()).abs() < 1e-6);
        assert_eq!(x.delta_inclination_deg, 1.);
        assert!(x.separation_m > 1000.);
        assert_eq!(x.separation_km_per_day, None);
        b.epoch += Duration::nanoseconds(1);
        let (x, y) = (a.compare_joint(&b).unwrap(), b.compare_joint(&a).unwrap());
        assert_eq!(x.epoch_offset_ns, 1);
        assert_eq!(y.epoch_offset_ns, -1);
        assert_eq!(x.joint_epoch, b.epoch);
        assert_eq!(x.joint_epoch, y.joint_epoch);
        assert_eq!(x.delta_position_m, y.delta_position_m.map(|u| -u));
        assert_eq!(x.separation_m, y.separation_m);
        assert_eq!(x.equivalent_seconds, y.equivalent_seconds);
        assert_eq!(
            x.second_position_km,
            Orbit::from_gp(&b)
                .unwrap()
                .at(0, Frame::Eme2000)
                .unwrap()
                .position_km
        );
    }
    #[test]
    fn rate_domain_and_identity() {
        let a = gp();
        let mut b = a;
        b.epoch += Duration::hours(6) - Duration::nanoseconds(1);
        assert!(a.compare_joint(&b).unwrap().separation_km_per_day.is_none());
        b.epoch += Duration::nanoseconds(1);
        let x = a.compare_joint(&b).unwrap();
        assert!((x.separation_km_per_day.unwrap() - x.separation_m / 250.).abs() < 1e-9);
        b.epoch = a.epoch + Duration::days(7);
        assert!(a.compare_joint(&b).is_ok());
        b.epoch += Duration::nanoseconds(1);
        assert_eq!(a.compare_joint(&b), Err(Error::Time));
        b.norad_id += 1;
        assert_eq!(a.compare_joint(&b), Err(Error::Elements));
        b = a;
        b.eccentricity = 1.;
        assert_eq!(a.compare_joint(&b), Err(Error::Elements));
    }
}
