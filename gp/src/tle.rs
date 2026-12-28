//! Fixed-width NORAD and COSPAR fields common to KeepTrack and Spacebook.
// Space-Track Alpha-5 uses a five-character field and omits I and O.
fn catalogue_number(field: &str) -> Option<u32> {
    if let [prefix, tail @ ..] = field.as_bytes()
        && prefix.is_ascii_uppercase()
        && tail.len() == 4
        && tail.iter().all(u8::is_ascii_digit)
    {
        let offset = b"ABCDEFGHJKLMNPQRSTUVWXYZ"
            .iter()
            .position(|b| b == prefix)?;
        return Some((offset as u32 + 10) * 10_000 + field[1..].parse::<u32>().ok()?);
    }
    let n = field.trim();
    n.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| n.parse().ok())
        .flatten()
        .filter(|n| *n > 0)
}
/// Extract identifiers only, even from partial provider records. Does not validate a pair.
pub fn identity(line: &str) -> (Option<u32>, Option<String>) {
    if !line.is_ascii() || !line.starts_with("1 ") {
        return (None, None);
    }
    let id = line.get(2..7).and_then(catalogue_number);
    let cospar = line
        .get(9..line.len().min(17))
        .map(str::trim)
        .filter(|s| {
            (6..=8).contains(&s.len())
                && s[..5].bytes().all(|b| b.is_ascii_digit())
                && s[5..].bytes().all(|b| b.is_ascii_uppercase())
        })
        .map(|s| {
            let year = s[..2].parse::<u32>().expect("two digits");
            format!("{}-{}", year + if year < 57 { 2000 } else { 1900 }, &s[2..])
        });
    (id, cospar)
}
use super::{
    TleEpochError,
    chrono::{DateTime, Utc},
    tle_epoch::exact_epoch,
};
use TleEpochError::{Format, Identity};

