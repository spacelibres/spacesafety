//! Descriptive catalogue groups. Never substitute these for a propagated orbit.
mod classification;
mod fields;
pub mod fusion;
pub use fields::{CATALOGUE_FIELDS, CatalogueField};
mod master;
pub use master::{MasterClass, OrbitSummary};
mod reference;
mod satcat;
pub use classification::{Classification, Evidence, RegimeBasis, Source};
pub use reference::{ReferenceCandidate, select_reference, source_rank};
pub use satcat::{LeoStatus, SatcatEntry};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Regime {
    Leo,
    Meo,
    Geo,
    Heo,
    Unknown,
}

/// Earth-centred catalogue heights above the surface, in km.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heights {
    pub perigee_km: f64,
    pub apogee_km: f64,
}
impl Heights {
    /// Legacy display bands. GEO is a high-perigee bucket, not proof of synchrony.
    /// HEO here means the altitude interval crosses the LEO boundary.
    pub fn regime(self) -> Regime {
        let (p, a) = (self.perigee_km, self.apogee_km);
        if !p.is_finite() || !a.is_finite() || p < 0. || a < p || a == 0. {
            Regime::Unknown
        } else if a < 2000. {
            Regime::Leo
        } else if p < 2000. {
            Regime::Heo
        } else if p <= 35000. {
            Regime::Meo
        } else {
            Regime::Geo
        }
    }
}
impl Regime {
    pub fn code(self) -> &'static str {
        match self {
            Self::Leo => "LEO",
            Self::Meo => "MEO",
            Self::Geo => "GEO",
            Self::Heo => "HEO",
            Self::Unknown => "UNKNOWN",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectClass {
    Payload,
    RocketBody,
    Debris,
    Unknown,
}
impl ObjectClass {
    pub fn from_catalogue(kind: &str) -> Self {
        match kind.trim() {
            "PAY" | "PAYLOAD" => Self::Payload,
            "R/B" | "ROCKET BODY" => Self::RocketBody,
            "DEB" | "DEBRIS" => Self::Debris,
            _ => Self::Unknown,
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Self::Payload => "PAYLOAD",
            Self::RocketBody => "ROCKET BODY",
            Self::Debris => "DEBRIS",
            Self::Unknown => "UNKNOWN",
        }
    }
}

/// Recognize a name family, including fragments. This does not imply ownership,
/// operational status, purpose or membership in an active constellation.
pub fn family(name: &str) -> Option<&'static str> {
    let name = name.trim_start().to_ascii_uppercase();
    let prefix = name
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .next()?;
    let numbered = |key: &str| {
        name.strip_prefix(key).is_some_and(|s| {
            s.trim_start_matches('-')
                .starts_with(|c: char| c.is_ascii_digit())
        })
    };
    Some(match prefix {
        "STARLINK" => "Starlink",
        "ONEWEB" => "OneWeb",
        "IRIDIUM" => "Iridium",
        "GLOBALSTAR" => "Globalstar",
        "PLANET" | "FLOCK" | "SKYSAT" | "DOVE" | "PELICAN" => "Planet",
        "SPIRE" | "LEMUR" => "Spire",
        "ICEYE" => "ICEYE",
        "HAWK" | "HAWKEYE" => "HawkEye 360",
        "BLACKSKY" => "BlackSky",
        "GALILEO" => "Galileo",
        "GLONASS" => "GLONASS",
        "BEIDOU" => "BeiDou",
        "GPS" => "GPS",
        "SENTINEL" => "Copernicus Sentinel",
        "LANDSAT" => "Landsat",
        "NOAA" | "GOES" | "JPSS" => "NOAA",
        "METEOSAT" => "Meteosat",
        "SATNET" | "WHJSW" => "Guowang",
        "QIANFAN" => "Qianfan",
        "YAOGAN" => "Yaogan",
        "TIANHUI" => "Tianhui",
        "GAOFEN" => "Gaofen",
        "COSMOS" | "KOSMOS" => "Cosmos",
        "TDRS" => "TDRS",
        "MOLNIYA" => "Molniya",
        "TIANGONG" | "CSS" | "TIANHE" | "WENTIAN" | "MENGTIAN" => "Tiangong",
        "ISS" | "ZARYA" => "ISS",
        _ if numbered("BD") => "BeiDou",
        _ if numbered("GF") => "Gaofen",
        _ if numbered("YG") => "Yaogan",
        _ if numbered("SENTINEL") => "Copernicus Sentinel",
        _ if name.starts_with("NAVSTAR") => "GPS",
        _ if name.starts_with("HULIANWANG") || name.starts_with("GUOWANG") => "Guowang",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries() {
        for (p, a, expected) in [
            (300., 1999.99, "LEO"),
            (500., 2000., "HEO"),
            (2000., 2000., "MEO"),
            (35000., 35786., "MEO"),
            (35001., 36000., "GEO"),
            (300., 200., "UNKNOWN"),
            (-1., 500., "UNKNOWN"),
            (0., 0., "UNKNOWN"),
            (0., f64::NAN, "UNKNOWN"),
            (200., f64::INFINITY, "UNKNOWN"),
        ] {
            assert_eq!(
                Heights {
                    perigee_km: p,
                    apogee_km: a
                }
                .regime()
                .code(),
                expected
            );
        }
    }
    #[test]
    fn labels() {
        assert_eq!(family(" Starlink-9 DEB"), Some("Starlink"));
        assert_eq!(family("STARLINKED"), None);
        assert_eq!(family("ISSUE"), None);
        assert_eq!(family("ONEWEB-0123"), Some("OneWeb"));
        assert_eq!(family("BD3"), Some("BeiDou"));
        assert_eq!(ObjectClass::from_catalogue("R/B"), ObjectClass::RocketBody);
    }
}
