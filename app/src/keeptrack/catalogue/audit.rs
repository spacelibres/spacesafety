//! Aggregate bulk input before identity filtering and deduplication.
use super::Record;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use spacesafety::catalogue::CATALOGUE_FIELDS;
use std::collections::BTreeMap;

const LIMIT: usize = 128;
#[derive(Default, Serialize)]
struct Counts {
    seen: u64,
    nonempty: u64,
    skipped_identity: u64,
    parsed_empty: u64,
}
impl Counts {
    fn observe(&mut self, v: &Value) -> bool {
        self.seen += 1;
        let present = match v {
            Value::Null => false,
            Value::String(s) => !s.trim().is_empty(),
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
            _ => true,
        };
        self.nonempty += u64::from(present);
        present
    }
}
#[derive(Default, Serialize)]
pub(super) struct Audit {
    known: BTreeMap<&'static str, Counts>,
    orbital_tle2: Counts,
    tle_epoch: BTreeMap<&'static str, u64>,
    unknown_sha256: BTreeMap<String, Counts>,
    overflow_occurrences: u64,
}
impl Audit {
    pub(super) fn new() -> Self {
        let mut audit = Self::default();
        for f in CATALOGUE_FIELDS
            .iter()
            .filter(|f| f.feed == "keeptrack-catalogue")
        {
            audit.known.entry(f.path).or_default();
        }
        audit
    }
    pub(super) fn observe(&mut self, row: &Value, record: Option<&Record>) {
        let Some(object) = row.as_object() else {
            return;
        };
        let reason = record.map_or("skipped_identity", |r| r.tle_epoch_status);
        *self.tle_epoch.entry(reason).or_default() += 1;
        for (k, v) in object {
            if let Some(c) = self.known.get_mut(k.as_str()) {
                if c.observe(v) {
                    match record {
                        None => c.skipped_identity += 1,
                        Some(r) if !r.populated(k) => c.parsed_empty += 1,
                        _ => {}
                    }
                }
            } else if k == "tle2" {
                self.orbital_tle2.observe(v);
            } else {
                let digest = format!("{:x}", Sha256::digest(k.as_bytes()));
                if self.unknown_sha256.len() >= LIMIT && !self.unknown_sha256.contains_key(&digest)
                {
                    self.overflow_occurrences += 1;
                } else {
                    self.unknown_sha256.entry(digest).or_default().observe(v);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Result;
    use serde_json::json;
    #[test]
    fn bounded_unknowns() {
        let mut audit = Audit::new();
        for i in 0..LIMIT + 3 {
            audit.observe(&json!({format!("secret{i}"):false}), None);
        }
        audit.observe(&json!({"secret0":null}), None);
        assert_eq!(audit.unknown_sha256.len(), LIMIT);
        assert_eq!(audit.overflow_occurrences, 3);
        assert_eq!(
            audit
                .unknown_sha256
                .values()
                .map(|c| c.nonempty)
                .sum::<u64>(),
            LIMIT as u64
        );
        assert_eq!(
            audit.unknown_sha256.values().map(|c| c.seen).sum::<u64>(),
            LIMIT as u64 + 1
        );
    }
    #[test]
    fn before_dedup_and_redacted() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let input=json!([
            {"tle1":"1 00123U 56067CY ","tle2":"2 private","name":"  ","type":0,"launchMass":0,"newSecretKey":"private"},
            {"tle1":"1 00124U 56067CY ","name":"private","type":"bad","launchMass":42,"sources":["https://private"]},
            {"name":"private","newSecretKey":null,"rcs":0}
        ]).to_string();
        let snap = super::super::stage::Snapshot::read(&mut db, &mut input.as_bytes(), false)?;
        assert_eq!(snap.report["duplicates"], 0);
        assert_eq!(snap.report["missing_id"], 1);
        let a = &snap.report["field_audit"];
        let k = &a["known"];
        assert_eq!(k["tle1"]["seen"], 2);
        assert_eq!(k["name"]["nonempty"], 2);
        assert_eq!(k["name"]["skipped_identity"], 1);
        assert_eq!(k["type"]["parsed_empty"], 1);
        assert_eq!(k["launchMass"]["parsed_empty"], 1);
        assert_eq!(k["sources"]["parsed_empty"], 0);
        assert_eq!(k["diameter"]["seen"], 0);
        assert_eq!(a["orbital_tle2"]["seen"], 1);
        let key = format!("{:x}", Sha256::digest(b"newSecretKey"));
        assert_eq!(a["unknown_sha256"][&key]["seen"], 2);
        assert_eq!(a["unknown_sha256"][&key]["nonempty"], 1);
        assert!(!a.to_string().contains("private"));
        assert!(!a.to_string().contains("newSecretKey"));
        Ok(())
    }
}
