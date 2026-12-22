//! Catalogue class labels and Kepler summaries used by the master catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MasterClass {
    Payload,
    PayloadFragmentation,
    PayloadMission,
    PayloadDebris,
    RocketBody,
    RocketFragmentation,
    RocketMission,
    RocketDebris,
    OtherMission,
    UnknownDebris,
    Unknown,
}
impl MasterClass {
    pub fn parse(raw: &str) -> Self {
        use MasterClass::*;
        let key = raw.trim().to_ascii_lowercase();
        match key.as_str() {
            "pay" | "payload" | "payloads" => Payload,
            "r/b" | "rocket body" | "rocket bodies" => RocketBody,
            "deb" | "debris" | "unknown debris" => UnknownDebris,
            "other mission related object" => OtherMission,
            _ => {
                for (word, payload, rocket) in [
                    ("fragmentation", PayloadFragmentation, RocketFragmentation),
                    ("mission", PayloadMission, RocketMission),
                    ("debris", PayloadDebris, RocketDebris),
                ] {
                    if key.contains(word) {
                        if key.contains("payload") {
                            return payload;
                        }
                        if key.contains("rocket") {
                            return rocket;
                        }
                    }
                }
                Unknown
            }
        }
    }
    pub fn label(self) -> &'static str {
        use MasterClass::*;
        match self {
            Payload => "Payload",
            PayloadFragmentation => "Payload Fragmentation Debris",
            PayloadMission => "Payload Mission Related Object",
            PayloadDebris => "Payload Debris",
            RocketBody => "Rocket Body",
            RocketFragmentation => "Rocket Fragmentation Debris",
            RocketMission => "Rocket Mission Related Object",
            RocketDebris => "Rocket Debris",
            OtherMission => "Other Mission Related Object",
            UnknownDebris => "Unknown Debris",
            Unknown => "Unknown",
        }
    }
}

/// A two-body estimate from mean motion, not a propagated position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrbitSummary {
    pub period_min: f64,
    pub semi_major_axis_km: f64,
    /// Semi-major axis minus the WGS84 equatorial radius.
    pub altitude_km: f64,
}
impl OrbitSummary {
    pub fn from_rev_per_day(motion: f64) -> Option<Self> {
        if !motion.is_finite() || motion <= 0. {
            return None;
        }
        let period_min = 1440. / motion;
        let semi_major_axis_km =
            (398_600.441_8 * (period_min * 60.).powi(2) / core::f64::consts::TAU.powi(2)).cbrt();
        (semi_major_axis_km.is_finite() && semi_major_axis_km > 0.).then_some(Self {
            period_min,
            semi_major_axis_km,
            altitude_km: semi_major_axis_km - 6378.137,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classes_and_motion() {
        use MasterClass::*;
        for class in [
            Payload,
            PayloadFragmentation,
            PayloadMission,
            PayloadDebris,
            RocketBody,
            RocketFragmentation,
            RocketMission,
            RocketDebris,
            OtherMission,
            UnknownDebris,
            Unknown,
        ] {
            assert_eq!(MasterClass::parse(class.label()), class);
        }
        for (label, class) in [
            ("PAY", Payload),
            (" R/B ", RocketBody),
            ("DEB", UnknownDebris),
            ("payloads", Payload),
            ("OBJECT", Unknown),
        ] {
            assert_eq!(MasterClass::parse(label), class);
        }
        for v in [0., -1., f64::INFINITY, f64::NAN, f64::MIN_POSITIVE] {
            assert!(OrbitSummary::from_rev_per_day(v).is_none())
        }
        let s = OrbitSummary::from_rev_per_day(15.).unwrap();
        assert_eq!(s.period_min, 96.);
        assert!((s.semi_major_axis_km - 6945.03334565).abs() < 1e-6);
    }
}
