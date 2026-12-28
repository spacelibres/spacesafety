//! Read an epoch only from a complete, consistent TLE.
use super::{
    Elements,
    chrono::{DateTime, NaiveDate, Utc},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TleEpochError {
    Format,
    Identity,
    Date,
    Orbit,
}

/// Check line structure, checksums, matching catalogue number and SGP4 initialization.
/// Convert the fractional day using integer arithmetic (one last digit = 864 microseconds).
/// No freshness, truth or independent observation is implied.
pub fn checked_tle_epoch(
    norad: u32,
    first: &str,
    second: &str,
) -> Result<DateTime<Utc>, TleEpochError> {
    use TleEpochError::*;
    for (line, prefix) in [(first, "1 "), (second, "2 ")] {
        if line.len() != 69
            || !line.starts_with(prefix)
            || !line.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
        {
            return Err(Format);
        }
    }
    if norad == 0 || first[2..7] != second[2..7] {
        return Err(Identity);
    }
    let epoch = exact_epoch(first)?;
    let elements =
        Elements::from_tle(None, first.as_bytes(), second.as_bytes()).map_err(|_| Format)?;
    if elements.norad_id != u64::from(norad) {
        return Err(Identity);
    }
    super::Orbit::new(&elements).map_err(|_| Orbit)?;
    Ok(epoch)
}

pub(crate) fn exact_epoch(first: &str) -> Result<DateTime<Utc>, TleEpochError> {
    use TleEpochError::Date;
    let raw = &first[18..32];
    if raw.as_bytes()[5] != b'.'
        || !raw[..5]
            .bytes()
            .chain(raw[6..].bytes())
            .all(|c| c.is_ascii_digit())
    {
        return Err(Date);
    }
    let yy = raw[..2].parse::<i32>().map_err(|_| Date)?;
    let day = raw[2..5].parse::<u32>().map_err(|_| Date)?;
    let fraction = raw[6..].parse::<u64>().map_err(|_| Date)?;
    let year = if yy < 57 { 2000 + yy } else { 1900 + yy };
    let date = NaiveDate::from_yo_opt(year, day).ok_or(Date)?;
    let midnight = date.and_hms_opt(0, 0, 0).ok_or(Date)?;
    Ok((midnight + super::chrono::Duration::microseconds((fraction * 864) as i64)).and_utc())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checked(s: String) -> String {
        assert_eq!(s.len(), 68);
        let sum = s
            .bytes()
            .map(|b| {
                if b.is_ascii_digit() {
                    u32::from(b - b'0')
                } else {
                    u32::from(b == b'-')
                }
            })
            .sum::<u32>()
            % 10;
        format!("{s}{sum}")
    }
    fn pair(id: &str, epoch: &str) -> (String, String) {
        (
            checked(format!(
                "1 {id}U 58002B   {epoch}  .00000023  00000-0  28098-4 0  475"
            )),
            checked(format!(
                "2 {id}  34.2682 348.7242 1859667 331.7664  19.3264 10.8241915741366"
            )),
        )
    }
    #[test]
    fn exact_day_and_rollover() {
        for (stamp, expected) in [
            ("00366.99999999", "2000-12-31T23:59:59.999136Z"),
            ("57001.00000001", "1957-01-01T00:00:00.000864Z"),
            ("56060.50000000", "2056-02-29T12:00:00Z"),
        ] {
            let (a, b) = pair("A0000", stamp);
            assert_eq!(
                checked_tle_epoch(100000, &a, &b).unwrap(),
                expected.parse::<DateTime<Utc>>().unwrap()
            );
        }
    }
    #[test]
    fn rejects_malformed_and_inconsistent() {
        for stamp in [
            "23366.00000000",
            "24000.00000000",
            "24001.0+000000",
            "24367.00000000",
        ] {
            let (a, b) = pair("00005", stamp);
            assert_eq!(checked_tle_epoch(5, &a, &b), Err(TleEpochError::Date));
        }
        let (a, b) = pair("00005", "00179.78495062");
        let (_, other) = pair("00006", "00179.78495062");
        assert_eq!(
            checked_tle_epoch(5, &a, &other),
            Err(TleEpochError::Identity)
        );
        assert_eq!(checked_tle_epoch(6, &a, &b), Err(TleEpochError::Identity));
        assert!(checked_tle_epoch(5, &a[..68], &b).is_err());
        assert!(checked_tle_epoch(5, &a.replace("475", "476"), &b).is_err());
        assert!(checked_tle_epoch(5, &a, &b.replace("348.", "349.")).is_err());
        let invalid = checked(
            b[..68]
                .replace("34.2682", "99.2682")
                .replace("10.82419157", "00.00000000"),
        );
        assert_eq!(
            checked_tle_epoch(5, &a, &invalid),
            Err(TleEpochError::Orbit)
        );
    }
}
