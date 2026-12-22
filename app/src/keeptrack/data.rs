//! Only projected fields enter the archive or SQLite. Unknown upstream fields are discarded.
use super::{Group, Result};
use rusqlite::{Transaction, params};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

#[derive(Deserialize)]
#[serde(untagged)]
enum Identifier {
    Number(i64),
    Text(String),
}
fn number<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<i64, D::Error> {
    match Identifier::deserialize(d)? {
        Identifier::Number(n) => Ok(n),
        Identifier::Text(s) => s.parse().map_err(serde::de::Error::custom),
    }
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Encounter {
    #[serde(alias = "ID", deserialize_with = "number")]
    id: i64,
    #[serde(alias = "SAT1", deserialize_with = "number")]
    sat1_norad: i64,
    #[serde(alias = "SAT2", deserialize_with = "number")]
    sat2_norad: i64,
    #[serde(alias = "SAT1_NAME")]
    sat1_name: Option<String>,
    #[serde(alias = "SAT2_NAME")]
    sat2_name: Option<String>,
    #[serde(alias = "SAT1_STATUS")]
    sat1_status: Option<String>,
    #[serde(alias = "SAT2_STATUS")]
    sat2_status: Option<String>,
    #[serde(alias = "SAT1_AGE_OF_TLE")]
    sat1_tle_age_days: Option<f64>,
    #[serde(alias = "SAT2_AGE_OF_TLE")]
    sat2_tle_age_days: Option<f64>,
    #[serde(alias = "TOCA")]
    tca: Option<String>,
    #[serde(alias = "MIN_RNG")]
    min_range_km: Option<f64>,
    #[serde(alias = "REL_SPEED")]
    rel_speed_km_s: Option<f64>,
    #[serde(alias = "MAX_PROB")]
    max_prob: Option<f64>,
    #[serde(alias = "DILUTION_THRESHOLD")]
    dilution_threshold: Option<f64>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Reentry {
    #[serde(deserialize_with = "number")]
    norad_id: i64,
    name: Option<String>,
    decay_epoch: Option<String>,
    window_hours: Option<f64>,
    msg_epoch: Option<String>,
    lat: Option<f64>,
    lon: Option<f64>,
    #[serde(alias = "incl")]
    inclination_deg: Option<f64>,
    direction: Option<String>,
    #[serde(default)]
    high_interest: bool,
}
#[derive(Deserialize, Serialize)]
pub(super) struct Annual {
    year: i64,
    launches: i64,
    successes: i64,
    failures: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    vehicle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    site: Option<String>,
}
#[derive(Deserialize, Serialize)]
pub(super) struct Month {
    ym: String,
    launches: i64,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Stats {
    years: Vec<Annual>,
    by_vehicle: Vec<Annual>,
    by_site: Vec<Annual>,
    by_month: Vec<Month>,
}
#[derive(Serialize)]
pub(super) struct Launch {
    id: String,
    name: Option<String>,
    net: Option<String>,
    status: Option<String>,
    vehicle: Option<String>,
    pad: Option<String>,
}
#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Batch {
    Encounters(Vec<Encounter>),
    Reentries(Vec<Reentry>),
    Stats(Stats),
    Upcoming(Vec<Launch>),
    Metrics(BTreeMap<String, i64>),
}
fn rows<T: DeserializeOwned>(bytes: Vec<u8>) -> Result<Vec<T>> {
    let items = serde_json::from_slice::<Vec<T>>(&bytes)?;
    if items.is_empty() {
        return Err("empty feed".into());
    }
    Ok(items)
}
fn field(v: &Value) -> Result<Option<String>> {
    Ok(serde_json::from_value(v.clone())?)
}
fn quantity(v: &Value) -> Result<i64> {
    v.as_i64()
        .filter(|n| *n >= 0)
        .ok_or_else(|| "invalid metric".into())
}
fn norad_total(v: &Value) -> Result<i64> {
    if !v.is_object() {
        return quantity(v);
    }
    let orbiting = quantity(&v["orbiting"])?;
    let reentered = quantity(&v["reentered"])?;
    let total = quantity(&v["total"])?;
    if orbiting.checked_add(reentered) != Some(total) {
        return Err("inconsistent NORAD counts".into());
    }
    Ok(total)
}
impl Group {
    pub(super) fn collect(
        self,
        mut get: impl FnMut(&'static str) -> Result<Vec<u8>>,
    ) -> Result<Batch> {
        Ok(match self {
            Self::Catalogue => return Err("catalogue requires streaming".into()),
            Self::Conjunctions => {
                let mut items = rows::<Encounter>(get("socrates/latest")?)?;
                for e in &mut items {
                    if e.id <= 0
                        || e.sat1_norad <= 0
                        || e.sat2_norad <= 0
                        || e.sat1_norad == e.sat2_norad
                        || e.min_range_km.is_some_and(|n| n < 0.)
                        || e.rel_speed_km_s.is_some_and(|n| n < 0.)
                    {
                        return Err("invalid encounter".into());
                    }
                    e.max_prob = e.max_prob.filter(|p| (0.0..1.0).contains(p));
                }
                Batch::Encounters(items)
            }
            Self::Reentries => {
                let items = rows::<Reentry>(get("reentries")?)?;
                for e in &items {
                    if e.norad_id <= 0
                        || e.window_hours.is_some_and(|n| n < 0.)
                        || e.lat.is_some_and(|n| n.abs() > 90.)
                        || e.lon.is_some_and(|n| !(-180.0..=360.0).contains(&n))
                        || e.inclination_deg
                            .is_some_and(|n| !(0.0..=180.0).contains(&n))
                    {
                        return Err("invalid reentry".into());
                    }
                }
                Batch::Reentries(items)
            }
            Self::Launches => Batch::Stats(Stats {
                years: rows(get("launch-history/years")?)?,
                by_vehicle: rows(get("launch-history/by-vehicle")?)?,
                by_site: rows(get("launch-history/by-site")?)?,
                by_month: rows(get("launch-history/months")?)?,
            }),
            Self::Upcoming => {
                let mut items = vec![];
                for r in rows::<Value>(get("launches")?)? {
                    let id = match &r["id"] {
                        Value::String(s) if !s.trim().is_empty() => s.clone(),
                        n if n.is_u64() => n.to_string(),
                        _ => return Err("invalid launch id".into()),
                    };
                    let status = &r["status"];
                    items.push(Launch {
                        id,
                        name: field(&r["name"])?,
                        net: field(&r["net"])?,
                        status: field(if status.is_object() {
                            &status["abbrev"]
                        } else {
                            status
                        })?,
                        vehicle: field(&r["rocket"]["configuration"]["name"])?,
                        pad: field(&r["pad"]["name"])?,
                    });
                }
                Batch::Upcoming(items)
            }
            Self::Metrics => {
                let mut metrics = BTreeMap::new();
                for (key, path) in [
                    ("activePayloads", "metrics/active/count"),
                    ("inactivePayloads", "metrics/inactive/count"),
                    ("payloads", "metrics/payload/count"),
                    ("debris", "metrics/debris/count"),
                ] {
                    let v: Value = serde_json::from_slice(&get(path)?)?;
                    metrics.insert(key.into(), quantity(&v["count"])?);
                }
                let health: Value = serde_json::from_slice(&get("health")?)?;
                for key in [
                    "totalSatellites",
                    "noradSatellites",
                    "orbitingSatellites",
                    "reenteredSatellites",
                ] {
                    let count = if key == "noradSatellites" {
                        norad_total(&health[key])?
                    } else {
                        quantity(&health[key])?
                    };
                    metrics.insert(key.into(), count);
                }
                Batch::Metrics(metrics)
            }
        })
    }
}
impl Batch {
    pub(super) fn replace(&self, tx: &Transaction, at: &str) -> Result<usize> {
        let mut n = 0;
        match self {
            Self::Encounters(items) => {
                tx.execute("DELETE FROM keeptrack_conjunction", [])?;
                let mut insert=tx.prepare("INSERT INTO keeptrack_conjunction(id,sat1_norad,sat1_name,sat1_status,sat2_norad,sat2_name,sat2_status,sat1_tle_age_d,sat2_tle_age_d,tca,min_range_km,rel_speed_kms,max_prob,fetched_at) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)")?;
                for e in items {
                    n += insert.execute(params![
                        e.id,
                        e.sat1_norad,
                        e.sat1_name,
                        e.sat1_status,
                        e.sat2_norad,
                        e.sat2_name,
                        e.sat2_status,
                        e.sat1_tle_age_days,
                        e.sat2_tle_age_days,
                        e.tca,
                        e.min_range_km,
                        e.rel_speed_km_s,
                        e.max_prob,
                        at
                    ])?;
                }
            }
            Self::Reentries(items) => {
                tx.execute("DELETE FROM keeptrack_reentry", [])?;
                let mut insert=tx.prepare("INSERT INTO keeptrack_reentry(norad_id,name,decay_epoch,window_hours,msg_epoch,lat,lon,inclination_deg,direction,high_interest,fetched_at) VALUES(?,?,?,?,?,?,?,?,?,?,?)")?;
                for e in items {
                    n += insert.execute(params![
                        e.norad_id,
                        e.name,
                        e.decay_epoch,
                        e.window_hours,
                        e.msg_epoch,
                        e.lat,
                        e.lon,
                        e.inclination_deg,
                        e.direction,
                        e.high_interest,
                        at
                    ])?;
                }
            }
            Self::Stats(s) => {
                tx.execute("DELETE FROM keeptrack_launch_stat", [])?;
                let mut insert=tx.prepare("INSERT INTO keeptrack_launch_stat(kind,key1,key2,launches,successes,failures,fetched_at) VALUES(?,?,?,?,?,?,?)")?;
                let mut years = HashSet::new();
                for (kind, group) in [
                    ("year", &s.years),
                    ("vehicle", &s.by_vehicle),
                    ("site", &s.by_site),
                ] {
                    for e in group {
                        let key = match kind {
                            "vehicle" => e.vehicle.as_deref(),
                            "site" => e.site.as_deref(),
                            _ => None,
                        };
                        if !(1900..=9999).contains(&e.year)
                            || e.launches < 0
                            || e.successes < 0
                            || e.failures < 0
                            || e.successes > e.launches
                            || e.failures > e.launches
                            || (kind == "year" && !years.insert(e.year))
                            || (kind != "year" && key.is_none_or(|s| s.trim().is_empty()))
                        {
                            return Err("invalid statistic".into());
                        }
                        n += insert.execute(params![
                            kind,
                            e.year.to_string(),
                            key,
                            e.launches,
                            e.successes,
                            e.failures,
                            at
                        ])?;
                    }
                }
                let mut months = HashSet::new();
                for m in &s.by_month {
                    if m.ym.trim().is_empty() || m.launches < 0 || !months.insert(&m.ym) {
                        return Err("invalid month".into());
                    }
                    n += insert.execute(params![
                        "month",
                        m.ym,
                        None::<String>,
                        m.launches,
                        None::<i64>,
                        None::<i64>,
                        at
                    ])?;
                }
            }
            Self::Upcoming(items) => {
                tx.execute("DELETE FROM keeptrack_upcoming_launch", [])?;
                let mut insert=tx.prepare("INSERT INTO keeptrack_upcoming_launch(id,name,net,status,vehicle,pad,fetched_at) VALUES(?,?,?,?,?,?,?)")?;
                for e in items {
                    n += insert
                        .execute(params![e.id, e.name, e.net, e.status, e.vehicle, e.pad, at])?;
                }
            }
            Self::Metrics(items) => {
                tx.execute("DELETE FROM keeptrack_metrics", [])?;
                for (name, value) in items {
                    n += tx.execute(
                        "INSERT INTO keeptrack_metrics(name,value,fetched_at) VALUES(?,?,?)",
                        params![name, value, at],
                    )?;
                }
            }
        }
        Ok(n)
    }
}
