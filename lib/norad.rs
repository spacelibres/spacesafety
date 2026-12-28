//! Conservative Space-Track name and orbit cross-check for missing identifiers.
use crate::{Result, State};

#[derive(Debug, Clone, Copy)]
pub struct Candidate<'a> {
    pub name: &'a str,
    pub norad_id: i64,
    pub decayed: bool,
    pub inclination_deg: Option<f64>,
    pub apogee_km: Option<f64>,
    pub perigee_km: Option<f64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Accepted,
    InvalidId,
    NameMismatch,
    Decayed,
    NoElements,
    InclinationMismatch,
    AltitudeMismatch,
}
impl Decision {
    pub fn label(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::InvalidId => "invalid-id",
            Self::NameMismatch => "name-mismatch",
            Self::Decayed => "decayed",
            Self::NoElements => "no-elements",
            Self::InclinationMismatch => "inclination-mismatch",
            Self::AltitudeMismatch => "altitude-mismatch",
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub struct Assessment {
    pub norad_id: i64,
    pub decision: Decision,
    pub inclination_delta_deg: Option<f64>,
    pub altitude_delta_km: Option<f64>,
}
#[derive(Debug)]
pub struct Resolution {
    pub inclination_deg: f64,
    pub mean_altitude_km: f64,
    pub candidates: Vec<Assessment>,
    /// Only a unique passing entry qualifies. Never guess between reused names.
    pub norad_id: Option<i64>,
}
/// Supply time-ordered EME2000 states in km and km/s. Both thresholds are inclusive.
/// Catalogue mean altitude and sampled mean radius are only an identity cross-check.
pub fn resolve<'a>(
    name: &str,
    states: impl IntoIterator<Item = State>,
    candidates: impl IntoIterator<Item = Candidate<'a>>,
) -> Result<Resolution> {
    if name.trim().is_empty() {
        return Err("empty object name".into());
    }
    let mut n = 0usize;
    let mut sum = 0.;
    let mut inclination = None;
    for s in states {
        let elements = s.orbital_elements()?;
        inclination.get_or_insert(elements.inclination_deg);
        sum += elements.altitude_km;
        n += 1;
    }
    let inc = inclination.ok_or("missing orbit")?;
    let alt = sum / n as f64;
    if !inc.is_finite() || !alt.is_finite() {
        return Err("invalid orbit".into());
    }
    let mut assessments = Vec::new();
    let mut passed = 0;
    let mut selected = None;
    for c in candidates {
        let mut a = Assessment {
            norad_id: c.norad_id,
            decision: Decision::NoElements,
            inclination_delta_deg: None,
            altitude_delta_km: None,
        };
        a.decision = if !(1..=9_007_199_254_740_991).contains(&c.norad_id) {
            Decision::InvalidId
        } else if !name.eq_ignore_ascii_case(c.name) {
            Decision::NameMismatch
        } else if c.decayed {
            Decision::Decayed
        } else if let (Some(i), Some(ap), Some(pe)) = (c.inclination_deg, c.apogee_km, c.perigee_km)
            && (0.0..=180.).contains(&i)
            && pe >= 0.
            && ap >= pe
            && ap.is_finite()
        {
            let di = (i - inc).abs();
            let dh = (ap * 0.5 + pe * 0.5 - alt).abs();
            a.inclination_delta_deg = Some(di);
            a.altitude_delta_km = Some(dh);
            if di > 1. {
                Decision::InclinationMismatch
            } else if dh > 15. {
                Decision::AltitudeMismatch
            } else {
                passed += 1;
                selected = Some(c.norad_id);
                Decision::Accepted
            }
        } else {
            Decision::NoElements
        };
        assessments.push(a);
    }
    Ok(Resolution {
        inclination_deg: inc,
        mean_altitude_km: alt,
        candidates: assessments,
        norad_id: selected.filter(|_| passed == 1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_boundaries_and_reused_names() -> Result<()> {
        let s = State {
            r: [6878.137, 0., 0.],
            v: [0., 0., 7.5],
        };
        let c = Candidate {
            name: "Demo",
            norad_id: 5,
            decayed: false,
            inclination_deg: Some(91.),
            apogee_km: Some(520.),
            perigee_km: Some(510.),
        };
        let r = resolve(
            "DEMO",
            [s],
            [
                c,
                Candidate {
                    name: "Demo 2",
                    ..c
                },
                Candidate { decayed: true, ..c },
                Candidate {
                    inclination_deg: Some(91.001),
                    ..c
                },
                Candidate {
                    apogee_km: Some(520.01),
                    ..c
                },
                Candidate {
                    perigee_km: None,
                    ..c
                },
                Candidate { norad_id: 0, ..c },
            ],
        )?;
        assert_eq!(r.norad_id, Some(5));
        use Decision::*;
        assert_eq!(
            r.candidates.iter().map(|a| a.decision).collect::<Vec<_>>(),
            [
                Accepted,
                NameMismatch,
                Decayed,
                InclinationMismatch,
                AltitudeMismatch,
                NoElements,
                InvalidId
            ]
        );
        assert_eq!(
            resolve(
                "Demo",
                [s],
                [
                    c,
                    Candidate {
                        norad_id: 6,
                        inclination_deg: Some(90.),
                        ..c
                    }
                ]
            )?
            .norad_id,
            None
        );
        assert!(resolve("Demo", [], [c]).is_err());
        let t = State {
            r: [6918.137, 0., 0.],
            ..s
        };
        assert_eq!(resolve("Demo", [s, t], [c])?.mean_altitude_km, 520.);
        Ok(())
    }
}
