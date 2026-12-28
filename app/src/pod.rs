//! Replay an immutable pre-event TLE against subsequent Copernicus restituted orbits.
use crate::{
    Result,
    diagnostics::Settings,
    frames::Orientation,
    propagation::State,
    public::book_archive::TleSnapshot,
    schedule::download::Extra,
    transport::{Client, Validators},
};
use rusqlite::{Connection, OpenFlags, params};
use sha2::{Digest, Sha256};
use spacesafety_catalogue::assessment::PodValidation;
use spacesafety_gp::{
    Elements, Frame, MeanElements, Orbit,
    chrono::{DateTime, Duration, NaiveDate, Utc},
};
use std::path::Path;
type Time = DateTime<Utc>;
const SATS: [(&str, u32, &str); 2] = [("1C", 62261, "2024-235A"), ("1D", 66315, "2025-251A")];

fn fetch(c: &Client, path: &str, limit: u64) -> Result<String> {
    let url = format!("https://s1-orbits.s3.us-west-2.amazonaws.com/{path}");
    c.stream(&url, &Validators::default(), limit, |r| {
        let mut body = String::new();
        r.read_to_string(&mut body)?;
        Ok(body)
    })?
    .body
    .ok_or_else(|| "no product".into())
}

fn select(list: &str, prefix: &str, day: NaiveDate) -> Result<String> {
    if !list.contains("<IsTruncated>false</IsTruncated>")
        || !list.trim_end().ends_with("</ListBucketResult>")
    {
        return Err("incomplete product listing".into());
    }
    let date = day.format("%Y%m%d").to_string();
    list.split("<Key>")
        .skip(1)
        .filter_map(|s| s.split_once("</Key>").map(|p| p.0))
        .filter(|k| {
            k.strip_prefix(prefix).is_some_and(|s| {
                s.starts_with('T')
                    && s.len() == 44
                    && s.ends_with(".EOF")
                    && s.contains(&format!("_V{date}T"))
                    && s.contains(&format!("_{date}T"))
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || b"T_V.EOF".contains(&b))
            })
        })
        .max()
        .map(str::to_owned)
        .ok_or_else(|| format!("missing {prefix}").into())
}
fn tag<'a>(xml: &'a str, key: &str) -> Result<&'a str> {
    let name = key.split_whitespace().next().ok_or("empty key")?;
    let (before, rest) = xml
        .split_once(&format!("<{key}>"))
        .ok_or_else(|| format!("missing {key}"))?;
    let (val, after) = rest
        .split_once(&format!("</{name}>"))
        .ok_or("missing closing tag")?;
    let open = format!("<{name}>");
    if val.contains('<')
        || before.contains(&open)
        || after.contains(&open)
        || after.contains(&format!("<{name} "))
    {
        return Err("ambiguous orbit field".into());
    }
    Ok(val)
}
fn utc(s: &str) -> Result<Time> {
    Ok(format!("{}Z", s.strip_prefix("UTC=").ok_or("UTC required")?).parse()?)
}
fn point(osv: &str) -> Result<(Time, [f64; 3])> {
    if tag(osv, "Quality")? != "NOMINAL" {
        return Err("non-nominal orbit".into());
    }
    let mut r = [0_f64; 3];
    for (i, k) in ["X", "Y", "Z"].iter().enumerate() {
        r[i] = tag(osv, &format!("{k} unit=\"m\""))?.parse()?
    }
    if !(6.8e6..7.4e6).contains(&norm(r)) {
        return Err("invalid Sentinel radius".into());
    }
    Ok((utc(tag(osv, "UTC")?)?, r))
}
fn norm(r: [f64; 3]) -> f64 {
    r.iter().map(|x| x * x).sum::<f64>().sqrt()
}

