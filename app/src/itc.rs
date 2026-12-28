//! Strict replay of operator blend ITC files with 21 covariance entries per epoch.
pub(crate) mod archive;
use crate::{Result, number, propagation::State, store, utc::timestamp};
use crate::{
    covariance,
    encounter::{self, Sample},
};
use rusqlite::OpenFlags;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const HORIZONS: [i64; 5] = [600, 3600, 21600, 86400, 172800];

pub(crate) fn epoch(t: &str) -> Result<i64> {
    if t.len() != 17
        || t.as_bytes()[13] != b'.'
        || !t
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 13 || b.is_ascii_digit())
    {
        return Err("invalid ITC UTC epoch".into());
    }
    let year = t[..4].parse::<i32>()?;
    let day = t[4..7].parse::<i64>()?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    if !(1..=365 + i64::from(leap)).contains(&day) {
        return Err("invalid UTC day of year".into());
    }
    let (_, ms) = timestamp(&format!(
        "{}-01-01T{}:{}:{}",
        &t[..4],
        &t[7..9],
        &t[9..11],
        &t[11..]
    ))?;
    Ok(ms + (day - 1) * 86_400_000)
}

fn fields<const N: usize>(mut parts: std::str::SplitAsciiWhitespace<'_>) -> Result<[f64; N]> {
    let mut values = [0.; N];
    for v in &mut values {
        *v = number(parts.next().ok_or("missing ITC field")?)?
    }
    if parts.next().is_some() {
        return Err("extra ITC field".into());
    }
    Ok(values)
}

struct ArcHeader<'a> {
    start: i64,
    end: i64,
    step: i64,
    frame: &'a str,
}
impl<'a> ArcHeader<'a> {
    fn parse(lines: &mut std::str::Lines<'a>) -> Result<Self> {
        let created = lines
            .next()
            .and_then(|s| s.strip_prefix("created:"))
            .and_then(|s| s.strip_suffix(" UTC"))
            .ok_or("missing creation time")?;
        timestamp(created)?;
        let (start, rest) = lines
            .next()
            .and_then(|s| s.strip_prefix("ephemeris_start:"))
            .and_then(|s| s.split_once(" UTC ephemeris_stop:"))
            .ok_or("invalid ITC interval")?;
        let (end, step) = rest
            .split_once(" UTC step_size:")
            .ok_or("missing ITC step")?;
        let step = step.parse::<i64>()?;
        let start = timestamp(start)?.1;
        let end = timestamp(end)?.1;
        if !(1..=600).contains(&step)
            || end <= start
            || (end - start) % (step * 1000) != 0
            || lines.next() != Some("ephemeris_source:blend")
        {
            return Err("unsupported ITC blend interval or source".into());
        }
        let frame = lines.next().ok_or("missing covariance frame")?;
        if !matches!(frame, "UVW" | "RTN" | "RSW" | "EME2000" | "J2000") {
            return Err("unknown covariance frame".into());
        }
        Ok(Self {
            start,
            end,
            step,
            frame,
        })
    }
}

fn visit<'a>(
    body: &'a str,
    start: i64,
    end: i64,
    count: i64,
    mut accept: impl FnMut(i64, State, &str, [f64; 7]) -> Result<()>,
) -> Result<ArcHeader<'a>> {
    let mut lines = body.lines();
    let header = ArcHeader::parse(&mut lines)?;
    if (start, end, count)
        != (
            header.start,
            header.end,
            1 + (header.end - header.start) / (1000 * header.step),
        )
    {
        return Err("ITC metadata disagreement".into());
    }
    for index in 0..count {
        let mut parts = lines
            .next()
            .ok_or("truncated ITC arc")?
            .split_ascii_whitespace();
        let t = epoch(parts.next().ok_or("missing epoch")?)?;
        let elapsed = index * header.step;
        if t != start + elapsed * 1000 {
            return Err("ITC gap or duplicate".into());
        }
        let [x, y, z, vx, vy, vz] = fields(parts)?;
        let reference = State {
            r: [x, y, z],
            v: [vx, vy, vz],
        }
        .validate()?;
        let mut block = || {
            fields::<7>(
                lines
                    .next()
                    .ok_or("truncated covariance")?
                    .split_ascii_whitespace(),
            )
        };
        let first = block()?;
        block()?;
        block()?;
        accept(t, reference, header.frame, first)?;
    }
    if lines.next().is_some() {
        return Err("extra ITC data".into());
    }
    Ok(header)
}

