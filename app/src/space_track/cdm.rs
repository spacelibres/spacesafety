use crate::{Result, utc};
use rusqlite::{Transaction, params};
use serde::{
    Deserializer,
    de::{Error, SeqAccess, Visitor},
};
use serde_json::Value;
use std::{collections::HashSet, fmt};

struct Object {
    norad: Option<u32>,
    name: Option<String>,
    kind: Option<String>,
    rcs: Option<String>,
    exclusion_km: Option<f64>,
}
struct Message {
    id: String,
    created: Option<String>,
    tca: String,
    range_km: Option<f64>,
    pc: Option<f64>,
    emergency: bool,
    first: Object,
    second: Object,
}
pub(super) fn text(v: &Value) -> Result<Option<String>> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if s.trim().is_empty() || s.trim().eq_ignore_ascii_case("null") => {
            Ok(None)
        }
        Value::String(s) => Ok(Some(s.trim().into())),
        Value::Number(n) => Ok(Some(n.to_string())),
        _ => Err("invalid scalar".into()),
    }
}
fn number(v: &Value) -> Result<Option<f64>> {
    let n = text(v)?.map(|s| s.parse::<f64>()).transpose()?;
    if n.is_some_and(|n| !n.is_finite() || n < 0.) {
        return Err("invalid measurement".into());
    }
    Ok(n)
}
pub(super) fn stamp(v: &Value) -> Result<Option<String>> {
    text(v)?
        .map(|s| {
            let (iso, _) = utc::timestamp(&s)?;
            Ok(if iso.contains('.') {
                iso
            } else {
                format!("{}.000Z", &iso[..19])
            })
        })
        .transpose()
}
impl Message {
    fn parse(row: Value) -> Result<Self> {
        let object = |i: u8| -> Result<Object> {
            let norad = text(&row[format!("SAT_{i}_ID")])?
                .map(|s| s.parse::<u32>())
                .transpose()?;
            if norad == Some(0) {
                return Err("invalid object".into());
            }
            Ok(Object {
                norad,
                name: text(&row[format!("SAT_{i}_NAME")])?,
                kind: text(&row[format!("SAT{i}_OBJECT_TYPE")])?,
                rcs: text(&row[format!("SAT{i}_RCS")])?,
                exclusion_km: number(&row[format!("SAT_{i}_EXCL_VOL")])?,
            })
        };
        let pc = number(&row["PC"])?;
        if pc.is_some_and(|p| p > 1.) {
            return Err("invalid probability".into());
        }
        let emergency = match text(&row["EMERGENCY_REPORTABLE"])?.as_deref() {
            Some("Y") => true,
            Some("N") | None => false,
            _ => return Err("invalid flag".into()),
        };
        Ok(Self {
            id: text(&row["CDM_ID"])?.ok_or("missing id")?,
            created: stamp(&row["CREATED"])?,
            tca: stamp(&row["TCA"])?.ok_or("missing TCA")?,
            range_km: number(&row["MIN_RNG"])?.map(|m| m / 1000.),
            pc,
            emergency,
            first: object(1)?,
            second: object(2)?,
        })
    }
}
pub(super) struct Batch(Vec<Message>);
struct Rows;
impl<'de> Visitor<'de> for Rows {
    type Value = Batch;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("CDM array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Batch, A::Error> {
        let mut rows = Vec::new();
        let mut ids = HashSet::new();
        while let Some(row) = seq.next_element::<Value>()? {
            let msg = Message::parse(row).map_err(A::Error::custom)?;
            if rows.len() >= 50000 || !ids.insert(msg.id.clone()) {
                return Err(A::Error::custom("invalid batch"));
            }
            rows.push(msg)
        }
        if rows.is_empty() {
            return Err(A::Error::custom("empty CDM"));
        }
        Ok(Batch(rows))
    }
}
impl Batch {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }
    pub(super) fn parse(raw: &[u8]) -> Result<Self> {
        let mut de = serde_json::Deserializer::from_slice(raw);
        let batch = de.deserialize_seq(Rows)?;
        de.end()?;
        Ok(batch)
    }
    pub(super) fn write(&self, tx: &Transaction) -> Result<usize> {
        tx.execute_batch(include_str!("cdm.sql"))?;
        let mut stmt=tx.prepare("INSERT INTO space_track_cdm_public(cdm_id,created,tca,min_range_km,pc,emergency,sat1_norad,sat1_name,sat1_object_type,sat1_rcs,sat1_excl_vol_km,sat2_norad,sat2_name,sat2_object_type,sat2_rcs,sat2_excl_vol_km)
        VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(cdm_id) DO UPDATE SET
        created=excluded.created,tca=excluded.tca,min_range_km=excluded.min_range_km,pc=excluded.pc,emergency=excluded.emergency,
        sat1_norad=excluded.sat1_norad,sat1_name=excluded.sat1_name,sat1_object_type=excluded.sat1_object_type,sat1_rcs=excluded.sat1_rcs,sat1_excl_vol_km=excluded.sat1_excl_vol_km,
        sat2_norad=excluded.sat2_norad,sat2_name=excluded.sat2_name,sat2_object_type=excluded.sat2_object_type,sat2_rcs=excluded.sat2_rcs,sat2_excl_vol_km=excluded.sat2_excl_vol_km")?;
        for m in &self.0 {
            m.insert(&mut stmt)?;
        }
        Ok(self.0.len())
    }
}

impl Message {
    fn insert(&self, stmt: &mut rusqlite::Statement) -> Result<()> {
        let m = self;
        let (a, b) = (&m.first, &m.second);
        stmt.execute(params![
            m.id,
            m.created,
            m.tca,
            m.range_km,
            m.pc,
            m.emergency,
            a.norad,
            a.name,
            a.kind,
            a.rcs,
            a.exclusion_km,
            b.norad,
            b.name,
            b.kind,
            b.rcs,
            b.exclusion_km
        ])?;

        Ok(())
    }
}
pub(crate) fn archive_row(row: Value, stmt: &mut rusqlite::Statement) -> Result<()> {
    Message::parse(row)?.insert(stmt)
}
