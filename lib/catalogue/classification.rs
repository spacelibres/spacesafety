use super::{Heights, ObjectClass, Regime, family};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Discos,
    SpaceTrack,
    CelesTrak,
}
impl Source {
    pub fn code(self) -> &'static str {
        match self {
            Self::Discos => "discos",
            Self::SpaceTrack => "spacetrack",
            Self::CelesTrak => "celestrak",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegimeBasis {
    Computed,
    Stated,
    Unknown,
}
impl RegimeBasis {
    pub fn code(self) -> &'static str {
        match self {
            Self::Computed => "computed",
            Self::Stated => "stated",
            Self::Unknown => "unknown",
        }
    }
}

/// Inputs for one catalogue number. Only pass paired Earth-centred heights.
#[derive(Debug, Default, Clone, Copy)]
pub struct Evidence<'a> {
    pub name: &'a str,
    pub heights: Option<Heights>,
    pub stated_orbit: &'a str,
    pub purpose: &'a str,
    pub discos: &'a str,
    pub space_track: &'a str,
    pub celestrak: &'a str,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Classification {
    pub regime: Regime,
    pub basis: RegimeBasis,
    pub object_class: ObjectClass,
    pub detail: Option<&'static str>,
    pub source: Option<Source>,
    pub constellation: Option<&'static str>,
    /// Name-family association only. Does not establish current ownership.
    pub operator: Option<&'static str>,
    pub purpose_group: Option<&'static str>,
}
impl Evidence<'_> {
    pub fn classify(self) -> Classification {
        let (regime, basis) = self.orbit();
        let constellation = family(self.name);
        let mut result = Classification {
            regime,
            basis,
            object_class: ObjectClass::Unknown,
            detail: None,
            source: None,
            constellation,
            operator: constellation.and_then(operator),
            purpose_group: purpose(self.purpose),
        };
        for (source, raw) in [
            (Source::Discos, self.discos),
            (Source::SpaceTrack, self.space_track),
            (Source::CelesTrak, self.celestrak),
        ] {
            if raw.is_empty() {
                continue;
            }
            let key = raw
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_ascii_uppercase();
            let detail = match key.as_str() {
                "PAYLOAD FRAGMENTATION DEBRIS" => Some("PAYLOAD FRAGMENT"),
                "ROCKET FRAGMENTATION DEBRIS" => Some("ROCKET FRAGMENT"),
                "PAYLOAD DEBRIS" => Some("PAYLOAD DEBRIS"),
                "ROCKET DEBRIS" => Some("ROCKET DEBRIS"),
                "PAYLOAD MISSION RELATED OBJECT" => Some("PAYLOAD MISSION RELATED"),
                "ROCKET MISSION RELATED OBJECT" => Some("ROCKET MISSION RELATED"),
                _ => None,
            };
            let class = if detail.is_some() {
                ObjectClass::Debris
            } else {
                ObjectClass::from_catalogue(&key)
            };
            if class != ObjectClass::Unknown && (result.source.is_none() || detail.is_some()) {
                result.object_class = class;
                result.detail = detail;
                result.source = Some(source);
                if detail.is_some() {
                    break;
                }
            }
        }
        result
    }
    fn orbit(self) -> (Regime, RegimeBasis) {
        if let Some(h) = self.heights
            && h.regime() != Regime::Unknown
        {
            return (h.regime(), RegimeBasis::Computed);
        }
        let label = self.stated_orbit.trim().to_ascii_uppercase();
        for (key, band) in [
            ("GEO", Regime::Geo),
            ("MEO", Regime::Meo),
            ("HEO", Regime::Heo),
            ("LEO", Regime::Leo),
            ("GTO", Regime::Heo),
        ] {
            if label.contains(key) {
                return (band, RegimeBasis::Stated);
            }
        }
        (Regime::Unknown, RegimeBasis::Unknown)
    }
}
fn operator(fleet: &str) -> Option<&'static str> {
    Some(match fleet {
        "Starlink" => "SpaceX",
        "OneWeb" => "Eutelsat OneWeb",
        "Iridium" => "Iridium",
        "Globalstar" => "Globalstar",
        "Planet" => "Planet Labs",
        "Spire" => "Spire Global",
        "ICEYE" => "ICEYE",
        "HawkEye 360" => "HawkEye 360",
        "BlackSky" => "BlackSky",
        "Galileo" => "EU/EUSPA",
        "GLONASS" | "Cosmos" | "Molniya" => "Roscosmos",
        "BeiDou" | "Yaogan" | "Gaofen" | "Tianhui" => "CNSA",
        "GPS" => "US Space Force",
        "Copernicus Sentinel" => "ESA/EU",
        "Landsat" => "NASA/USGS",
        "NOAA" => "NOAA",
        "Meteosat" => "EUMETSAT",
        "Guowang" => "China SatNet",
        "Qianfan" => "SpaceSail",
        "TDRS" => "NASA",
        "Tiangong" => "CMSA",
        "ISS" => "International",
        _ => return None,
    })
}
fn purpose(value: &str) -> Option<&'static str> {
    if value.is_empty() {
        return None;
    }
    let value = value.to_ascii_lowercase();
    const GROUPS: &[(&str, &[&str])] = &[
        (
            "communication",
            &["communicat", "internet", "data relay", "broadband"],
        ),
        ("navigation", &["navigat", "positioning"]),
        (
            "earth-observation",
            &[
                "earth observation",
                "remote sensing",
                "imagery",
                "imaging",
                "optical",
                "radar",
            ],
        ),
        ("meteorology", &["meteorolog", "weather", "climate"]),
        (
            "science",
            &["science", "research", "astronomy", "astrophysics", "solar"],
        ),
        (
            "military",
            &[
                "military",
                "reconnaissance",
                "early warning",
                "elint",
                "sigint",
            ],
        ),
        ("technology", &["technology", "demonstrat", "test"]),
    ];
    GROUPS
        .iter()
        .find_map(|(group, keys)| keys.iter().any(|k| value.contains(k)).then_some(*group))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_and_basis() {
        let mut e = Evidence {
            name: "ONEWEB-1",
            discos: "Rocket  fragmentation debris",
            space_track: "Payload",
            purpose: "Earth observation",
            stated_orbit: "LLEO/S",
            ..Evidence::default()
        };
        let c = e.classify();
        assert_eq!((c.regime, c.basis), (Regime::Leo, RegimeBasis::Stated));
        assert_eq!(
            (c.object_class, c.detail, c.source),
            (
                ObjectClass::Debris,
                Some("ROCKET FRAGMENT"),
                Some(Source::Discos)
            )
        );
        assert_eq!(
            (c.operator, c.purpose_group),
            (Some("Eutelsat OneWeb"), Some("earth-observation"))
        );
        e.heights = Some(Heights {
            perigee_km: 400.,
            apogee_km: 2000.,
        });
        e.discos = "Other Mission Related Object";
        let c = e.classify();
        assert_eq!((c.regime, c.basis), (Regime::Heo, RegimeBasis::Computed));
        assert_eq!(c.source, Some(Source::SpaceTrack));
        assert_eq!(
            Evidence {
                stated_orbit: "GTO",
                ..Default::default()
            }
            .classify()
            .regime,
            Regime::Heo
        );
        assert_eq!(Evidence::default().classify().source, None);
    }
}