fn replay(body: &str, start: i64, end: i64, count: i64, horizons: &[i64]) -> Result<Value> {
    let mut initial = None;
    let mut samples = Vec::new();
    let header = visit(body, start, end, count, |t, reference, _, _| {
        let elapsed = (t - start) / 1000;
        let seed = *initial.get_or_insert(reference);
        if horizons.get(samples.len()) == Some(&elapsed) {
            let error = seed.propagate(elapsed as f64, 5.)?.residual(reference)?;
            samples.push(json!({"elapsed_s":elapsed,"position_m":error.position_m,"velocity_m_s":error.velocity_m_s,"rtn_m":error.rtn_m}));
        }
        Ok(())
    })?;
    if samples.len() != horizons.len() {
        return Err("extra ITC data or missing holdout".into());
    }
    Ok(
        json!({"sha256":format!("{:x}",Sha256::digest(body)),"covariance_frame":header.frame,"states":count,"step_s":header.step,"samples":samples}),
    )
}

pub fn backtest() -> Result<Value> {
    let db = store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // Sort only metadata. Including the body would spool entire files into SQLite's sorter.
    let mut query = db.prepare(
        "SELECT i.norad_id,i.epoch,t.start_at,t.end_at,t.point_count,t.id
         FROM itc_origins i LEFT JOIN trajectories t ON t.id=i.trajectory_id AND t.file_format='itc'
         ORDER BY i.norad_id,i.epoch,i.trajectory_id LIMIT 65",
    )?;
    let mut files = db.prepare(
        "SELECT file_text FROM trajectory_files
         WHERE trajectory_id=?1 AND length(CAST(file_text AS BLOB))<=4194304",
    )?;
    let mut rows = query.query([])?;
    let mut arcs = Vec::new();
    while let Some(row) = rows.next()? {
        if arcs.len() == 64 {
            return Err("small-sample replay limited to 64 arcs".into());
        }
        let id = row.get::<_, i64>(0)?;
        let label = row.get::<_, String>(1)?;
        let start = timestamp(&label)?.1;
        if timestamp(row.get_ref(2)?.as_str()?)?.1 != start {
            return Err("ITC origin epoch mismatch".into());
        }
        let mut file = files.query([row.get_ref(5)?.as_str()?])?;
        let body = file
            .next()?
            .ok_or_else(|| format!("missing or oversized ITC for {id}"))?
            .get_ref(0)?
            .as_str()?;
        let mut arc = replay(
            body,
            start,
            timestamp(row.get_ref(3)?.as_str()?)?.1,
            row.get(4)?,
            &HORIZONS,
        )
        .map_err(|e| format!("ITC {id} {label}: {e}"))?;
        arc["norad_id"] = json!(id);
        arc["epoch"] = json!(label);
        arcs.push(arc);
    }
    if arcs.is_empty() {
        return Err("no local ITC origins".into());
    }
    Ok(
        json!({"model":"two-body + J2","integration_step_s":5,"frame":"EME2000","reference":"same-file operator blend ephemeris","independent_observations":false,"difference":"prediction minus reference in reference RTN","arcs":arcs}),
    )
}

pub(crate) fn track(db: &rusqlite::Connection, id: i64) -> Result<(Vec<Sample>, Value)> {
    lookup(db, id, None)
}

pub(crate) fn lookup(
    db: &rusqlite::Connection,
    id: i64,
    requested: Option<&str>,
) -> Result<(Vec<Sample>, Value)> {
    lookup_from(db, id, requested, crate::feeds::FileStore::Main)
}

