use super::*;
use crate::worker::input::Fingerprint;
use std::collections::{BTreeMap, HashMap};

pub(super) struct Target {
    pub id: String,
    pub object: String,
    pub radius: f64,
    pub digest: [u8; 32],
    pub metadata: Value,
    pub start: i64,
    pub end: i64,
}

pub(super) struct Selection {
    pub targets: Vec<Target>,
    pub excluded: BTreeMap<&'static str, usize>,
    pub total: usize,
}

impl Selection {
    pub fn read(
        tx: &Transaction<'_>,
        limit: usize,
        check: &impl Fn() -> spacesafety::Result<()>,
    ) -> Result<Self> {
        // Keep exactly one reference per object. GP elements are not Cartesian ephemerides.
        let mut q=tx.prepare("SELECT c.object_id,c.trajectory_id,c.state_source,o.norad_id,o.hard_body_radius,
            o.object_name,o.maneuverability,p.name,t.created_at,t.file_format,t.upload_type,t.companion_id,
            o.alive=1 AND o.operator_id=t.operator_id AND t.object_id=c.object_id AND c.state_source=t.state_source
            AND p.id IS NOT NULL AND (i.norad_id IS NULL OR i.norad_id=o.norad_id OR o.norad_id IS NULL),
            i.norad_id
            FROM catalog c LEFT JOIN trajectories t ON t.id=c.trajectory_id
            LEFT JOIN objects o ON o.id=c.object_id LEFT JOIN operators p ON p.id=o.operator_id
            LEFT JOIN itc_origins i ON i.trajectory_id=t.id
            ORDER BY o.object_name COLLATE NOCASE,c.object_id,CASE c.state_source WHEN 'operator_ephemeris' THEN 0 WHEN 'spacex_optical' THEN 1 ELSE 2 END,c.trajectory_id")?;
        let mut rows = q.query([])?;
        let mut candidates = Vec::new();
        let mut counts = HashMap::new();
        let mut previous = None;
        let mut excluded = BTreeMap::new();
        while let Some(r) = rows.next()? {
            check()?;
            let object: String = r.get(0)?;
            if previous.as_ref() == Some(&object) {
                continue;
            }
            previous = Some(object.clone());
            let norad = r.get::<_, Option<i64>>(3)?.or(r.get(13)?);
            if let Some(n) = norad {
                *counts.entry(n).or_insert(0usize) += 1
            }
            let source: String = r.get(2)?;
            let id: String = r.get(1)?;
            let radius = r.get::<_, Option<f64>>(4)?.unwrap_or(-1.);
            let mut role = None;
            let reason = if !r.get::<_, Option<bool>>(12)?.unwrap_or(false)
                || !radius.is_finite()
                || radius < 0.
                || norad.is_some_and(|n| n <= 0)
            {
                Some("invalid_identity")
            } else if !matches!(source.as_str(), "operator_ephemeris" | "spacex_optical") {
                Some("unsupported_source")
            } else if !matches!(r.get_ref(10)?.as_str()?, "candidate" | "definitive") || {
                role = party(tx, &id, true).ok();
                role.is_none()
            } {
                Some("invalid_role")
            } else {
                None
            };
            let metadata = if reason.is_none() {
                json!([
                    object,
                    id,
                    norad,
                    radius,
                    r.get::<_, String>(5)?,
                    r.get::<_, bool>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, Option<String>>(11)?,
                    role
                ])
            } else {
                Value::Null
            };
            candidates.push((object, id, norad, radius, reason, metadata));
        }
        let total = candidates.len();
        let mut targets = Vec::new();
        for (object, id, norad, radius, reason, metadata) in candidates {
            check()?;
            if let Some(why) = reason {
                *excluded.entry(why).or_default() += 1;
                continue;
            }
            if norad.is_some_and(|n| counts[&n] > 1) {
                *excluded.entry("duplicate_norad").or_default() += 1;
                continue;
            }
            if targets.len() >= limit {
                *excluded.entry("outside_limit").or_default() += 1;
                continue;
            }
            let Ok((f, track)) = Fingerprint::read(tx, &id, &object) else {
                *excluded.entry("unreadable_trajectory").or_default() += 1;
                continue;
            };
            targets.push(Target {
                start: track.samples[0].epoch_ms,
                end: track.samples.last().unwrap().epoch_ms,
                object,
                id,
                radius,
                digest: f.digest,
                metadata,
            });
        }
        Ok(Self {
            targets,
            total,
            excluded,
        })
    }
}
pub(super) fn load(
    tx: &Transaction<'_>,
    targets: &[Target],
    check: &impl Fn() -> spacesafety::Result<()>,
) -> Result<Vec<crate::feeds::Track>> {
    targets
        .iter()
        .map(|t| {
            check()?;
            let (f, track) = Fingerprint::read(tx, &t.id, &t.object)?;
            if f.digest != t.digest {
                return Err("input changed during sweep".into());
            }
            Ok(track)
        })
        .collect()
}
