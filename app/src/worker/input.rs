//! Fingerprint the actual normalized inputs, not file names or a database timestamp.
use crate::{Result, feeds};
use rusqlite::Connection;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(super) struct Fingerprint {
    pub digest: [u8; 32],
    pub summary: Value,
}

impl Fingerprint {
    pub fn read(db: &Connection, id: &str, object: &str) -> Result<(Self, feeds::Track)> {
        let track = feeds::load(db, id, object)?;
        let mut summary = track.summary();
        if track.used_eop {
            let sha: String = db.query_row(
                "SELECT sha256 FROM environment_snapshot WHERE source='CelesTrak EOP CSV'",
                [],
                |r| r.get(0),
            )?;
            if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("invalid EOP snapshot identity".into());
            }
            summary["eop_snapshot_sha256"] = Value::String(sha);
        }
        let mut h = Sha256::new();
        h.update(b"spacesafety.track.v1");
        for field in [id, object, &summary.to_string()] {
            h.update((field.len() as u64).to_le_bytes());
            h.update(field.as_bytes());
        }
        for sample in &track.samples {
            h.update(sample.epoch_ms.to_le_bytes());
            for x in sample.state.r.into_iter().chain(sample.state.v) {
                h.update(x.to_le_bytes());
            }
            h.update([u8::from(sample.position_covariance_km2.is_some())]);
            if let Some(c) = sample.position_covariance_km2 {
                for x in c.into_iter().flatten() {
                    h.update(x.to_le_bytes());
                }
            }
        }
        Ok((
            Self {
                digest: h.finalize().into(),
                summary,
            },
            track,
        ))
    }
}

pub(super) fn pair(a: &Fingerprint, b: &Fingerprint, radii: [f64; 2]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"spacesafety.pair.v1");
    for (f, radius) in [a, b].into_iter().zip(radii) {
        h.update(f.digest);
        h.update(radius.to_le_bytes());
    }
    h.finalize().into()
}
