//! Only an ordinal and a closed set of field names can leave the parser.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fmt;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Field {
    Title,
    Line1,
    Line2,
    Checksum1,
    Checksum2,
    IdMismatch,
    TlePair,
    Elements,
    OmmSystem,
    OmmEpoch,
    DuplicateId,
    SnapshotCount,
    NoradCatId,
    MsgEpoch,
    DecayEpoch,
    DecayEpochMissing,
    DecayEpochFormat,
    DecayDate,
    DecayMinute,
    MsgType,
    Window,
    EventRecord,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Location {
    record: usize,
    field: Field,
    #[serde(skip)]
    pub(super) decay_issues: Option<super::decay::Issues>,
}
impl Location {
    pub(super) fn new(record: usize, field: Field) -> Self {
        Self {
            record,
            field,
            decay_issues: None,
        }
    }
}
impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid record {} ({:?})", self.record, self.field)
    }
}
impl std::error::Error for Location {}

pub(crate) fn safe_location(value: &Value) -> Option<Value> {
    serde_json::from_value::<Location>(value.clone())
        .ok()
        .map(|v| json!(v))
}

// Classify only a failed parser result. SGP4 remains the authority on valid TLEs.
pub(super) fn tle(a: &str, b: &str) -> Field {
    for (s, header, line, checksum) in [
        (a, "1 ", Field::Line1, Field::Checksum1),
        (b, "2 ", Field::Line2, Field::Checksum2),
    ] {
        if !s.is_ascii() || s.len() != 69 || !s.starts_with(header) {
            return line;
        }
        let sum: u32 = s.as_bytes()[..68]
            .iter()
            .map(|&ch| match ch {
                b'0'..=b'9' => u32::from(ch - b'0'),
                b'-' => 1,
                _ => 0,
            })
            .sum();
        if s.as_bytes()[68] != b'0' + (sum % 10) as u8 {
            return checksum;
        }
    }
    if a[2..7] != b[2..7] {
        Field::IdMismatch
    } else {
        Field::TlePair
    }
}
