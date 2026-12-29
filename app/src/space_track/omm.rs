//! Stream current Space-Track GP JSON. Keep propagation values independent of the
//! optional fixed-width representation, which cannot encode every catalogue ID.
use super::{
    cdm::text,
    fault::{Field, Location},
};
use crate::Result;
use rusqlite::{Connection, Statement, Transaction, params};
use serde::{
    Deserializer,
    de::{Error, SeqAccess, Visitor},
};
use serde_json::Value;
use spacesafety_gp::{
    Elements, MeanElements,
    chrono::{DateTime, SecondsFormat, Utc},
};
use std::{fmt, io::Read};

pub(super) const PATH: &str = concat!(
    "gp/decay_date/null-val/epoch/%3Enow-10/predicates/",
    "NORAD_CAT_ID,OBJECT_NAME,EPOCH,CENTER_NAME,REF_FRAME,TIME_SYSTEM,MEAN_ELEMENT_THEORY,",
    "CLASSIFICATION_TYPE,EPHEMERIS_TYPE,MEAN_MOTION,ECCENTRICITY,INCLINATION,RA_OF_ASC_NODE,",
    "ARG_OF_PERICENTER,MEAN_ANOMALY,BSTAR,TLE_LINE1,TLE_LINE2/format/json"
);
const COLUMNS:&str="(norad_id INTEGER PRIMARY KEY,epoch TEXT NOT NULL,motion REAL NOT NULL,eccentricity REAL NOT NULL,
 inclination REAL NOT NULL,raan REAL NOT NULL,argp REAL NOT NULL,anomaly REAL NOT NULL,ephemeris INTEGER NOT NULL,bstar REAL NOT NULL)";

