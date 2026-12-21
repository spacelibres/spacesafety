//! Validated ISO UTC labels. Retain fractional precision for orbital elements.
use crate::Result;
use spaceenv::flux::ActivityDate;
use stkcraft_time::calendar::gregorian_to_jdn;

pub(crate) fn timestamp(raw: &str) -> Result<(String, i64)> {
    let t = raw.strip_suffix('Z').unwrap_or(raw);
    let b = t.as_bytes();
    if !t.is_ascii()
        || b.len() < 19
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return Err("invalid UTC label".into());
    }
    let digits = |a: usize, z: usize| -> Result<i64> {
        if !b[a..z].iter().all(u8::is_ascii_digit) {
            return Err("invalid UTC digit".into());
        }
        Ok(t[a..z].parse()?)
    };
    let (y, m, d) = (
        digits(0, 4)? as i32,
        digits(5, 7)? as u8,
        digits(8, 10)? as u8,
    );
    ActivityDate::new(y, m, d)?;
    let (h, minute, s) = (digits(11, 13)?, digits(14, 16)?, digits(17, 19)?);
    if h > 23 || minute > 59 || s > 59 {
        return Err("invalid time of day".into());
    }
    let mut ms = 0;
    if b.len() > 19 {
        if b[19] != b'.' || !(21..=29).contains(&b.len()) || !b[20..].iter().all(u8::is_ascii_digit)
        {
            return Err("invalid UTC fraction".into());
        }
        for i in 20..23 {
            ms = ms * 10 + i64::from(b.get(i).copied().unwrap_or(b'0') - b'0')
        }
    }
    let days = gregorian_to_jdn(y, m, d) - 2440588;
    Ok((
        format!("{}T{}Z", &t[..10], &t[11..]),
        ((days * 24 + h) * 60 + minute) * 60000 + s * 1000 + ms,
    ))
}

#[test]
fn fractional_utc() {
    assert_eq!(
        timestamp("1970-01-01 00:00:01.234567").unwrap(),
        ("1970-01-01T00:00:01.234567Z".into(), 1234)
    );
    assert_eq!(
        timestamp("2024-02-29T00:00:00.1Z").unwrap().1,
        1709164800100
    );
    for bad in [
        "2023-02-29T01:02:03",
        "2026-12-12T24:00:00",
        "2026-12-12T00:00:00+08:00",
        "2026-12-12T00:00:00..3",
    ] {
        assert!(timestamp(bad).is_err())
    }
}
