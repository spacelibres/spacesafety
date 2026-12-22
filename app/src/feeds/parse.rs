use super::{MAX_POINTS, Result, Sample, nearest};
use crate::{
    covariance::{self, Position, PositionFrame},
    itc, number,
    propagation::State,
    utc::timestamp,
};

fn state(ms: i64, mut fields: std::str::SplitAsciiWhitespace<'_>) -> Result<Sample> {
    let mut next = || number(fields.next().ok_or("missing state component")?);
    let state = State {
        r: [next()?, next()?, next()?],
        v: [next()?, next()?, next()?],
    }
    .validate()?;
    if fields.next().is_some() {
        return Err("unexpected state column".into());
    }
    Ok(Sample {
        epoch_ms: ms,
        state,
        position_covariance_km2: None,
    })
}

fn ordinal(label: &str) -> Result<i64> {
    let (digits, frac) = label.split_once('.').unwrap_or((label, ""));
    if !matches!(digits.len(), 11 | 13)
        || !digits.bytes().all(|v| v.is_ascii_digit())
        || frac.len() > 9
        || label.ends_with('.')
        || !frac.bytes().all(|v| v.is_ascii_digit())
    {
        return Err("invalid ordinal epoch".into());
    }
    let prefix = if digits.len() == 13 {
        ""
    } else if &digits[..2] >= "50" {
        "19"
    } else {
        "20"
    };
    let padded = format!("{frac:0<3}");
    let ms = itc::epoch(&format!("{prefix}{digits}.{}", &padded[..3]))?;
    Ok(ms + i64::from(frac.as_bytes().get(3).is_some_and(|v| *v >= b'5')))
}

pub(super) fn basis(value: &str) -> Result<PositionFrame> {
    match value {
        "EME2000" | "J2000" | "GCRF" => Ok(PositionFrame::Eme2000),
        "RTN" | "RSW" | "UVW" => Ok(PositionFrame::Rtn),
        _ => Err("unsupported covariance frame".into()),
    }
}
fn matrix(v: &[f64]) -> Result<Position> {
    if v.len() != 21 {
        return Err("expected 21 covariance values".into());
    }
    Ok([[v[0], v[1], v[3]], [v[1], v[2], v[4]], [v[3], v[4], v[5]]])
}
// Screening retains only the position block. File export may collect the source LTM.
type Capture<'a> = dyn FnMut(i64, &str, &[f64]) -> Result<()> + 'a;

