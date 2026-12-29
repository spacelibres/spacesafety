//! Explain how a CDM relates to the retained and raw SOCRATES windows.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenStatus {
    Matched,
    NotRetained,
    DifferentTime,
    Separate,
    One,
    Neither,
}
impl ScreenStatus {
    pub const ALL: [Self; 6] = [
        Self::Matched,
        Self::NotRetained,
        Self::DifferentTime,
        Self::Separate,
        Self::One,
        Self::Neither,
    ];
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenEvidence {
    pub status: ScreenStatus,
    /// Presence in valid raw rows in the same 72 h window, aligned with Approach.ids.
    pub seen: [bool; 2],
}

#[derive(Default)]
pub(super) struct Index {
    pairs: BTreeMap<[u32; 2], Vec<Screen>>,
    seen: BTreeSet<u32>,
}

impl Index {
    pub(super) fn strict(rows: &[Approach]) -> Self {
        let mut index = Self::default();
        for e in rows {
            if let Some(miss_km) = e.miss_km {
                index.pairs.entry(e.ids).or_default().push(Screen {
                    tca: e.tca,
                    miss_km,
                    speed_km_s: e.speed_km_s,
                });
            }
        }
        index
    }
    pub(super) fn nearest(&self, event: &Approach) -> Option<&Screen> {
        self.pairs
            .get(&event.ids)?
            .iter()
            .filter(|s| (s.tca - event.tca).abs() <= Duration::minutes(10))
            .min_by(|a, b| {
                (a.tca - event.tca)
                    .abs()
                    .cmp(&(b.tca - event.tca).abs())
                    .then(a.tca.cmp(&b.tca))
                    .then(a.miss_km.total_cmp(&b.miss_km))
                    .then_with(|| b.speed_km_s.partial_cmp(&a.speed_km_s).unwrap())
            })
    }
    fn raw(db: &Connection, cdms: &[Approach], at: Time) -> Result<Self> {
        let mut index = Self::default();
        let pairs: BTreeSet<_> = cdms.iter().map(|e| e.ids).collect();
        let wanted: BTreeSet<_> = pairs.iter().flatten().copied().collect();
        if wanted.is_empty() {
            return Ok(index);
        }
        let until = at + Duration::hours(72);
        // Both NORAD columns have indexes. Retain only the requested pairs and membership bits.
        let mut stmt = db.prepare(
            "SELECT norad1,norad2,tca,min_range_km,rel_speed_kms FROM socrates_event
          WHERE (norad1=?1 OR norad2=?1) AND norad1<>norad2
          AND typeof(norad1)='integer' AND typeof(norad2)='integer'
          AND norad1 BETWEEN 1 AND 999999999 AND norad2 BETWEEN 1 AND 999999999",
        )?;
        for &id in &wanted {
            let mut rows = stmt.query([id])?;
            while let Some(r) = rows.next()? {
                let a = r.get::<_, u32>(0)?;
                let b = r.get::<_, u32>(1)?;
                let ids = [a.min(b), a.max(b)];
                if ids[0] != id && wanted.contains(&ids[0]) {
                    continue;
                }
                let Ok(tca) = r.get_ref(2)?.as_str()?.parse::<Time>() else {
                    continue;
                };
                if tca <= at || tca > until {
                    continue;
                }
                let Some(miss_km) = finite(r.get(3)?) else {
                    continue;
                };
                index
                    .seen
                    .extend(ids.into_iter().filter(|n| wanted.contains(n)));
                if pairs.contains(&ids) {
                    index.pairs.entry(ids).or_default().push(Screen {
                        tca,
                        miss_km,
                        speed_km_s: finite(r.get(4)?),
                    });
                }
            }
        }
        Ok(index)
    }
}

pub(super) fn compare(
    db: &Connection,
    at: Time,
    cdms: &mut [Approach],
    screens: &[Approach],
) -> Result<BTreeMap<ScreenStatus, usize>> {
    let strict = Index::strict(screens);
    let raw = Index::raw(db, cdms, at)?;
    let mut counts: BTreeMap<_, usize> = ScreenStatus::ALL.into_iter().map(|k| (k, 0)).collect();
    for e in cdms {
        let seen = e.ids.map(|id| raw.seen.contains(&id));
        let retained = strict.nearest(e);
        let near = retained.or_else(|| raw.nearest(e));
        let status = if retained.is_some() {
            ScreenStatus::Matched
        } else if near.is_some() {
            ScreenStatus::NotRetained
        } else if raw.pairs.contains_key(&e.ids) {
            ScreenStatus::DifferentTime
        } else {
            match seen {
                [true, true] => ScreenStatus::Separate,
                [false, false] => ScreenStatus::Neither,
                _ => ScreenStatus::One,
            }
        };
        e.matching_screen = near.cloned();
        e.screen_evidence = Some(ScreenEvidence { status, seen });
        *counts.entry(status).or_default() += 1;
    }
    Ok(counts)
}