struct Prediction {
    norad: u32,
    archived: Time,
    epoch: Time,
    orbit: Orbit,
}
impl Prediction {
    fn compare(
        &self,
        db: &Connection,
        key: &str,
        body: &str,
        digest: &str,
    ) -> Result<PodValidation> {
        let (header, rows) = body
            .split_once("<List_of_OSVs count=\"")
            .ok_or("missing OSVs")?;
        let (n, rows) = rows.split_once("\">").ok_or("missing count")?;
        let n: usize = n.parse()?;
        let start = utc(tag(header, "Validity_Start")?)?;
        let end = utc(tag(header, "Validity_Stop")?)?;
        let created = utc(tag(header, "Creation_Date")?)?;
        let mission = SATS
            .iter()
            .find(|s| s.1 == self.norad)
            .ok_or("unknown mission")?
            .0;
        let fmt = "%Y%m%dT%H%M%S";
        let name = format!(
            "S{mission}_OPER_AUX_RESORB_OPOD_{}_V{}_{}",
            created.format(fmt),
            start.format(fmt),
            end.format(fmt)
        );
        if key != format!("AUX_RESORB/{name}.EOF")
            || tag(header, "File_Name")? != name
            || tag(header, "Mission")? != format!("Sentinel-{mission}")
            || tag(header, "File_Type")? != "AUX_RESORB"
            || tag(header, "Ref_Frame")? != "EARTH_FIXED"
            || tag(header, "Time_Reference")? != "UTC"
            || body.contains("<!")
            || !body.trim_end().ends_with("</Earth_Explorer_File>")
            || !rows.contains("</List_of_OSVs>")
            || !(1000..=1500).contains(&n)
            || start <= self.archived
            || end >= created
            || created.timestamp_millis() > crate::store::now_ms()?
        {
            return Err("inconsistent reference product".into());
        }
        let mut orientation = Orientation::default();
        let mut residuals = Vec::new();
        let mut first = None;
        let mut last = None;
        let mut prev = None;
        let mut count = 0;
        for (i, row) in rows.split("<OSV>").skip(1).enumerate() {
            let (t, r) = point(row.split_once("</OSV>").ok_or("truncated state")?.0)?;
            if t <= self.archived
                || prev.is_some_and(|p| t - p != Duration::seconds(10))
                || (i == 0 && (t - start).abs() >= Duration::seconds(1))
            {
                return Err("invalid reference time".into());
            }
            prev = Some(t);
            count += 1;
            if i % 6 != 0 {
                continue;
            }
            let pv = self
                .orbit
                .at_utc(t, Frame::Eme2000)
                .map_err(|_| "SGP4 outside valid range")?;
            let fixed = orientation
                .at_precise(
                    db,
                    t.timestamp_millis(),
                    t.timestamp_subsec_nanos() % 1_000_000,
                )?
                .terrestrial(State {
                    r: pv.position_km,
                    v: pv.velocity_km_s,
                })?;
            let error = norm(std::array::from_fn(|j| fixed.r[j] * 1000. - r[j]));
            if !error.is_finite() {
                return Err("invalid residual".into());
            }
            first.get_or_insert(t);
            last = Some(t);
            residuals.push(error)
        }
        if count != n || (prev.ok_or("empty orbit")? - end).abs() >= Duration::seconds(1) {
            return Err("incomplete orbit".into());
        }
        residuals.sort_by(f64::total_cmp);
        let samples = residuals.len();
        Ok(PodValidation {
            norad: self.norad,
            archived: self.archived,
            epoch: self.epoch,
            archive_sha256: digest.into(),
            product: key.into(),
            product_sha256: format!("{:x}", Sha256::digest(body.as_bytes())),
            created,
            start: first.ok_or("no samples")?,
            end: last.ok_or("no samples")?,
            samples,
            rms_m: (residuals.iter().map(|r| r * r).sum::<f64>() / samples as f64).sqrt(),
            p95_m: residuals[(95 * samples).div_ceil(100) - 1],
            max_m: residuals[samples - 1],
        })
    }
}
fn save(db: &mut Connection, batch: &[PodValidation]) -> Result<()> {
    if batch.len() != 8
        || batch.iter().enumerate().any(|(i, r)| {
            r.norad != SATS[i % 2].1
                || r.archived != batch[0].archived
                || r.epoch > r.archived
                || r.start.date_naive()
                    != r.archived.date_naive() + Duration::days(1 + (i / 2) as i64)
                || r.end.date_naive() != r.start.date_naive()
                || r.start >= r.end
                || r.end >= r.created
        })
    {
        return Err("incomplete comparison".into());
    }
    let tx = db.transaction()?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS pod_validation(id INTEGER PRIMARY KEY CHECK(id=1),archive_ms INTEGER NOT NULL,available_ms INTEGER NOT NULL,report TEXT NOT NULL CHECK(length(report)<=32768))")?;
    let latest = batch.iter().map(|r| r.created).max().ok_or("no products")?;
    if tx.execute("INSERT INTO pod_validation VALUES(1,?1,?2,?3) ON CONFLICT(id) DO UPDATE SET archive_ms=excluded.archive_ms,available_ms=excluded.available_ms,report=excluded.report WHERE excluded.archive_ms>=pod_validation.archive_ms",params![batch[0].archived.timestamp_millis(),latest.timestamp_millis(),serde_json::to_string(batch)?])?!=1{return Err("older archive".into())}
    tx.commit()?;
    Ok(())
}

