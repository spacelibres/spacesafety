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
    pub start: Time,
    pub until: Time,
    pub coverage: Coverage,
    pub cdm_available: bool,
    pub socrates_available: bool,
    pub events: Vec<Approach>,
}
#[derive(Debug, Serialize)]
pub struct MapEvent {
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
            && self.events.iter().all(|e| {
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
                    && e.sources
                        .iter()
                        .all(|s| matches!(s.as_str(), "ct_gp" | "sb_omm"))
                    && (!e.cdm || self.cdm_available)
                    && (!e.socrates || self.socrates_available)
            })
    }
    pub fn summary(&self, at: Time) -> Option<Summary> {
        if at < self.start || at >= self.until || !self.valid() {
            return None;
        }
        let mut events: Vec<_> = self.events.iter().filter(|e| e.tca > at).collect();
        events.sort_by(|a, b| a.miss_km.total_cmp(&b.miss_km));
        Some(Summary {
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
            map_events: events
                .into_iter()
                .map(|e| MapEvent {
                    review: None,
                    approach: e.clone(),
                    names: Default::default(),
                })
                .collect(),
        })
    }
    pub fn save(&self, db: &mut Connection) -> Result<()> {
        if !self.valid() {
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
        assert!(
            serde_json::to_value(&s)
                .unwrap()
                .get("map_events")
                .is_none()
        );
    }
}