pub(super) struct Record {
    name: String,
    pub(super) elements: MeanElements,
}
impl Record {
    pub(super) fn parse(row: &Value) -> std::result::Result<Self, Field> {
        let scalar = |key: &str| text(&row[key]).ok().flatten();
        let id = scalar("NORAD_CAT_ID")
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|i| (1..=999_999_999).contains(i))
            .ok_or(Field::NoradCatId)?;
        let name = text(&row["OBJECT_NAME"])
            .map_err(|_| Field::Title)?
            .unwrap_or_default();
        if name.len() > 256 || name.chars().any(char::is_control) {
            return Err(Field::Title);
        }
        for (key, expected) in [
            ("CENTER_NAME", "EARTH"),
            ("REF_FRAME", "TEME"),
            ("TIME_SYSTEM", "UTC"),
            ("MEAN_ELEMENT_THEORY", "SGP4"),
            ("CLASSIFICATION_TYPE", "U"),
            ("EPHEMERIS_TYPE", "0"),
        ] {
            if scalar(key).as_deref() != Some(expected) {
                return Err(Field::OmmSystem);
            }
        }
        let epoch = scalar("EPOCH")
            .and_then(|s| crate::utc::timestamp(&s).ok())
            .and_then(|v| v.0.parse::<DateTime<Utc>>().ok())
            .ok_or(Field::OmmEpoch)?;
        let number = |key: &str| {
            scalar(key)
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .ok_or(Field::Elements)
        };
        let e = MeanElements {
            norad_id: id.into(),
            epoch,
            mean_motion_rev_per_day: number("MEAN_MOTION")?,
            eccentricity: number("ECCENTRICITY")?,
            inclination_deg: number("INCLINATION")?,
            raan_deg: number("RA_OF_ASC_NODE")?,
            arg_perigee_deg: number("ARG_OF_PERICENTER")?,
            mean_anomaly_deg: number("MEAN_ANOMALY")?,
            ephemeris_type: 0,
            bstar: number("BSTAR")?,
        };
        if !(0.0..1.0).contains(&e.eccentricity)
            || !(0.0..=180.).contains(&e.inclination_deg)
            || e.mean_motion_rev_per_day <= 0.
            || e.mean_motion_rev_per_day > 20.
            || ![e.raan_deg, e.arg_perigee_deg, e.mean_anomaly_deg]
                .iter()
                .all(|v| (0.0..=360.).contains(v))
        {
            return Err(Field::Elements);
        }
        Ok(Self { name, elements: e })
    }
    pub(super) fn lines<'a>(&self, row: &'a Value) -> Option<(&'a str, &'a str)> {
        let (a, b) = (row["TLE_LINE1"].as_str()?, row["TLE_LINE2"].as_str()?);
        if !a.is_ascii() || !b.is_ascii() || a.len() != 69 || b.len() != 69 {
            return None;
        }
        let data = Elements::from_tle(None, a.as_bytes(), b.as_bytes()).ok()?;
        let t = MeanElements::from(&data);
        let e = &self.elements;
        // A TLE epoch has 8 fractional digits of day (0.864 ms). Allow one tick
        // plus microsecond rounding, never mix epochs or orbital planes.
        (t.norad_id == e.norad_id
            && t.epoch.signed_duration_since(e.epoch).abs()
                <= spacesafety_gp::chrono::Duration::milliseconds(1)
            && t.ephemeris_type == e.ephemeris_type
            && (t.mean_motion_rev_per_day - e.mean_motion_rev_per_day).abs() <= 1.1e-8
            && (t.eccentricity - e.eccentricity).abs() <= 1.1e-7
            && (t.bstar - e.bstar).abs() <= e.bstar.abs() * 1.1e-4 + 1e-13
            && [
                (t.inclination_deg, e.inclination_deg),
                (t.raan_deg, e.raan_deg),
                (t.arg_perigee_deg, e.arg_perigee_deg),
                (t.mean_anomaly_deg, e.mean_anomaly_deg),
            ]
            .iter()
            .all(|(x, y)| (x - y).abs() <= 1.1e-4))
        .then_some((a, b))
    }
    fn insert(
        &self,
        row: &Value,
        head: &mut Statement<'_>,
        values: &mut Statement<'_>,
    ) -> rusqlite::Result<()> {
        let e = &self.elements;
        let epoch = e.epoch.to_rfc3339_opts(SecondsFormat::Nanos, true);
        let (a, b) = self.lines(row).unwrap_or_default();
        head.execute(params![e.norad_id as i64, self.name, epoch, a, b])?;
        values.execute(params![
            e.norad_id as i64,
            epoch,
            e.mean_motion_rev_per_day,
            e.eccentricity,
            e.inclination_deg,
            e.raan_deg,
            e.arg_perigee_deg,
            e.mean_anomaly_deg,
            e.ephemeris_type,
            e.bstar
        ])?;
        Ok(())
    }
}
struct Rows<'a> {
    export: bool,
    db: &'a Connection,
    fault: &'a mut Option<Location>,
}
impl<'de> Visitor<'de> for Rows<'_> {
    type Value = usize;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("GP JSON array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<usize, A::Error> {
        let mut head = self
            .db
            .prepare("INSERT INTO temp.st_stage VALUES(?,?,?,?,?,'')")
            .map_err(Error::custom)?;
        let mut values = self
            .db
            .prepare("INSERT INTO temp.st_omm VALUES(?,?,?,?,?,?,?,?,?,?)")
            .map_err(Error::custom)?;
        let mut n = 0;
        let mut capture = if self.export {
            Some(
                self.db
                    .prepare("UPDATE temp.omm_targets SET raw=?1 WHERE norad=?2")
                    .map_err(Error::custom)?,
            )
        } else {
            None
        };
        loop {
            let (row, raw) = if self.export {
                let Some(raw) = seq.next_element::<Box<serde_json::value::RawValue>>()? else {
                    break;
                };
                if raw.get().len() > 65536
                    || raw.get().to_ascii_uppercase().contains("CCSDS_OCM_VERS")
                {
                    return Err(Error::custom("invalid OMM record"));
                }
                (
                    serde_json::from_str(raw.get())
                        .map_err(|_| Error::custom("invalid GP JSON"))?,
                    Some(raw),
                )
            } else {
                let Some(row) = seq.next_element::<Value>()? else {
                    break;
                };
                (row, None)
            };
            n += 1;
            let mut invalid = |field| {
                *self.fault = Some(Location::new(n, field));
                A::Error::custom("invalid GP")
            };
            let parsed = Record::parse(&row).map_err(&mut invalid)?;
            if let (Some(stmt), Some(raw)) = (&mut capture, raw) {
                if row.as_object().is_none_or(|obj| {
                    obj.iter().any(|(key, value)| {
                        value.is_object()
                            || value.is_array()
                            || [key.as_str(), value.as_str().unwrap_or_default()]
                                .iter()
                                .any(|s| {
                                    let s = s.to_ascii_uppercase();
                                    ["CCSDS_OCM_VERS", "TRAJ_START", "TRAJ_REF_FRAME", "<OCM"]
                                        .iter()
                                        .any(|needle| s.contains(needle))
                                })
                    })
                }) {
                    return Err(Error::custom("invalid OMM fields"));
                }
                stmt.execute(params![raw.get(), parsed.elements.norad_id as i64])
                    .map_err(|_| Error::custom("OMM capture failed"))?;
            }
            if let Err(err) = parsed.insert(&row, &mut head, &mut values) {
                if err.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
                    return Err(invalid(Field::DuplicateId));
                }
                return Err(A::Error::custom("GP staging failed"));
            }
        }
        Ok(n)
    }
}
pub(super) fn read(db: &Connection, reader: impl Read, export: bool) -> Result<usize> {
    db.execute_batch(&format!("CREATE TEMP TABLE st_omm{COLUMNS}"))?;
    let mut parser = serde_json::Deserializer::from_reader(reader);
    let mut fault = None;
    let result = (&mut parser).deserialize_seq(Rows {
        db,
        fault: &mut fault,
        export,
    });
    if let Some(e) = fault {
        return Err(e.into());
    }
    let n = result?;
    parser.end()?;
    Ok(n)
}
pub(super) fn publish(tx: &Transaction) -> Result<()> {
    if tx.table_exists(Some("temp"), "st_omm")? {
        tx.execute_batch(&format!("CREATE TABLE IF NOT EXISTS space_track_omm{COLUMNS};
 INSERT INTO space_track_omm SELECT s.* FROM temp.st_omm s JOIN space_track_gp g USING(norad_id,epoch)
 WHERE true ON CONFLICT(norad_id) DO UPDATE SET epoch=excluded.epoch,motion=excluded.motion,
 eccentricity=excluded.eccentricity,inclination=excluded.inclination,raan=excluded.raan,argp=excluded.argp,
 anomaly=excluded.anomaly,ephemeris=excluded.ephemeris,bstar=excluded.bstar
 WHERE (epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar)
 IS NOT (excluded.epoch,excluded.motion,excluded.eccentricity,excluded.inclination,excluded.raan,excluded.argp,excluded.anomaly,excluded.ephemeris,excluded.bstar);"))?;
    }
    if tx.table_exists(None, "space_track_omm")? {
        tx.execute("DELETE FROM space_track_omm WHERE NOT EXISTS(SELECT 1 FROM space_track_gp g WHERE g.norad_id=space_track_omm.norad_id AND g.epoch=space_track_omm.epoch)",[])?;
    }
    Ok(())
}
#[cfg(test)]
pub(super) mod tests;