pub(crate) fn run(args: &[String]) -> Result<()> {
    let (date, apply) = match args {
        [d] => (d, false),
        [d, a] if a == "--apply" => (d, true),
        _ => return Err("pod-validate YYYY-MM-DD [--apply]".into()),
    };
    let day = date.parse::<NaiveDate>()?;
    let snap = TleSnapshot::on_day(Path::new("data/archive"), Extra::Tle, Some(date))?;
    let archived = snap.archived;
    let mut set = std::collections::BTreeMap::new();
    let (_, digest) = snap.visit(|a, b, r| {
        if let Some(&(mission, norad, id)) = SATS.iter().find(|s| s.1 == r.norad_id) {
            if r.cospar_id.as_deref() != Some(id)
                || r.epoch > archived
                || r.ephemeris_type != 0
                || set.contains_key(mission)
            {
                return Err("identity or prediction time mismatch".into());
            }
            let e = Elements::from_tle(None, a.as_bytes(), b.as_bytes()).map_err(|_| "bad TLE")?;
            let gp = MeanElements {
                epoch: r.epoch,
                ..MeanElements::from(&e)
            };
            let orbit = Orbit::from_gp(&gp).map_err(|_| "unsupported orbit")?;
            set.insert(
                mission,
                Prediction {
                    norad,
                    archived,
                    epoch: r.epoch,
                    orbit,
                },
            );
        }
        Ok(())
    })?;
    if set.len() != 2 {
        return Err("missing prediction".into());
    }
    let flags = if apply {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let mut db = Connection::open_with_flags(Settings::load()?.database(), flags)?;
    let client = Client::new();
    let mut batch = Vec::new();
    for offset in 1..=4 {
        let d = day + Duration::days(offset);
        for (mission, prediction) in &set {
            let prefix = format!(
                "AUX_RESORB/S{mission}_OPER_AUX_RESORB_OPOD_{}",
                d.format("%Y%m%d")
            );
            let list = fetch(
                &client,
                &format!("?list-type=2&prefix={prefix}&max-keys=32"),
                65536,
            )?;
            let key = select(&list, &prefix, d)?;
            let body = fetch(&client, &key, 2 * 1024 * 1024)?;
            batch.push(prediction.compare(&db, &key, &body, &digest)?);
        }
    }
    if apply {
        save(&mut db, &batch)?
    }
    println!("{}", serde_json::to_string(&batch)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replace_complete_batches_only() {
        let mut db = Connection::open_in_memory().unwrap();
        let batch = |day: i64| {
            (0..8)
                .map(|i| {
                    let archived = Time::from_timestamp(day * 86400, 0).unwrap();
                    let start = archived + Duration::days(1 + (i / 2) as i64);
                    PodValidation {
                        norad: SATS[i % 2].1,
                        archived,
                        epoch: archived,
                        start,
                        end: start + Duration::hours(3),
                        created: start + Duration::hours(4),
                        samples: 180,
                        rms_m: 30.,
                        p95_m: 40.,
                        max_m: 60.,
                        archive_sha256: String::new(),
                        product: String::new(),
                        product_sha256: String::new(),
                    }
                })
                .collect::<Vec<_>>()
        };
        save(&mut db, &batch(2)).unwrap();
        assert!(save(&mut db, &batch(3)[..7]).is_err());
        assert!(save(&mut db, &batch(1)).is_err());
        let mut bad = batch(4);
        bad.swap(0, 1);
        assert!(save(&mut db, &bad).is_err());
        assert_eq!(
            db.query_row("SELECT archive_ms FROM pod_validation", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            172800000
        );
    }
    #[test]
    fn nominal_only() {
        let s = r#"<UTC>UTC=2026-12-26T19:38:16.882787</UTC><X unit="m">7000000</X><Y unit="m">0</Y><Z unit="m">0</Z><Quality>NOMINAL</Quality>"#;
        assert_eq!(point(s).unwrap().0.timestamp_subsec_nanos(), 882787000);
        for bad in [
            s.replace("NOMINAL", "BAD"),
            s.replace("\"m\"", "\"km\""),
            s.replace("7000000", "NaN"),
            s.replace("UTC=", "TAI="),
            s.repeat(2),
        ] {
            assert!(point(&bad).is_err())
        }
    }
    #[test]
    fn listing() {
        let p = "AUX_RESORB/S1C_OPER_AUX_RESORB_OPOD_20261226";
        let key = format!("{p}T233109_V20261226T193817_20261226T231207.EOF");
        let s = format!("<IsTruncated>false</IsTruncated><Key>{key}</Key></ListBucketResult>");
        let d = "2026-12-26".parse().unwrap();
        assert_eq!(select(&s, p, d).unwrap(), key);
        for bad in [
            s.replace("false", "true"),
            s.replace("193817", "../abc"),
            s.replace("S1C", "S1D"),
        ] {
            assert!(select(&bad, p, d).is_err())
        }
    }
}
