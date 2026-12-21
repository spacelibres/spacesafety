use crate::{Result, public::Source, utc::timestamp};
use serde_json::{Value, json};
use std::collections::BTreeMap;
fn millis(v: &Value) -> Option<i64> {
    let iso = v.as_str()?;
    iso.ends_with('Z')
        .then(|| timestamp(iso).ok().map(|(_, ms)| ms))?
}
fn id(v: &Value) -> Option<i64> {
    v.as_i64()
        .filter(|i| (1..=9_007_199_254_740_991).contains(i))
}
fn radio(r: &Value, now: i64) -> Option<(i64, Value)> {
    let key = id(&r["id"])?;
    let norad = id(&r["norad_cat_id"])?;
    let station = id(&r["ground_station"])?;
    let (start, at) = (millis(&r["start"])?, millis(&r["end"])?);
    if r["status"] != "good" || start >= at || at > now {
        return None;
    }
    let frames = r["demoddata"]
        .as_array()?
        .iter()
        .filter(|d| d["payload_demod"].as_str().is_some_and(|s| !s.is_empty()))
        .count();
    if frames == 0 {
        return None;
    }
    let title = r["tle0"].as_str().unwrap_or_default();
    let name: String = title
        .strip_prefix('0')
        .filter(|s| s.starts_with(char::is_whitespace))
        .unwrap_or(title)
        .trim()
        .chars()
        .take(80)
        .collect();
    Some((
        key,
        json!({"id":key,"norad":norad,"station":station,"start":start,"at":at,"name":name,"frames":frames}),
    ))
}
fn solar(r: &Value, now: i64) -> Option<(i64, Value)> {
    let at = millis(&r["time_tag"])?;
    let satellite = id(&r["satellite"])?;
    let flux = r["flux"].as_f64()?;
    let clean = |flag: &str| r[flag].is_null() || r[flag] == false || r[flag].as_f64() == Some(0.);
    if at > now
        || at <= now - 86_400_000
        || r["energy"] != "0.1-0.8nm"
        || flux <= 0.
        || !flux.is_finite()
        || !clean("electron_contaminaton")
        || !clean("electron_contamination")
    {
        return None;
    }
    Some((at, json!({"at":at,"satellite":satellite,"flux":flux})))
}
pub(crate) fn parse(source: Source, bytes: &[u8], now: i64) -> Result<Vec<Value>> {
    let rows: Vec<Value> = serde_json::from_slice(bytes)?;
    let mut unique = BTreeMap::new();
    for row in &rows {
        let record = match source {
            Source::Radio => radio(row, now),
            Source::Solar => solar(row, now),
            _ => return Err("not an observation feed".into()),
        };
        if let Some((id, value)) = record {
            unique.insert(id, value);
        }
    }
    let mut out: Vec<Value> = unique.into_values().collect();
    out.sort_by_key(|r| std::cmp::Reverse(r["at"].as_i64()));
    out.truncate(if source == Source::Radio { 25 } else { 1440 });
    if out.is_empty() {
        return Err("no valid observations".into());
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn solar_energy_quality_and_time() {
        let valid = json!({"time_tag":"1970-01-02T00:00:00Z","satellite":18,"flux":1e-5,"energy":"0.1-0.8nm"});
        let mut rows = vec![valid.clone(), valid.clone()];
        for (key, val) in [
            ("energy", json!("0.05-0.4nm")),
            ("electron_contaminaton", json!(true)),
            ("electron_contamination", json!(1)),
            ("flux", json!(0)),
            ("time_tag", json!("1970-01-02T00:00:01Z")),
            ("time_tag", json!("1970-01-01T00:00:00Z")),
        ] {
            let mut bad = valid.clone();
            bad[key] = val;
            assert!(solar(&bad, 86400000).is_none());
            rows.push(bad)
        }
        assert_eq!(
            parse(Source::Solar, &serde_json::to_vec(&rows).unwrap(), 86400000)
                .unwrap()
                .len(),
            1
        );
    }
    #[test]
    fn only_completed_radio_with_frames() {
        let mut r = json!({"id":3,"ground_station":1,"norad_cat_id":25544,"tle0":"0 ISS","status":"good","start":"1970-01-01T00:00:00Z","end":"1970-01-01T00:00:01Z","demoddata":[{},{"payload_demod":"ok"}]});
        assert!(radio(&r, 500).is_none());
        let (_, out) = radio(&r, 1000).unwrap();
        assert_eq!(out["name"], "ISS");
        assert_eq!(out["frames"], 1);
        r["demoddata"] = json!([]);
        assert!(radio(&r, 1000).is_none());
    }
}
