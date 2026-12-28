//! Compare positions predicted for one object at the assessment instant.
//! A difference between fits is neither a miss distance nor a measured error.
use super::{Duration, Objects, Review, Time};
use crate::Result;
use rusqlite::{Connection, Row};
use serde::Serialize;
use spacesafety::catalogue::fusion::complete_cospar;
use spacesafety_gp::{Frame, MeanElements, Orbit};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default, Serialize)]
pub struct OperatorCoverage {
    pub matched_leo: usize,
    pub compared_leo: usize,
    pub feeds: BTreeMap<String, FitSummary>,
}
#[derive(Debug, Default, Serialize)]
pub struct FitSummary {
    pub matched_leo: usize,
    pub recent_supgp: usize,
    pub compared_leo: usize,
    pub median_km: Option<f64>,
    pub p95_km: Option<f64>,
}
#[derive(Debug, Clone, Serialize)]
pub struct FitDifference {
    pub feed: String,
    pub norad: u32,
    pub at: Time,
    pub gp_epoch: Time,
    pub supgp_epoch: Time,
    pub separation_km: f64,
}
pub(super) fn input(r: &Row<'_>, idx: usize, id: u32, at: Time) -> Option<MeanElements> {
    let epoch = r.get_ref(idx).ok()?.as_str().ok()?.parse::<Time>().ok()?;
    if epoch > at || at - epoch > Duration::hours(24) {
        return None;
    }
    let e = MeanElements {
        norad_id: id.into(),
        epoch,
        mean_motion_rev_per_day: r.get(idx + 1).ok()?,
        eccentricity: r.get(idx + 2).ok()?,
        inclination_deg: r.get(idx + 3).ok()?,
        raan_deg: r.get(idx + 4).ok()?,
        arg_perigee_deg: r.get(idx + 5).ok()?,
        mean_anomaly_deg: r.get(idx + 6).ok()?,
        ephemeris_type: r.get(idx + 7).ok()?,
        bstar: r.get(idx + 8).ok()?,
    };
    (e.ephemeris_type == 0).then_some(e)
}
fn position(e: &MeanElements, at: Time) -> Option<[f64; 3]> {
    Some(
        Orbit::from_gp(e)
            .ok()?
            .at_utc(at, Frame::Teme)
            .ok()?
            .position_km,
    )
}
pub(super) fn compare(
    db: &Connection,
    at: Time,
    objects: &Objects,
    mut lists: Vec<&mut Review>,
) -> Result<Option<OperatorCoverage>> {
    if !db.table_exists(None, "ct_supgp")?
        || !db.table_exists(None, "ct_gp")?
        || !db.query_row("SELECT EXISTS(SELECT 1 FROM ct_supgp)", [], |r| {
            r.get::<_, bool>(0)
        })?
    {
        return Ok(None);
    }
    let mut coverage = OperatorCoverage::default();
    let mut matched = BTreeSet::new();
    let mut compared = BTreeSet::new();
    let mut stats = BTreeMap::<String, Vec<f64>>::new();
    let interested: BTreeSet<_> = lists
        .iter()
        .flat_map(|v| v.shortlist.iter().chain(v.earliest.iter()))
        .flat_map(|e| e.ids)
        .collect();
    let mut differences = Vec::new();
    let mut query=db.prepare("SELECT s.feed,s.norad,s.intl,c.intl,g.intl,
        s.epoch,s.motion,s.eccentricity,s.inclination,s.raan,s.argp,s.anomaly,s.ephemeris,s.bstar,
        g.epoch,g.motion,g.eccentricity,g.inclination,g.raan,g.argp,g.anomaly,g.ephemeris,g.bstar
        FROM ct_supgp s LEFT JOIN ct_satcat c ON s.norad=c.norad LEFT JOIN ct_gp g ON s.norad=g.norad
        ORDER BY s.feed DESC,s.norad DESC,s.epoch DESC")?;
    let mut rows = query.query([])?;
    let mut last = None;
    while let Some(r) = rows.next()? {
        let feed = r.get_ref(0)?.as_str()?;
        let summary = coverage.feeds.entry(feed.into()).or_default();
        let id = r.get::<_, u32>(1)?;
        if !objects.contains_key(&id) {
            continue;
        }
        let epoch = r.get_ref(5)?.as_str()?.parse::<Time>()?;
        if epoch > at
            || last
                .as_ref()
                .is_some_and(|(f, n): &(String, u32)| f == feed && *n == id)
        {
            continue;
        }
        last = Some((feed.into(), id));
        let intl = r.get_ref(2)?.as_str()?;
        if !complete_cospar(intl) || r.get_ref(3)?.as_str_or_null()? != Some(intl) {
            continue;
        }
        summary.matched_leo += 1;
        matched.insert(id);
        let Some(s) = input(r, 5, id, at) else {
            continue;
        };
        let Some(a) = position(&s, at) else { continue };
        summary.recent_supgp += 1;
        if r.get_ref(4)?.as_str_or_null()? != Some(intl) {
            continue;
        }
        let Some(g) = input(r, 14, id, at) else {
            continue;
        };
        let Some(b) = position(&g, at) else { continue };
        let separation_km = (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2]);
        if !separation_km.is_finite() {
            continue;
        }
        summary.compared_leo += 1;
        compared.insert(id);
        stats.entry(feed.into()).or_default().push(separation_km);
        if interested.contains(&id) {
            differences.push(FitDifference {
                feed: feed.into(),
                norad: id,
                at,
                gp_epoch: g.epoch,
                supgp_epoch: s.epoch,
                separation_km,
            });
        }
    }
    coverage.matched_leo = matched.len();
    coverage.compared_leo = compared.len();
    for (feed, mut values) in stats {
        values.sort_unstable_by(f64::total_cmp);
        let n = values.len();
        let s = coverage.feeds.get_mut(&feed).unwrap();
        s.median_km = Some((values[(n - 1) / 2] + values[n / 2]) * 0.5);
        s.p95_km = Some(values[(n * 95).div_ceil(100) - 1]);
    }
    for v in &mut lists {
        for e in v.shortlist.iter_mut().chain(v.earliest.iter_mut()) {
            e.fit_differences = differences
                .iter()
                .filter(|d| e.ids.contains(&d.norad))
                .cloned()
                .collect();
        }
    }
    Ok(Some(coverage))
}
