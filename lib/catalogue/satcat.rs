//! Public SATCAT membership. A catalogue entry is not a propagated state.
use super::{Classification, Evidence, Heights, Regime};

/// Fields from one CelesTrak SATCAT record, with both heights in kilometres.
/// Empty center and orbit type mean missing evidence. A blank decay date
/// means no reported decay in this snapshot, not proof of operation.
#[derive(Debug, Default, Clone, Copy)]
pub struct SatcatEntry<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    pub center: &'a str,
    pub orbit_type: &'a str,
    pub decay_date: &'a str,
    pub heights: Option<Heights>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeoStatus {
    Included,
    DecayReported,
    OtherCenter,
    OtherTrajectory,
    MissingCenter,
    MissingTrajectory,
    MissingHeights,
    InvalidHeights,
    OutsideLeo,
}
impl LeoStatus {
    pub fn code(self) -> &'static str {
        match self {
            Self::Included => "included",
            Self::DecayReported => "decay_reported",
            Self::OtherCenter => "other_center",
            Self::OtherTrajectory => "other_trajectory",
            Self::MissingCenter => "missing_center",
            Self::MissingTrajectory => "missing_trajectory",
            Self::MissingHeights => "missing_heights",
            Self::InvalidHeights => "invalid_heights",
            Self::OutsideLeo => "outside_leo",
        }
    }
}

impl SatcatEntry<'_> {
    /// A historical height band is independent of the current inclusion decision.
    pub fn classify(self) -> Classification {
        Evidence {
            name: self.name,
            celestrak: self.kind,
            heights: if self.center.trim() == "EA" {
                self.heights
            } else {
                None
            },
            ..Evidence::default()
        }
        .classify()
    }
    pub fn leo_status(self) -> LeoStatus {
        if !self.decay_date.trim().is_empty() {
            return LeoStatus::DecayReported;
        }
        match self.center.trim() {
            "" => return LeoStatus::MissingCenter,
            "EA" => {}
            _ => return LeoStatus::OtherCenter,
        }
        match self.orbit_type.trim() {
            "" => return LeoStatus::MissingTrajectory,
            "ORB" => {}
            _ => return LeoStatus::OtherTrajectory,
        }
        match self.heights.map(Heights::regime) {
            None => LeoStatus::MissingHeights,
            Some(Regime::Unknown) => LeoStatus::InvalidHeights,
            Some(Regime::Leo) => LeoStatus::Included,
            _ => LeoStatus::OutsideLeo,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn historical_band_does_not_establish_eligibility() {
        let e = SatcatEntry {
            center: "EA",
            orbit_type: "ORB",
            heights: Some(Heights {
                perigee_km: 300.,
                apogee_km: 1999.,
            }),
            ..Default::default()
        };
        for (v, status) in [
            (e, LeoStatus::Included),
            (SatcatEntry { center: "", ..e }, LeoStatus::MissingCenter),
            (SatcatEntry { center: "MO", ..e }, LeoStatus::OtherCenter),
            (
                SatcatEntry {
                    orbit_type: "",
                    ..e
                },
                LeoStatus::MissingTrajectory,
            ),
            (
                SatcatEntry {
                    orbit_type: "ESC",
                    ..e
                },
                LeoStatus::OtherTrajectory,
            ),
            (
                SatcatEntry { heights: None, ..e },
                LeoStatus::MissingHeights,
            ),
            (
                SatcatEntry {
                    heights: Some(Heights {
                        perigee_km: 300.,
                        apogee_km: 200.,
                    }),
                    ..e
                },
                LeoStatus::InvalidHeights,
            ),
            (
                SatcatEntry {
                    heights: Some(Heights {
                        perigee_km: 300.,
                        apogee_km: 2000.,
                    }),
                    ..e
                },
                LeoStatus::OutsideLeo,
            ),
            (
                SatcatEntry {
                    decay_date: "2020-01-01",
                    ..e
                },
                LeoStatus::DecayReported,
            ),
        ] {
            assert_eq!(v.leo_status(), status);
        }
        assert_eq!(
            SatcatEntry {
                decay_date: "2020-01-01",
                ..e
            }
            .classify()
            .regime,
            Regime::Leo
        );
        assert_eq!(
            SatcatEntry { center: "MO", ..e }.classify().regime,
            Regime::Unknown
        );
    }
}
