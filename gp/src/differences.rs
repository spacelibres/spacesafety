//! Same-object, same-epoch diagnostics. No source ranking or accuracy estimate.
use super::{EpochComparison, Error, Frame, MeanElements, Orbit};

impl MeanElements {
    /// Compare stored parameter values exactly, without assuming a rounding convention.
    pub fn differing_parameters(&self, other: &Self) -> Result<Vec<&'static str>, Error> {
        match self.compare_epoch(other)? {
            EpochComparison::Identical => return Ok(vec![]),
            EpochComparison::Conflict => {}
            _ => return Err(Error::Time),
        }
        let mut fields = Vec::new();
        macro_rules! check {
            ($($field:ident),*)=>{$(if self.$field!=other.$field{fields.push(stringify!($field));})*}
        }
        check!(
            ephemeris_type,
            inclination_deg,
            raan_deg,
            eccentricity,
            arg_perigee_deg,
            mean_anomaly_deg,
            mean_motion_rev_per_day,
            bstar
        );
        Ok(fields)
    }

    /// TEME position separation in metres at a common offset from a shared epoch.
    /// This is model disagreement, not distance to an observation or another object.
    pub fn separation_m(&self, other: &Self, offset_ms: i64) -> Result<f64, Error> {
        if self.norad_id == 0 || self.norad_id != other.norad_id {
            return Err(Error::Elements);
        }
        if self.epoch != other.epoch {
            return Err(Error::Time);
        }
        let position = |e: &Self| -> Result<[f64; 3], Error> {
            Ok(Orbit::from_gp(e)?.at(offset_ms, Frame::Teme)?.position_km)
        };
        let a = position(self)?;
        let b = position(other)?;
        let distance = a
            .into_iter()
            .zip(b)
            .fold(0.0_f64, |d, (x, y)| d.hypot(x - y))
            * 1000.;
        if !distance.is_finite() {
            return Err(Error::Propagation);
        }
        Ok(distance)
    }
}

#[test]
fn exact_epoch_and_parameters() {
    let a = MeanElements {
        norad_id: 42,
        epoch: "2026-01-02T00:00:00.123000001Z".parse().unwrap(),
        mean_motion_rev_per_day: 15.5,
        eccentricity: 0.001,
        raan_deg: 30.,
        inclination_deg: 51.6,
        mean_anomaly_deg: 50.,
        arg_perigee_deg: 40.,
        bstar: 0.0001,
        ephemeris_type: 0,
    };
    assert_eq!(a.separation_m(&a, 0), Ok(0.));
    assert!(a.differing_parameters(&a).unwrap().is_empty());
    let mut b = a;
    b.bstar = 0.00010001;
    b.inclination_deg += 0.01;
    assert_eq!(
        a.differing_parameters(&b).unwrap(),
        ["inclination_deg", "bstar"]
    );
    assert!(a.separation_m(&b, 0).unwrap() > 0.);
    assert_eq!(a.separation_m(&b, 86400000), b.separation_m(&a, 86400000));
    assert_eq!(a.separation_m(&b, 604800001), Err(Error::Time));
    b.epoch += super::chrono::Duration::nanoseconds(1);
    assert_eq!(a.differing_parameters(&b), Err(Error::Time));
    assert_eq!(a.separation_m(&b, 0), Err(Error::Time));
    b.norad_id = 43;
    assert_eq!(a.separation_m(&b, 0), Err(Error::Elements));
}