/// Validated Spacebook type 0 or type 4. Coefficients are model-specific;
/// retain the exact signed fixed-width text. Inspection never propagates.
#[derive(Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Record<'a> {
    pub norad_id: u32,
    pub cospar_id: Option<String>,
    pub classification: char,
    pub epoch: DateTime<Utc>,
    pub ephemeris_type: u8,
    pub fields_34_43: &'a str,
    pub fields_45_52: &'a str,
    pub fields_54_61: &'a str,
    pub element_set_number: u32,
    pub inclination_deg: f64,
    pub raan_deg: f64,
    pub eccentricity: f64,
    pub arg_perigee_deg: f64,
    pub mean_anomaly_deg: f64,
    pub mean_motion_rev_per_day: f64,
    pub revolution_number: u32,
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}
fn integer(s: &str) -> Result<u32, TleEpochError> {
    let s = s.trim_start();
    if !digits(s) {
        return Err(Format);
    }
    s.parse().map_err(|_| Format)
}
fn decimal(s: &str, places: usize) -> Result<f64, TleEpochError> {
    let s = s.trim_start();
    let (a, b) = s.split_once('.').ok_or(Format)?;
    if !digits(a) || !digits(b) || b.len() != places {
        return Err(Format);
    }
    s.parse().map_err(|_| Format)
}
fn sign(b: u8) -> bool {
    matches!(b, b' ' | b'+' | b'-')
}
fn exponent(s: &str) -> bool {
    sign(s.as_bytes()[0]) && digits(&s[1..6]) && sign(s.as_bytes()[6]) && digits(&s[7..])
}
fn line(s: &str, prefix: &str, spaces: &[usize]) -> Result<(), TleEpochError> {
    if s.len() != 69
        || !s.starts_with(prefix)
        || !s.bytes().all(|b| b == b' ' || b.is_ascii_graphic())
        || spaces.iter().any(|&i| s.as_bytes()[i] != b' ')
    {
        return Err(Format);
    }
    let sum = s[..68]
        .bytes()
        .map(|b| match b {
            b'0'..=b'9' => u32::from(b - b'0'),
            b'-' => 1,
            _ => 0,
        })
        .sum::<u32>();
    if s.as_bytes()[68] != b'0' + (sum % 10) as u8 {
        return Err(Format);
    }
    Ok(())
}
/// Two lines without terminators. Checksums, identity, date and field ranges
/// are checked independently of orbit initialization or catalogue membership.
pub fn inspect<'a>(a: &'a str, b: &'a str) -> Result<Record<'a>, TleEpochError> {
    line(a, "1 ", &[8, 17, 32, 43, 52, 61, 63])?;
    line(b, "2 ", &[7, 16, 25, 33, 42, 51])?;
    let (id, cospar_id) = identity(a);
    let norad_id = id.ok_or(Identity)?;
    if a[2..7] != b[2..7] || a.as_bytes()[6] == b' ' {
        return Err(Identity);
    }
    let classification = a.as_bytes()[7] as char;
    if !classification.is_ascii_uppercase()
        || !sign(a.as_bytes()[33])
        || &a[34..35] != "."
        || !digits(&a[35..43])
        || !exponent(&a[44..52])
        || !exponent(&a[53..61])
        || !digits(&b[26..33])
    {
        return Err(Format);
    }
    let ephemeris_type = match &a[62..63] {
        "0" => 0,
        "4" => 4,
        _ => return Err(Format),
    };
    let inclination_deg = decimal(&b[8..16], 4)?;
    let raan_deg = decimal(&b[17..25], 4)?;
    let arg_perigee_deg = decimal(&b[34..42], 4)?;
    let mean_anomaly_deg = decimal(&b[43..51], 4)?;
    let mean_motion_rev_per_day = decimal(&b[52..63], 8)?;
    if inclination_deg > 180.
        || raan_deg > 360.
        || arg_perigee_deg > 360.
        || mean_anomaly_deg > 360.
        || mean_motion_rev_per_day <= 0.
    {
        return Err(Format);
    }
    Ok(Record {
        norad_id,
        cospar_id,
        classification,
        epoch: exact_epoch(a)?,
        ephemeris_type,
        fields_34_43: &a[33..43],
        fields_45_52: &a[44..52],
        fields_54_61: &a[53..61],
        element_set_number: integer(&a[64..68])?,
        inclination_deg,
        raan_deg,
        eccentricity: f64::from(integer(&b[26..33])?) / 1e7,
        arg_perigee_deg,
        mean_anomaly_deg,
        mean_motion_rev_per_day,
        revolution_number: integer(&b[63..68])?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "1 00005U 58002B   26361.23922388 +.00000000 -17124-1  11816 0 4 00016";
    const B: &str = "2 00005  34.2562  78.4009 1835409 289.1086  81.7478 10.85587406000000";
    #[test]
    fn xp_fields() {
        let r = inspect(A, B).unwrap();
        assert_eq!(r.ephemeris_type, 4);
        assert_eq!(r.fields_45_52, "-17124-1");
        assert_eq!(r.fields_54_61, " 11816 0");
        assert_eq!(r.eccentricity, 0.1835409);
        assert_eq!(r.revolution_number, 0);
        assert_eq!(r.cospar_id.as_deref(), Some("1958-002B"));
        assert_eq!(
            r.epoch.timestamp_subsec_micros(),
            (23922388_u64 * 864 % 1000000) as u32
        );
    }
    #[test]
    fn malformed_even_when_checksum_matches() {
        for invalid in [
            A.replace("26361", "26370"),
            A.replace("17124", "17X25"),
            A.replace("00005", "00014"),
            A.replace("4 00016", "3 00026"),
            A.replace("17124", "17123"),
        ] {
            assert!(inspect(&invalid, B).is_err());
        }
        assert!(inspect(A, &B.replace(" 34.2562", "304.2562")).is_err());
        assert!(inspect(A, &B.replace("1835409", "X835409")).is_err());
        assert!(inspect(A, &B[..68]).is_err());
        assert!(inspect(&A.replace("00005", "I0005"), &B.replace("00005", "I0005")).is_err());
        let r = inspect(&A.replace("00005", "A0005"), &B.replace("00005", "A0005"))
            .unwrap()
            .norad_id;
        assert_eq!(r, 100005);
    }
}
