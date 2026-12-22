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
        // Historical Decay displays also use a single unpadded hour.
        // Only pad that field. Validate all other columns as normal UTC.
        let padded;
        let value =
            if minute.len() == 18 && minute.as_bytes()[10] == b' ' && minute.as_bytes()[12] == b':'
            {
                padded = Value::String(format!("{}0{}", &minute[..11], &minute[11..]));
                &padded
            } else {
                value
            };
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

// Fixed labels only. A failed delivery never includes a raw example or an object id.
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum Issue {
    Norad,
    MessageTime,
    MessageType,
    Metadata,
    MissingEpoch,
    NonText,
    Blank,
    NonAscii,
    ZeroDate,
    Offset,
    UtcSuffix,
    SlashDate,
    OrdinalDate,
    Calendar,
    Numeric,
    Text,
    Other,
}
impl Issue {
    fn classify(field: &Field, row: &Value) -> Self {
        match field {
            Field::NoradCatId => Self::Norad,
            Field::MsgEpoch => Self::MessageTime,
            Field::MsgType => Self::MessageType,
            Field::DecayEpochMissing => Self::MissingEpoch,
            Field::DecayEpoch => Self::NonText,
            Field::DecayDate | Field::DecayMinute | Field::DecayEpochFormat => {
                let s = row["DECAY_EPOCH"].as_str().unwrap_or_default().trim();
                if s.is_empty() {
                    Self::Blank
                } else if !s.is_ascii() {
                    Self::NonAscii
                } else if s.starts_with("0000-") {
                    Self::ZeroDate
                } else if s.ends_with(" UTC") || s.ends_with(" GMT") {
                    Self::UtcSuffix
                } else if s.contains('/') {
                    Self::SlashDate
                } else if s.get(11..).is_some_and(|t| t.contains(['+', '-'])) {
                    Self::Offset
                } else if s.as_bytes().get(4) == Some(&b'-') && s.as_bytes().get(7) == Some(&b'-') {
                    Self::Calendar
                } else if s.as_bytes().get(4) == Some(&b'-')
                    && s.get(5..8)
                        .is_some_and(|d| d.bytes().all(|b| b.is_ascii_digit()))
                {
                    Self::OrdinalDate
                } else if s.bytes().all(|b| b.is_ascii_digit()) {
                    Self::Numeric
                } else if s.bytes().any(|b| b.is_ascii_alphabetic()) {
                    Self::Text
                } else {
                    Self::Other
                }
            }
            _ => Self::Metadata,
        }
    }
}

// A bounded suffix starting at the first rejected row, including valid rows.
pub(super) const DIAGNOSTIC_LIMIT: u32 = 200_000;
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Issues {
    pub(super) scanned: u32,
    pub(super) array_end: bool,
    counts: BTreeMap<Issue, u32>,
}
impl Issues {
    pub(super) fn reject(&mut self, field: &Field, row: &Value) {
        *self.counts.entry(Issue::classify(field, row)).or_default() += 1;
    }
}
pub(crate) fn safe_issues(value: &Value) -> Option<Value> {
    let issues = serde_json::from_value::<Issues>(value.clone()).ok()?;
    let total: u64 = issues.counts.values().copied().map(u64::from).sum();
    (issues.scanned <= DIAGNOSTIC_LIMIT
        && total > 0
        && total <= u64::from(issues.scanned)
        && issues.counts.values().all(|&n| n > 0))
    .then(|| serde_json::json!(issues))
}

// Only a completed fetch can advance the cursor. Round down to a whole second so
// overlap is harmless under the (NORAD, message epoch) revision key.
pub(super) fn incremental_path(db: &Connection) -> crate::Result<Option<String>> {
    let start: Option<String> = db.query_row(
        "SELECT max(started_at) FROM source_fetches
        WHERE source_id='space-track-decay' AND status IN ('ok','unchanged')",
        [],
        |r| r.get(0),
    )?;
    let Some(at) = start else { return Ok(None) };
    if !db.table_exists(None, "space_track_decay")? {
        return Err("missing prior decay history".into());
    }
    let (utc, _) = crate::utc::timestamp(&at)?;
    Ok(Some(format!(
        "decay/MSG_EPOCH/%3E{}%20{}/format/json",
        &utc[..10],
        &utc[11..19]
    )))
}
