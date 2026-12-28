use super::Time;
use crate::Result;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// One historical comparison window. All distances are geocentric position residual magnitudes.
#[derive(Debug, Serialize, Deserialize)]
pub struct PodValidation {
    pub norad: u32,
    pub archived: Time,
    pub epoch: Time,
    pub archive_sha256: String,
    pub product: String,
    pub product_sha256: String,
    pub created: Time,
    pub start: Time,
    pub end: Time,
    pub samples: usize,
    pub rms_m: f64,
    pub p95_m: f64,
    pub max_m: f64,
}

pub(super) fn read(db: &Connection, at: Time) -> Result<Vec<PodValidation>> {
    if !db.table_exists(None, "pod_validation")? {
        return Ok(vec![]);
    }
    let json:Option<String>=db.query_row("SELECT report FROM pod_validation WHERE id=1 AND available_ms<=?1 AND length(report)<=32768",[at.timestamp_millis()],|r|r.get(0)).optional()?;
    match json {
        Some(s) => Ok(serde_json::from_str(&s)?),
        None => Ok(vec![]),
    }
}

#[test]
fn no_future_product() {
    let db = Connection::open_in_memory().unwrap();
    let at = Time::from_timestamp_millis(5000).unwrap();
    assert!(read(&db, at).unwrap().is_empty());
    db.execute_batch("CREATE TABLE pod_validation(id,available_ms,report);INSERT INTO pod_validation VALUES(1,5001,'invalid')").unwrap();
    assert!(read(&db, at).unwrap().is_empty());
    assert!(read(&db, Time::from_timestamp_millis(5001).unwrap()).is_err());
}