fn flush(
    samples: &mut [Sample],
    cov: &mut Vec<f64>,
    frame: &str,
    upload: bool,
    capture: &mut Capture<'_>,
) -> Result<()> {
    if !cov.is_empty() {
        let s = samples.last_mut().ok_or("covariance without state")?;
        let p = matrix(cov)?;
        if upload && (0..3).any(|i| p[i][i] <= 0.) {
            return Err("non-positive position variance".into());
        }
        s.position_covariance_km2 = covariance::position(s.state, basis(frame)?, p);
        capture(s.epoch_ms, frame, cov)?;
        cov.clear();
    }
    Ok(())
}
fn legacy(format: &str, raw: &str, upload: bool, capture: &mut Capture<'_>) -> Result<Vec<Sample>> {
    let mut out = vec![];
    let mut frame = "";
    let mut banner = false;
    let mut cov = vec![];
    for (i, line) in raw.lines().enumerate() {
        let mut parts = line.split_ascii_whitespace();
        let Some(label) = parts.next() else { continue };
        if out.is_empty() && i < 40 {
            let upper = line.to_ascii_uppercase();
            // A legacy UTC banner can name the Cartesian frame explicitly.
            // Never silently interpret an unknown frame as EME2000.
            if format == "utc"
                && label.eq_ignore_ascii_case("UTC")
                && parts
                    .clone()
                    .next()
                    .is_some_and(|s| !s.eq_ignore_ascii_case("EME2000"))
            {
                return Err("unsupported UTC trajectory frame".into());
            }
            if upper
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| {
                    word.starts_with("ITRF")
                        || matches!(
                            word,
                            "ECEF" | "TEME" | "TDR" | "IGS" | "TAI" | "GPS" | "METERS" | "METRES"
                        )
                })
            {
                return Err("unsupported legacy frame, time or units".into());
            }
        }
        if format == "itc" && frame.is_empty() {
            if i >= 8 {
                return Err("missing ITC covariance frame".into());
            }
            if basis(line.trim()).is_ok() {
                frame = line.trim()
            }
            continue;
        }
        let digits = label.split('.').next().unwrap();
        let is_data = if format == "utc" {
            label.contains('/') && label.len() == 10 && label.as_bytes()[4] == b'/'
        } else {
            matches!(digits.len(), 11 | 13) && digits.bytes().all(|b| b.is_ascii_digit())
        };
        if !is_data {
            if format == "itc" {
                for token in line.split_ascii_whitespace() {
                    if cov.len() >= 21 {
                        return Err("excess ITC covariance".into());
                    }
                    cov.push(number(token)?);
                }
            } else if out.is_empty() && i < if format == "utc" { 21 } else { 40 } {
                let lower = line.to_ascii_lowercase();
                banner |= lower.contains("jspoc") && lower.contains("ephemeris report");
            } else {
                return Err("invalid trajectory row".into());
            }
            continue;
        }
        flush(&mut out, &mut cov, frame, upload, capture)?;
        if out.len() >= MAX_POINTS {
            return Err("too many states".into());
        }
        let ms = if format == "utc" {
            let time = parts.next().ok_or("missing UTC time")?;
            timestamp(&format!("{}T{time}", label.replace('/', "-")))?.1
        } else {
            ordinal(label)?
        };
        out.push(state(ms, parts)?);
    }
    if format == "jspoc" && !banner {
        return Err("missing JSpOC banner".into());
    }
    flush(&mut out, &mut cov, frame, upload, capture)?;
    Ok(out)
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Section {
    Header,
    Meta,
    Trajectory,
    Covariance,
    Maneuver,
    OemCov,
}
pub(super) fn terrestrial(frame: &str) -> bool {
    matches!(
        frame,
        "ITRS"
            | "ECEF"
            | "ITRF"
            | "ITRF93"
            | "ITRF97"
            | "ITRF2000"
            | "ITRF2005"
            | "ITRF2008"
            | "ITRF2014"
            | "ITRF2020"
    )
}
fn kvn(
    db: &rusqlite::Connection,
    ocm: bool,
    raw: &str,
    capture: &mut Capture<'_>,
) -> Result<(Vec<Sample>, bool)> {
    use Section::*;
    let mut section = Header;
    let mut states = vec![];
    let mut cov = vec![];
    let mut frame = None;
    let mut cov_frame = None;
    let mut version = false;
    let mut utc = false;
    let mut cartesian = false;
    let mut lower = false;
    for line in raw.lines().map(str::trim) {
        if line.is_empty() || line.starts_with("COMMENT") {
            continue;
        }
        match (section, line) {
            (Header, "META_START") => {
                section = Meta;
                continue;
            }
            (Meta, "META_STOP") => {
                section = Header;
                continue;
            }
            (Header, "TRAJ_START") if ocm => {
                section = Trajectory;
                continue;
            }
            (Header, "COV_START") if ocm => {
                section = Covariance;
                continue;
            }
            (Header, "MAN_START") if ocm => {
                section = Maneuver;
                continue;
            }
            (Header, "COVARIANCE_START") if !ocm => {
                section = OemCov;
                continue;
            }
            (Trajectory, "TRAJ_STOP")
            | (Covariance, "COV_STOP")
            | (Maneuver, "MAN_STOP")
            | (OemCov, "COVARIANCE_STOP") => {
                section = Header;
                continue;
            }
            _ => {}
        }
        if matches!(section, Maneuver | OemCov) {
            continue;
        }
        if let Some((key, val)) = line.split_once('=') {
            let v = val.trim();
            match key.trim() {
                "CCSDS_OCM_VERS" | "CCSDS_OEM_VERS" => {
                    if version
                        || key.trim()
                            != if ocm {
                                "CCSDS_OCM_VERS"
                            } else {
                                "CCSDS_OEM_VERS"
                            }
                    {
                        return Err("wrong CCSDS header".into());
                    }
                    version = true;
                }
                "TIME_SYSTEM" if v == "UTC" => utc = true,
                "CENTER_NAME" if v.eq_ignore_ascii_case("EARTH") => {}
                "TIME_SYSTEM" | "CENTER_NAME" => return Err("expected Earth and UTC".into()),
                "TRAJ_REF_FRAME" | "REF_FRAME" => {
                    if (key.trim() == "TRAJ_REF_FRAME") != ocm {
                        return Err("inconsistent state frame keyword".into());
                    }
                    if !(matches!(v, "EME2000" | "J2000" | "GCRF") || terrestrial(v))
                        || frame.replace(v).is_some()
                    {
                        return Err("unsupported or multiple state frames".into());
                    }
                }
                "COV_REF_FRAME" => {
                    if !terrestrial(v) {
                        basis(v)?;
                    }
                    if cov_frame.replace(v).is_some() {
                        return Err("multiple covariance frames".into());
                    }
                }
                "TRAJ_TYPE" if v == "CARTPV" => cartesian = true,
                "COV_TYPE" if v == "CARTPV" => {}
                "COV_ORDERING" if v == "LTM" => lower = true,
                "TRAJ_TYPE" | "COV_TYPE" | "COV_ORDERING" => {
                    return Err("unsupported state or covariance convention".into());
                }
                "TRAJ_UNITS" | "COV_UNITS" | "UNITS"
                    if v.replace(' ', "") != "[km,km,km,km/s,km/s,km/s]" =>
                {
                    return Err("unsupported units".into());
                }
                _ => {}
            }
            continue;
        }
        let mut parts = line.split_ascii_whitespace();
        let ms = timestamp(parts.next().ok_or("missing epoch")?)?.1;
        if section == Covariance {
            if cov.len() >= MAX_POINTS {
                return Err("too many matrices".into());
            }
            let values = parts.take(22).map(number).collect::<Result<Vec<_>>>()?;
            cov.push((ms, matrix(&values)?));
            capture(ms, cov_frame.unwrap_or_default(), &values)?;
        } else if section == if ocm { Trajectory } else { Header } {
            if states.len() >= MAX_POINTS {
                return Err("too many states".into());
            }
            states.push(state(ms, parts)?);
        } else {
            return Err("misplaced CCSDS data".into());
        }
    }
    if !version || frame.is_none() || !utc || section != Header || ocm && !cartesian {
        return Err("incomplete CCSDS metadata".into());
    }
    if !cov.is_empty()
        && (cov_frame.is_none() || !lower || cov.windows(2).any(|p| p[0].0 >= p[1].0))
    {
        return Err("invalid covariance frame or ordering".into());
    }
    let fixed = frame.is_some_and(terrestrial);
    let cov_fixed = !cov.is_empty() && cov_frame.is_some_and(terrestrial);
    let mut orientation = crate::frames::Orientation::default();
    if states.windows(2).any(|w| w[0].epoch_ms >= w[1].epoch_ms) {
        return Err("unordered trajectory".into());
    }
    let mut used = fixed;
    for s in &mut states {
        let transform = if fixed {
            Some(orientation.at(db, s.epoch_ms)?)
        } else {
            None
        };
        if let Some(t) = &transform {
            s.state = t.state(s.state)?;
        }
        if let Some((ms, m)) = nearest(&cov, s.epoch_ms, 1000, |x| x.0) {
            s.position_covariance_km2 = if cov_fixed {
                used = true;
                match &transform {
                    Some(t) if *ms == s.epoch_ms => t.position_covariance(*m),
                    _ => orientation.at(db, *ms)?.position_covariance(*m),
                }
            } else {
                covariance::position(s.state, basis(cov_frame.unwrap())?, *m)
            };
        }
    }
    Ok((states, used))
}

pub(super) fn decode(
    db: &rusqlite::Connection,
    format: &str,
    raw: &str,
) -> Result<(Vec<Sample>, bool)> {
    decode_mode(db, format, raw, false)
}
pub(super) fn decode_mode(
    db: &rusqlite::Connection,
    format: &str,
    raw: &str,
    upload: bool,
) -> Result<(Vec<Sample>, bool)> {
    decode_collect(db, format, raw, upload, &mut |_, _, _| Ok(()))
}
pub(super) fn decode_collect(
    db: &rusqlite::Connection,
    format: &str,
    raw: &str,
    upload: bool,
    capture: &mut Capture<'_>,
) -> Result<(Vec<Sample>, bool)> {
    let (states, used) = match format {
        "utc" | "jspoc" | "nasa" | "itc" => (legacy(format, raw, upload, capture)?, false),
        "ocm" if upload => return Err("OCM storage disabled".into()),
        "ocm" | "oem" => kvn(db, format == "ocm", raw, capture)?,
        _ => return Err("unsupported trajectory format".into()),
    };
    if states.len() < 6 || states.windows(2).any(|w| w[0].epoch_ms >= w[1].epoch_ms) {
        return Err("insufficient or unordered trajectory".into());
    }
    Ok((states, used))
}
