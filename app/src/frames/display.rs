//! Isolated Earth orientation forecast for globe rendering only.
use super::{ARCSEC, Eop, Result, UNIX_MJD, Window};
#[cfg(feature = "http")]
use super::{Connection, Transform};
#[cfg(feature = "http")]
use sha2::{Digest, Sha256};
use spacesafety_gp::chrono::{DateTime, Duration, NaiveDateTime, Utc};
#[cfg(feature = "http")]
use std::{io::Read, path::Path};

type Time = DateTime<Utc>;
fn record(line: &str) -> Result<(i64, Eop)> {
    let a: Vec<_> = line.split_ascii_whitespace().collect();
    if a.len() != 13 {
        return Err("invalid EOP fields".into());
    }
    let day = format!("{}-{}-{}T00:00:00Z", a[0], a[1], a[2]).parse::<Time>()?;
    let mjd = a[3].parse::<i64>()?;
    if day.timestamp().div_euclid(86400) + UNIX_MJD != mjd {
        return Err("wrong MJD".into());
    }
    let get = |i: usize, limit: f64| -> Result<f64> {
        let v = a[i].parse::<f64>()?;
        if !v.is_finite() || v.abs() > limit {
            return Err("bad EOP value".into());
        }
        Ok(v)
    };
    let e = Eop {
        xp: get(4, 2.)? * ARCSEC,
        yp: get(5, 2.)? * ARCSEC,
        dut1: get(6, 1.)?,
        lod: get(7, 0.1)?,
        dx: get(10, 1.)? * ARCSEC,
        dy: get(11, 1.)? * ARCSEC,
        dat: a[12].parse()?,
    };
    Ok((mjd, e))
}
pub(crate) fn compact(text: &str, captured: Time) -> Result<String> {
    let (head, tail) = text
        .split_once("END OBSERVED")
        .ok_or("missing EOP boundary")?;
    let mut lines = head.lines();
    let version = lines.next().ok_or("missing version")?;
    let updated = lines.next().ok_or("missing update")?;
    let last = head
        .trim_end()
        .lines()
        .next_back()
        .ok_or("missing observations")?;
    let data = format!("{version}\n{updated}\n{last}\nEND OBSERVED{tail}");
    if data.len() > 65536 {
        return Err("oversized EOP projection".into());
    }
    parse(&data, captured, captured, None)?;
    Ok(data)
}
fn parse(text: &str, now: Time, captured: Time, anchor: Option<&Window>) -> Result<(Window, Time)> {
    let mut lines = text.lines().map(str::trim);
    if lines.next() != Some("VERSION 1.1") {
        return Err("unknown EOP version".into());
    }
    let update = NaiveDateTime::parse_from_str(
        lines.next().ok_or("missing update")?,
        "UPDATED %Y %b %d %H:%M:%S UTC",
    )?
    .and_utc();
    if update > captured || captured > now || now - update > Duration::days(4) {
        return Err("expired EOP".into());
    }
    let mjd = now.timestamp().div_euclid(86400) + UNIX_MJD;
    let (head, tail) = text
        .split_once("END OBSERVED")
        .ok_or("missing observations")?;
    let (last, last_value) = record(
        head.trim_end()
            .lines()
            .next_back()
            .ok_or("empty observations")?,
    )?;
    // Structural validation during ingestion. Rendering separately requires
    // overlap with the independently loaded CelesTrak observations.
    let overlap = anchor.map(|w| (w.mjd + 1, w.b));
    let mut rows = tail.trim().lines().map(str::trim);
    let count = rows
        .next()
        .and_then(|v| v.strip_prefix("NUM_PREDICTED_POINTS "))
        .ok_or("missing count")?
        .parse::<usize>()?;
    if !(2..=400).contains(&count)
        || rows.next() != Some("BEGIN PREDICTED")
        || overlap.is_some_and(|(d, _)| last > d)
        || mjd > last + 4
        || mjd <= last
    {
        return Err("no overlapping EOP prediction".into());
    }
    let mut matched = overlap.is_none();
    if let Some((_, expected)) = overlap.filter(|(d, _)| *d == last) {
        check(last_value, expected)?;
        matched = true;
    }
    let mut pair = [None; 2];
    for i in 1..=count {
        let (d, e) = record(rows.next().ok_or("missing prediction")?)?;
        if d != last + i as i64 {
            return Err("EOP discontinuity".into());
        }
        let value = if let Some((_, expected)) = overlap.filter(|(day, _)| *day == d) {
            check(e, expected)?;
            matched = true;
            expected
        } else {
            e
        };
        if d == mjd || d == mjd + 1 {
            pair[(d - mjd) as usize] = Some(value)
        }
    }
    if !matched || rows.next() != Some("END PREDICTED") || rows.any(|v| !v.is_empty()) {
        return Err("incomplete EOP".into());
    }
    let [Some(a), Some(b)] = pair else {
        return Err("EOP gap".into());
    };
    Ok((Window::checked(mjd, a, b)?, update))
}
fn check(a: Eop, b: Eop) -> Result<()> {
    if a.dat != b.dat
        || (a.xp - b.xp).abs() > 0.05 * ARCSEC
        || (a.yp - b.yp).abs() > 0.05 * ARCSEC
        || (a.dut1 - b.dut1).abs() > 0.01
    {
        return Err("conflicting orientation".into());
    }
    Ok(())
}
#[cfg(feature = "http")]
fn projection(db: &Connection, expected: &str) -> Result<String> {
    if db.table_exists(Some("main"), "reference_environment")? {
        use rusqlite::OptionalExtension;
        let stored:Option<(String,String)>=db.query_row("SELECT projection,checksum FROM reference_environment WHERE source='spacebook-eop' AND digest=? AND length(CAST(projection AS BLOB))<=65536",[expected],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((text, digest)) = stored {
            if digest != format!("{:x}", Sha256::digest(text.as_bytes())) {
                return Err("invalid EOP projection".into());
            }
            return Ok(text);
        }
    }
    let base = db
        .path()
        .and_then(|p| Path::new(p).parent())
        .map(|parent| parent.join("archive/spacebook-eop"));
    let dir = match base {
        Some(dir) if dir.try_exists()? => dir,
        _ => Path::new("data/archive/spacebook-eop").to_owned(),
    };
    let path = crate::archive_capture::latest(&dir, None, "kvn")?.ok_or("missing EOP archive")?;
    let mut text = String::new();
    std::fs::File::open(path)?
        .take(4 * 1024 * 1024 + 1)
        .read_to_string(&mut text)?;
    if text.len() > 4 * 1024 * 1024 || expected != format!("{:x}", Sha256::digest(text.as_bytes()))
    {
        return Err("EOP digest mismatch".into());
    }
    Ok(text)
}
#[cfg(feature = "http")]
pub(crate) fn forecast(db: &Connection, now: Time, observed: Time) -> Result<(Transform, Time)> {
    let (expected,captured):(String,String)=db.query_row("SELECT sha256,finished_at FROM source_fetches WHERE source_id='spacebook-eop' AND status='ok' ORDER BY seq DESC LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
    let text = projection(db, &expected)?;
    let anchor = Window::load(db, observed.timestamp().div_euclid(86400) + UNIX_MJD)?;
    let (w, issued) = parse(&text, now, captured.parse()?, Some(&anchor))?;
    let sec = now.timestamp_millis().rem_euclid(86400000) as f64 / 1000.;
    if sec >= w.duration() {
        return Err("invalid UTC".into());
    }
    Ok((Transform::at(&w, sec), issued))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(feature = "http")]
    fn archive_follows_database_and_checks_both_digests() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let db = Connection::open(temp.path().join("sample.sqlite"))?;
        let dir = temp.path().join("archive/spacebook-eop/2026-12-29");
        std::fs::create_dir_all(&dir)?;
        let hash = |text: &str| format!("{:x}", Sha256::digest(text.as_bytes()));
        let digest = hash("archive");
        std::fs::write(dir.join(format!("120000-{}.kvn", &digest[..12])), "archive")?;
        assert_eq!(projection(&db, &digest)?, "archive");
        assert!(projection(&db, &hash("different")).is_err());
        db.execute_batch("CREATE TABLE reference_environment(source,digest,projection,checksum)")?;
        db.execute(
            "INSERT INTO reference_environment VALUES('spacebook-eop',?,'short',?)",
            rusqlite::params![digest, hash("short")],
        )?;
        assert_eq!(projection(&db, &digest)?, "short");
        db.execute("UPDATE reference_environment SET projection='corrupt'", [])?;
        assert!(projection(&db, &digest).is_err());
        Ok(())
    }
    #[test]
    fn gates() {
        let input = "VERSION 1.1\nUPDATED 2026 Dec 27 09:45:00 UTC\nBEGIN OBSERVED\n2026 12 26 61400 0 0 0 0 0 0 0 0 37\nEND OBSERVED\nNUM_PREDICTED_POINTS 3\nBEGIN PREDICTED\n2026 12 27 61401 0 0 0 0 0 0 0 0 37\n2026 12 28 61402 0 0 0 0 0 0 0 0 37\n2026 12 29 61403 0 0 0 0 0 0 0 0 37\nEND PREDICTED";
        let now = "2026-12-28T10:00:00Z".parse().unwrap();
        let e = record(input.lines().nth(3).unwrap()).unwrap().1;
        let w = Window::checked(61400, e, e).unwrap();
        assert_eq!(parse(input, now, now, Some(&w)).unwrap().0.mjd, 61402);
        let short = compact(input, now).unwrap();
        assert_eq!(parse(&short, now, now, Some(&w)).unwrap().0.mjd, 61402);
        for bad in [
            input.replace("61402", "61401"),
            input.replace("61401 0", "61401 0.06"),
            input.replace("61403 0", "61403 NaN"),
            input.replace("END PREDICTED", ""),
            input.replace("Dec 27", "Dec 29"),
            input.replace("Dec 27", "Dec 21"),
        ] {
            assert!(parse(&bad, now, now, Some(&w)).is_err())
        }
    }
}
