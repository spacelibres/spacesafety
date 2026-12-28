//! One bounded snapshot. Never present an expired pass as zero approaches.
use super::{Connection, Duration, OptionalExtension, Result, Time};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub struct Coverage {
    pub total: usize,
    pub screened: usize,
    pub celestrak: usize,
    pub spacebook: usize,
    pub missing: usize,
    pub identity: usize,
    pub epoch: usize,
    pub failed: usize,
    pub chord_candidates: u64,
}
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Approach {
    pub ids: [u32; 2],
    pub epochs: [Time; 2],
    pub sources: [String; 2],
    pub tca: Time,
    pub miss_km: f64,
    pub speed_km_s: f64,
    pub altitude_km: f64,
    pub cdm: bool,
    pub socrates: bool,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Batch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<UpdatedPass>,
    pub start: Time,
    pub until: Time,
    pub coverage: Coverage,
    pub cdm_available: bool,
    pub socrates_available: bool,
    pub events: Vec<Approach>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct UpdatedPass {
    pub replaced: usize,
    pub chord_candidates: u64,
    pub events: Vec<Approach>,
}
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "snake_case", tag = "pass")]
pub enum Match {
    Unchanged,
    BaselineOnly,
    UpdatedOnly,
    Both {
        primary_updated: bool,
        other: Approach,
    },
}
#[derive(Debug, Serialize, Default)]
pub struct Comparison {
    pub replaced: usize,
    pub updated_chord_candidates: u64,
    pub baseline_only: usize,
    pub updated_only: usize,
    pub both: usize,
    /// Subset of both where the two runs used the same input orbits.
    pub unchanged: usize,
    pub closest: Vec<Match>,
}
#[derive(Debug, Serialize)]
pub struct MapEvent {
    pub kinds: [super::ObjectKind; 2],
    pub comparison: Option<Match>,
    pub approach: Approach,
    pub names: [String; 2],
    pub review: Option<PairReview>,
}
/// Relative to the local 1 km geometric screen. No probability inference.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FitStatus {
    Outside,
    MultipleWithin,
    SingleWithin,
    Unavailable,
}
#[derive(Debug, Clone, Serialize)]
pub struct PairReview {
    pub ids: [u32; 2],
    pub tca: Time,
    pub status: FitStatus,
    pub supgp_feeds: [Option<String>; 2],
    pub check: super::CrossCheck,
}
#[derive(Default, Debug, Serialize)]
pub struct Verification {
    pub outside: usize,
    pub multiple_within: usize,
    pub single_within: usize,
    pub unavailable: usize,
    pub closest: Vec<PairReview>,
}
impl Verification {
    pub(super) fn record(&mut self, check: &super::CrossCheck) -> FitStatus {
        let (counter, status) = if check.estimates.iter().any(|e| e.miss_km > 1.) {
            (&mut self.outside, FitStatus::Outside)
        } else {
            match check.estimates.len() {
                0 => (&mut self.unavailable, FitStatus::Unavailable),
                1 => (&mut self.single_within, FitStatus::SingleWithin),
                _ => (&mut self.multiple_within, FitStatus::MultipleWithin),
            }
        };
        *counter += 1;
        status
    }
}
#[derive(Debug, Serialize)]
pub struct Summary {
    /// None for raw batches without a catalogue join.
    pub by_kind: Option<Vec<super::EncounterGroup>>,
    pub closest_kinds: Vec<[super::ObjectKind; 2]>,
    pub comparison: Option<Comparison>,
    pub verification: Option<Verification>,
    pub start: Time,
    pub until: Time,
    #[serde(flatten)]
    pub coverage: Coverage,
    pub events: usize,
    pub fast: usize,
    pub cdm: Option<usize>,
    pub socrates: Option<usize>,
    pub either: Option<usize>,
    pub closest: Vec<Approach>,
    /// Full local map layer. Keep the CLI and MCP wire format bounded.
    #[serde(skip)]
    pub map_events: Vec<MapEvent>,
}
impl Batch {
    fn valid(&self) -> bool {
        let c = &self.coverage;
        self.until - self.start == Duration::hours(1)
            && c.total <= 1_000_000
            && (2..=50000).contains(&c.screened)
            && c.celestrak.checked_add(c.spacebook) == Some(c.screened)
            && [c.identity, c.missing, c.epoch, c.failed]
                .into_iter()
                .try_fold(c.screened, usize::checked_add)
                == Some(c.total)
            && self.events.len() <= 2048
            && self
                .events
                .iter()
                .all(|e| !e.sources.iter().any(|s| s == "supgp"))
            && self
                .updated
                .as_ref()
                .is_none_or(|u| (1..=c.screened).contains(&u.replaced) && u.events.len() <= 2048)
            && self
                .events
                .iter()
                .chain(self.updated.iter().flat_map(|p| &p.events))
                .all(|e| {
                    e.ids[0] > 0
                        && e.ids[0] < e.ids[1]
                        && e.tca > self.start
                        && e.tca < self.until
                        && (0.0..=1.).contains(&e.miss_km)
                        && e.speed_km_s.is_finite()
                        && e.speed_km_s >= 0.
                        && e.altitude_km.is_finite()
                        && e.epochs
                            .iter()
                            .all(|t| *t <= self.start && self.until - *t <= Duration::days(7))
                        && e.sources.iter().zip(e.epochs).all(|(s, t)| {
                            matches!(s.as_str(), "ct_gp" | "sb_omm")
                                || (s == "supgp" && self.start - t <= Duration::hours(24))
                        })
                        && (!e.cdm || self.cdm_available)
                        && (!e.socrates || self.socrates_available)
                })
    }
    pub fn summary(&self, at: Time) -> Option<Summary> {
        if at < self.start || at >= self.until || !self.valid() {
            return None;
        }
        let mut map_events = self.merge(at)?;
        map_events.sort_by(|a, b| a.approach.miss_km.total_cmp(&b.approach.miss_km));
        let mut comparison = self.updated.as_ref().map(|p| Comparison {
            replaced: p.replaced,
            updated_chord_candidates: p.chord_candidates,
            ..Default::default()
        });
        if let Some(c) = &mut comparison {
            for row in &map_events {
                let m = row.comparison.as_ref()?;
                match m {
                    Match::Unchanged => {
                        c.both += 1;
                        c.unchanged += 1;
                    }
                    Match::Both { .. } => c.both += 1,
                    Match::UpdatedOnly => c.updated_only += 1,
                    Match::BaselineOnly => c.baseline_only += 1,
                }
                if c.closest.len() < 10 {
                    c.closest.push(m.clone())
                }
            }
        }
        let events: Vec<_> = map_events.iter().map(|e| &e.approach).collect();
        Some(Summary {
            by_kind: None,
            closest_kinds: vec![],
            comparison,
            verification: None,
            start: self.start,
            until: self.until,
            coverage: self.coverage.clone(),
            events: events.len(),
            fast: events.iter().filter(|e| e.speed_km_s >= 1.).count(),
            cdm: self
                .cdm_available
                .then(|| events.iter().filter(|e| e.cdm).count()),
            socrates: self
                .socrates_available
                .then(|| events.iter().filter(|e| e.socrates).count()),
            either: (self.cdm_available || self.socrates_available)
                .then(|| events.iter().filter(|e| e.cdm || e.socrates).count()),
            closest: events.iter().take(10).map(|e| (*e).clone()).collect(),
            map_events,
        })
    }
    fn merge(&self, at: Time) -> Option<Vec<MapEvent>> {
        let row = |approach: &Approach, comparison| MapEvent {
            review: None,
            names: Default::default(),
            kinds: Default::default(),
            approach: approach.clone(),
            comparison,
        };
        let left: Vec<_> = self.events.iter().filter(|e| e.tca > at).collect();
        let Some(pass) = &self.updated else {
            return Some(left.into_iter().map(|e| row(e, None)).collect());
        };
        let right: Vec<_> = pass.events.iter().filter(|e| e.tca > at).collect();
        let mut candidates = Vec::new();
        for (i, a) in left.iter().enumerate() {
            for (j, b) in right.iter().enumerate() {
                if a.ids != b.ids {
                    continue;
                }
                let delta = (a.tca - b.tca).abs();
                if delta <= Duration::seconds(120) {
                    if candidates.len() >= 65536 {
                        return None;
                    }
                    candidates.push((delta, i, j));
                }
            }
        }
        candidates.sort_unstable();
        let mut paired = vec![None; left.len()];
        let mut used = vec![false; right.len()];
        for (_, i, j) in candidates {
            if paired[i].is_none() && !used[j] {
                paired[i] = Some(j);
                used[j] = true
            }
        }
        let mut rows = vec![];
        for (i, a) in left.into_iter().enumerate() {
            if let Some(j) = paired[i] {
                let b = right[j];
                if a.sources == b.sources
                    && a.epochs == b.epochs
                    && a.tca == b.tca
                    && a.miss_km == b.miss_km
                {
                    rows.push(row(a, Some(Match::Unchanged)));
                    continue;
                }
                let primary_updated = b.miss_km < a.miss_km;
                let (first, second) = if primary_updated { (b, a) } else { (a, b) };
                rows.push(row(
                    first,
                    Some(Match::Both {
                        primary_updated,
                        other: second.clone(),
                    }),
                ));
            } else {
                rows.push(row(a, Some(Match::BaselineOnly)))
            }
        }
        for (j, b) in right.into_iter().enumerate() {
            if !used[j] {
                rows.push(row(b, Some(Match::UpdatedOnly)))
            }
        }
        (rows.len() <= 2048).then_some(rows)
    }
    pub fn save(&self, db: &mut Connection) -> Result<()> {
        if self.summary(self.start).is_none() {
            return Err("invalid GP screening batch".into());
        }
        let body = serde_json::to_string(self)?;
        if body.len() > 1048576 {
            return Err("GP screening snapshot too large".into());
        }
        let tx = db.transaction()?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS leo_gp_sweep(id INTEGER PRIMARY KEY CHECK(id=1),start_ms INTEGER NOT NULL,body TEXT NOT NULL)")?;
        if tx.execute("INSERT INTO leo_gp_sweep VALUES(1,?1,?2) ON CONFLICT(id) DO UPDATE SET start_ms=excluded.start_ms,body=excluded.body WHERE excluded.start_ms>leo_gp_sweep.start_ms",rusqlite::params![self.start.timestamp_millis(),body])?!=1{return Err("older GP sweep".into())}
        tx.commit()?;
        Ok(())
    }
}
pub(super) fn read(db: &Connection, at: Time) -> Result<Option<Summary>> {
    if !db.table_exists(None, "leo_gp_sweep")? {
        return Ok(None);
    }
    let raw: Option<String> = db
        .query_row(
            "SELECT body FROM main.leo_gp_sweep WHERE id=1 AND length(CAST(body AS BLOB))<=1048576",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw
        .and_then(|s| serde_json::from_str::<Batch>(&s).ok())
        .and_then(|v| v.summary(at)))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expiration_and_replacement() {
        let mut db = Connection::open_in_memory().unwrap();
        let t = Time::from_timestamp(100000, 0).unwrap();
        assert!(read(&db, t).unwrap().is_none());
        let mut v = Batch {
            updated: None,
            start: t,
            until: t + Duration::hours(1),
            coverage: Coverage {
                total: 3,
                screened: 2,
                celestrak: 2,
                missing: 1,
                ..Default::default()
            },
            cdm_available: true,
            socrates_available: true,
            events: vec![Approach {
                ids: [1, 2],
                epochs: [t; 2],
                sources: ["ct_gp".into(), "ct_gp".into()],
                tca: t + Duration::minutes(1),
                miss_km: 1.,
                speed_km_s: 1.,
                altitude_km: 444.,
                cdm: true,
                socrates: true,
            }],
        };
        v.save(&mut db).unwrap();
        assert!(v.save(&mut db).is_err());
        assert_eq!(read(&db, t).unwrap().unwrap().either, Some(1));
        assert_eq!(read(&db, v.events[0].tca).unwrap().unwrap().events, 0);
        assert!(read(&db, v.until).unwrap().is_none());
        assert!(read(&db, t - Duration::seconds(1)).unwrap().is_none());
        v.coverage.screened = 1;
        assert!(v.save(&mut db).is_err());
        assert_eq!(read(&db, t).unwrap().unwrap().fast, 1);
        v.coverage.screened = 2;
        for i in 1..=12 {
            let mut e = v.events[0].clone();
            e.tca += Duration::minutes(i);
            e.miss_km = 1. - i as f64 / 20.;
            v.events.push(e);
        }
        let s = v.summary(t).unwrap();
        assert_eq!(
            (s.events, s.map_events.len(), s.closest.len()),
            (13, 13, 10)
        );
        assert_eq!(s.map_events[0].approach.tca, v.events[12].tca);
        assert!(s.comparison.is_none());
        v.events.truncate(1);
        let mut extra = v.events[0].clone();
        extra.sources[0] = "supgp".into();
        extra.tca += Duration::seconds(120);
        extra.miss_km = 0.3;
        v.updated = Some(UpdatedPass {
            replaced: 1,
            chord_candidates: 3,
            events: vec![extra.clone()],
        });
        let current = v.summary(t).unwrap();
        assert_eq!(current.events, 1);
        assert_eq!(current.comparison.unwrap().both, 1);
        assert_eq!(current.closest[0].miss_km, 0.3);
        assert_eq!(
            v.summary(t + Duration::minutes(1))
                .unwrap()
                .comparison
                .unwrap()
                .updated_only,
            1
        );
        v.updated.as_mut().unwrap().events[0].tca += Duration::microseconds(1);
        assert_eq!(v.summary(t).unwrap().events, 2);
        extra.tca -= Duration::seconds(119);
        v.updated.as_mut().unwrap().events.push(extra.clone());
        let c = v.summary(t).unwrap().comparison.unwrap();
        assert_eq!((c.both, c.baseline_only, c.updated_only), (1, 0, 1));
        assert!(matches!(
            c.closest[0],
            Match::Both {
                primary_updated: true,
                ..
            }
        ));
        v.updated.as_mut().unwrap().events = v.events.clone();
        let stats = v.summary(t).unwrap().comparison.unwrap();
        assert_eq!((stats.both, stats.unchanged), (1, 1));
        v.updated.as_mut().unwrap().events = vec![extra; 2049];
        assert!(v.summary(t).is_none());
        assert!(
            serde_json::to_value(&s)
                .unwrap()
                .get("map_events")
                .is_none()
        );
    }
}