pub(crate) fn lookup_from(
    db: &rusqlite::Connection,
    id: i64,
    requested: Option<&str>,
    store: crate::feeds::FileStore,
) -> Result<(Vec<Sample>, Value)> {
    let mut q = db.prepare(
        "SELECT i.epoch,t.start_at,t.end_at,t.point_count,t.id FROM itc_origins i
 JOIN trajectories t ON t.id=i.trajectory_id WHERE i.norad_id=?1 AND t.file_format='itc' AND (?2 IS NULL OR t.id=?2)
 ORDER BY i.epoch DESC,i.received_at DESC,t.id LIMIT 1",
    )?;
    let mut rows = q.query(rusqlite::params![id, requested])?;
    let row = rows.next()?.ok_or_else(|| format!("no ITC for {id}"))?;
    let label = row.get_ref(0)?.as_str()?;
    let start = timestamp(label)?.1;
    if timestamp(row.get_ref(1)?.as_str()?)?.1 != start {
        return Err("ITC origin epoch mismatch".into());
    }
    let mut files = db.prepare(&format!(
        "SELECT file_text FROM {}.trajectory_files WHERE trajectory_id=?1
         AND length(CAST(file_text AS BLOB))<=4194304 LIMIT 2",
        store.schema()
    ))?;
    let mut file = files.query([row.get_ref(4)?.as_str()?])?;
    let body = file
        .next()?
        .ok_or("missing or oversized ITC")?
        .get_ref(0)?
        .as_str()?;
    let mut samples = Vec::new();
    let header = visit(
        body,
        start,
        timestamp(row.get_ref(2)?.as_str()?)?.1,
        row.get(3)?,
        |ms, s, frame, block| {
            if samples.len() >= 16384 {
                return Err("ITC sample limit exceeded".into());
            }
            let [a, b, c, d, e, f, _] = block;
            let basis = match frame {
                "UVW" | "RTN" | "RSW" => covariance::PositionFrame::Rtn,
                "EME2000" | "J2000" => covariance::PositionFrame::Eme2000,
                _ => return Err("unknown covariance frame".into()),
            };
            samples.push(Sample {
                epoch_ms: ms,
                state: s,
                position_covariance_km2: covariance::position(
                    s,
                    basis,
                    [[a, b, d], [b, c, e], [d, e, f]],
                ),
            });
            Ok(())
        },
    )?;
    let result = (
        samples,
        json!({"norad_id":id,"epoch":label,"covariance_frame":header.frame,"sha256":format!("{:x}",Sha256::digest(body))}),
    );
    if file.next()?.is_some() {
        return Err("ambiguous ITC body".into());
    }
    Ok(result)
}

pub fn closest(a: &str, b: &str, r: Option<f64>) -> Result<Value> {
    let a = a.parse::<i64>()?;
    let b = b.parse::<i64>()?;
    if a <= 0 || b <= 0 || a == b {
        return Err("expected distinct positive NORAD IDs".into());
    }
    let mut db = store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = db.transaction()?;
    let (first, x) = track(&tx, a)?;
    let (second, y) = track(&tx, b)?;
    tx.commit()?;
    let mut result = crate::adapter::approach(encounter::closest(&first, &second, r)?);
    result["sources"] = json!([x, y]);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinal_utc() {
        assert_eq!(
            epoch("2024366235959.999").unwrap(),
            timestamp("2024-12-31T23:59:59.999Z").unwrap().1
        );
        for t in [
            "2025366000000.000",
            "2025000000000.000",
            "2025001240000.000",
            "2025001000000.0",
        ] {
            assert!(epoch(t).is_err())
        }
    }
    #[test]
    fn strict_arc() {
        let mut body = String::from(
            "created:2026-01-01 00:00:00 UTC\nephemeris_start:2026-01-01 00:00:00 UTC ephemeris_stop:2026-01-01 00:01:00 UTC step_size:60\nephemeris_source:blend\nUVW\n",
        );
        for minute in [0, 1] {
            body.push_str(&format!("2026001000{minute}00.000 6900 0 0 0 7.5 0\n"));
            body.push_str(&"0 0 0 0 0 0 0\n".repeat(3));
        }
        let start = timestamp("2026-01-01T00:00:00").unwrap().1;
        let check = |text: &str, t| replay(text, start, start + 60000, 2, &[t]);
        assert!(check(&body, 60).is_ok());
        assert!(check(&body, 61).is_err());
        for bad in [
            body.replace("UVW", "UNKNOWN"),
            body.replace("0100.000", "0000.000"),
            body.replace("6900", "NaN"),
            body[..body.len() - 4].to_string(),
            format!("{body}extra"),
        ] {
            assert!(check(&bad, 60).is_err())
        }
    }
}
