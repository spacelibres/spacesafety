//! The Decay feed allows a nullable text epoch. TIP uses a mandatory datetime.
use super::{cdm::stamp, fault::Field};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::Value;

#[derive(Debug)]
pub(super) enum Epoch {
    Unknown,
    Day(String),
    Minute(String),
    Instant(String),
}

impl Epoch {
    pub(super) fn parse(row: &Value) -> Result<Self, Field> {
        let value = row.get("DECAY_EPOCH").ok_or(Field::DecayEpochMissing)?;
        if value.is_null() {
            return Ok(Self::Unknown);
        }
        let raw = value.as_str().ok_or(Field::DecayEpoch)?.trim();
        if !raw.is_ascii() || raw.is_empty() {
            return Err(Field::DecayEpochFormat);
        }
        if raw.len() == 10 {
            // Supply a time only to the calendar validator, never to the stored value.
            crate::utc::timestamp(&format!("{raw}T00:00:00")).map_err(|_| Field::DecayDate)?;
            return Ok(Self::Day(raw.to_owned()));
        }
        let minute = raw.strip_suffix('Z').unwrap_or(raw);
        if minute.len() == 16 {
            let (iso, _) =
                crate::utc::timestamp(&format!("{minute}:00")).map_err(|_| Field::DecayMinute)?;
            return Ok(Self::Minute(format!("{}Z", &iso[..16])));
        }
        stamp(value)
            .ok()
            .flatten()
            .map(Self::Instant)
            .ok_or(Field::DecayEpochFormat)
    }
    pub(super) fn stored(self) -> String {
        match self {
            Self::Unknown => String::new(), // Legacy SQLite column is NOT NULL.
            Self::Day(s) | Self::Minute(s) | Self::Instant(s) => s,
        }
    }
}

#[derive(Serialize)]
pub(super) struct Precision {
    day: u32,
    minute: u32,
    timestamp: u32,
    unknown: u32,
}
impl Precision {
    // Count deduplicated incoming messages before publishing. Keep the main
    // database write transaction independent of the size of this scan.
    pub(super) fn staged(db: &Connection) -> rusqlite::Result<Self> {
        db.query_row(
            "SELECT count(*) FILTER (WHERE length(decay_epoch)=10),
        count(*) FILTER (WHERE length(decay_epoch)=17),
        count(*) FILTER (WHERE length(decay_epoch)>17),
        count(*) FILTER (WHERE decay_epoch='') FROM temp.st_stage",
            [],
            |r| {
                Ok(Self {
                    day: r.get(0)?,
                    minute: r.get(1)?,
                    timestamp: r.get(2)?,
                    unknown: r.get(3)?,
                })
            },
        )
    }
}
