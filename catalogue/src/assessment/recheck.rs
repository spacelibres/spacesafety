//! Recompute local minima from complete, source-consistent GP pairs only.
use super::{Approach, Duration, Review, Time, sweep};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use spacesafety::catalogue::fusion::complete_cospar;
use spacesafety_gp::{Frame, MeanElements, Orbit};
use std::collections::{BTreeMap, BTreeSet};
mod position;
#[cfg(test)]
mod tests;
pub use position::{
    LeoPositions, OrbitComparison, OrbitGroup, ParticipantPositions, PositionDifference,
    PositionPeak,
};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Gap {
    Missing,
    Identity,
    Future,
    Limit,
    Invalid,
    Boundary,
    StaleOperator,
}

#[derive(Debug, Clone, Serialize)]
pub struct Estimate {
    pub sources: Vec<&'static str>,
    pub epochs: [Time; 2],
    pub tca: Time,
    pub offset_s: f64,
    pub miss_km: f64,
    pub speed_km_s: f64,
}
#[derive(Debug, Clone, Copy, Serialize)]
pub struct InputGap {
    pub norad_id: u32,
    pub reason: Gap,
    pub epoch: Option<Time>,
}
#[derive(Default, Debug, Clone, Serialize)]
pub struct CrossCheck {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub input_gaps: BTreeMap<&'static str, Vec<InputGap>>,
    pub estimates: Vec<Estimate>,
    pub gaps: BTreeMap<&'static str, Gap>,
}
type Check<T> = Result<T, Gap>;
const WINDOW: i64 = 120;
const FEEDS: [(&str, &str, &str, &str); 3] = [
    ("CelesTrak", "ct_gp", "norad", "g.intl"),
    ("Spacebook", "sb_omm", "norad", "g.intl"),
    (
        "Space-Track",
        "space_track_omm",
        "norad_id",
        "(SELECT intl_des FROM space_track_satcat WHERE norad_id=g.norad_id)",
    ),
];

fn elements(
    stmt: &mut rusqlite::Statement<'_>,
    id: u32,
    now: Time,
    through: Time,
) -> Result<MeanElements, InputGap> {
    let mut seen = None;
    let row = stmt
        .query_row([id], |r| {
            let valid = r
                .get::<_, Option<String>>(0)?
                .zip(r.get::<_, Option<String>>(1)?)
                .is_some_and(|(a, b)| complete_cospar(&a) && a == b);
            let Some(epoch) = r.get::<_, String>(2)?.parse::<Time>().ok() else {
                return Ok(Err(Gap::Invalid));
            };
            seen = Some(epoch);
            if !valid {
                return Ok(Err(Gap::Identity));
            }
            if epoch > now {
                return Ok(Err(Gap::Future));
            }
            if through - epoch > Duration::days(7) {
                return Ok(Err(Gap::Limit));
            }
            let e = MeanElements {
                norad_id: id.into(),
                epoch,
                mean_motion_rev_per_day: r.get(3)?,
                eccentricity: r.get(4)?,
                inclination_deg: r.get(5)?,
                raan_deg: r.get(6)?,
                arg_perigee_deg: r.get(7)?,
                mean_anomaly_deg: r.get(8)?,
                ephemeris_type: r.get(9)?,
                bstar: r.get(10)?,
            };
            if e.ephemeris_type != 0 {
                return Ok(Err(Gap::Invalid));
            }
            Ok(Ok(e))
        })
        .optional()
        .unwrap_or(Some(Err(Gap::Invalid)));
    row.unwrap_or(Err(Gap::Missing)).map_err(|reason| InputGap {
        norad_id: id,
        reason,
        epoch: seen,
    })
}

// Scan the complete interval, then refine the best interior bracket in microseconds.
// An edge minimum has no supported turning point in this window.
fn minimum(mut distance: impl FnMut(i64) -> Check<f64>) -> Check<i64> {
    const STEP: i64 = 5_000_000;
    const END: i64 = WINDOW * 1_000_000;
    let mut best = (f64::INFINITY, 0);
    for x in (-END..=END).step_by(STEP as usize) {
        let d = distance(x)?;
        if d < best.0 {
            best = (d, x)
        }
    }
    let mut lo = (best.1 - STEP).max(-END);
    let mut hi = (best.1 + STEP).min(END);
    while hi - lo > 3 {
        let d = (hi - lo) / 3;
        if distance(lo + d)? < distance(hi - d)? {
            hi -= d
        } else {
            lo += d
        }
    }
    for x in lo..=hi {
        let d = distance(x)?;
        if d < best.0 {
            best = (d, x)
        }
    }
    let x = best.1;
    if x.abs() >= END || best.0 >= distance(-END)? || best.0 >= distance(END)? {
        return Err(Gap::Boundary);
    }
    Ok(x)
}

fn estimate(pair: [MeanElements; 2], tca: Time, sources: Vec<&'static str>) -> Check<Estimate> {
    let [a, b] = pair.map(|e| Orbit::from_gp(&e).map_err(|_| Gap::Invalid));
    let (a, b) = (a?, b?);
    let sample = |offset: i64| {
        let t = tca + Duration::microseconds(offset);
        let propagate = |o: &Orbit| o.at_utc(t, Frame::Teme).map_err(|_| Gap::Invalid);
        let (p, q) = (propagate(&a)?, propagate(&b)?);
        let norm = |u: [f64; 3], v: [f64; 3]| (u[0] - v[0]).hypot(u[1] - v[1]).hypot(u[2] - v[2]);
        let d = norm(p.position_km, q.position_km);
        let speed = norm(p.velocity_km_s, q.velocity_km_s);
        if !d.is_finite() || !speed.is_finite() {
            return Err(Gap::Invalid);
        }
        Ok((d, speed))
    };
    let x = minimum(|offset| sample(offset).map(|s| s.0))?;
    let (miss_km, speed_km_s) = sample(x)?;
    Ok(Estimate {
        sources,
        epochs: pair.map(|e| e.epoch),
        tca: tca + Duration::microseconds(x),
        offset_s: x as f64 / 1e6,
        miss_km,
        speed_km_s,
    })
}

type OperatorFits = BTreeMap<u32, (Time, Check<MeanElements>, String)>;
fn operator_fits(
    db: &Connection,
    now: Time,
    events: &[sweep::MapEvent],
) -> rusqlite::Result<OperatorFits> {
    let wanted: BTreeSet<_> = events.iter().flat_map(|e| e.approach.ids).collect();
    collect_fits(db, now, Some(&wanted))
}
/// Select exactly one fresh, identified and usable SupGP fit per NORAD ID.
pub fn operator_inputs(
    db: &Connection,
    now: Time,
) -> rusqlite::Result<BTreeMap<u32, MeanElements>> {
    Ok(collect_fits(db, now, None)?
        .into_iter()
        .filter_map(|(id, (_, fit, _))| {
            let e = fit.ok()?;
            Orbit::from_gp(&e).ok()?;
            Some((id, e))
        })
        .collect())
}
fn collect_fits(
    db: &Connection,
    now: Time,
    wanted: Option<&BTreeSet<u32>>,
) -> rusqlite::Result<OperatorFits> {
    let mut fits = OperatorFits::new();
    if wanted.is_some_and(BTreeSet::is_empty) || !db.table_exists(None, "ct_supgp")? {
        return Ok(fits);
    }
    let single = wanted
        .filter(|ids| ids.len() == 1)
        .and_then(|ids| ids.first());
    let mut sql=String::from("SELECT s.norad,c.intl,s.intl,s.feed,s.epoch,s.motion,s.eccentricity,s.inclination,s.raan,s.argp,s.anomaly,s.ephemeris,s.bstar
        FROM ct_supgp s LEFT JOIN ct_satcat c USING(norad)");
    if single.is_some() {
        sql.push_str(" WHERE s.norad=?1");
    }
    let mut q = db.prepare(&sql)?;
    let mut rows = q.query(rusqlite::params_from_iter(single))?;
    while let Some(r) = rows.next()? {
        let id = r.get::<_, u32>(0)?;
        if wanted.is_some_and(|ids| !ids.contains(&id)) {
            continue;
        }
        let Ok(t) = r.get::<_, String>(4)?.parse::<Time>() else {
            continue;
        };
        if t > now || fits.get(&id).is_some_and(|(epoch, _, _)| *epoch > t) {
            continue;
        }
        let key = r.get_ref(2)?.as_str()?;
        let fit = if !complete_cospar(key) || r.get_ref(1)?.as_str_or_null()? != Some(key) {
            Err(Gap::Identity)
        } else if now - t > Duration::hours(24) {
            Err(Gap::StaleOperator)
        } else {
            super::supplement::input(r, 4, id, now).ok_or(Gap::Invalid)
        };
        let feed = r.get::<_, String>(3)?;
        if let Some((epoch, previous, prior)) = fits.get_mut(&id)
            && *epoch == t
        {
            if *previous != fit {
                *previous = Err(Gap::Invalid)
            }
            if feed < *prior {
                *prior = feed
            }
            continue;
        }
        fits.insert(id, (t, fit, feed));
    }
    Ok(fits)
}
type SourceQuery<'a> = (&'static str, Option<rusqlite::Statement<'a>>);
fn source_queries(db: &Connection, strict: bool) -> rusqlite::Result<Vec<SourceQuery<'_>>> {
    let mut statements = vec![];
    let debris: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='view' AND name='ct_all_gp')",
        [],
        |r| r.get(0),
    )?;
    for (name, table, key, designator) in FEEDS {
        let relation = if debris && table == "ct_gp" {
            "ct_all_gp"
        } else {
            table
        };
        let designator = if table == "space_track_omm"
            && !db.table_exists(None, "space_track_satcat")?
        {
            "NULL"
        } else if strict && table == "sb_omm" && db.table_exists(None, "sb_catalogue")? {
            "(SELECT intl FROM sb_catalogue k WHERE k.norad=g.norad AND k.intl=g.intl AND k.decay IS NULL)"
        } else {
            designator
        };
        let sql=format!("SELECT c.intl,{designator},g.epoch,g.motion,g.eccentricity,g.inclination,g.raan,g.argp,g.anomaly,g.ephemeris,g.bstar
            FROM {relation} g LEFT JOIN ct_satcat c ON c.norad=g.{key} WHERE g.{key}=?1");
        let stmt = if db.table_exists(None, table)? {
            Some(db.prepare(&sql)?)
        } else {
            None
        };
        statements.push((name, stmt));
    }
    Ok(statements)
}
fn checker<'a>(
    db: &'a Connection,
    now: Time,
    operators: Option<&'a OperatorFits>,
) -> rusqlite::Result<impl FnMut([u32; 2], Time) -> CrossCheck + 'a> {
    let mut statements = source_queries(db, operators.is_some())?;
    Ok(move |ids: [u32; 2], tca: Time| {
        let mut check = CrossCheck::default();
        let mut groups: Vec<([MeanElements; 2], Vec<&'static str>)> = vec![];
        let mut add = |name: &'static str, pair: [Result<MeanElements, InputGap>; 2]| {
            if let [Ok(a), Ok(b)] = pair {
                let data = [a, b];
                if let Some((_, names)) = groups.iter_mut().find(|(p, _)| *p == data) {
                    names.push(name)
                } else {
                    groups.push((data, vec![name]))
                }
            } else {
                for failure in pair.into_iter().filter_map(Result::err) {
                    check.gaps.entry(name).or_insert(failure.reason);
                    check.input_gaps.entry(name).or_default().push(failure);
                }
            }
        };
        let missing = |norad_id| InputGap {
            norad_id,
            reason: Gap::Missing,
            epoch: None,
        };
        for (name, stmt) in &mut statements {
            add(
                name,
                ids.map(|id| match stmt.as_mut() {
                    Some(s) => elements(s, id, now, tca + Duration::seconds(WINDOW)),
                    None => Err(missing(id)),
                }),
            );
        }
        if let Some(fits) = operators {
            add(
                "SupGP",
                ids.map(|id| match fits.get(&id) {
                    None => Err(missing(id)),
                    Some((epoch, fit, _)) => fit.map_err(|reason| InputGap {
                        norad_id: id,
                        reason,
                        epoch: Some(*epoch),
                    }),
                }),
            );
        }
        for (pair, sources) in groups {
            match estimate(pair, tca, sources.clone()) {
                Ok(v) => check.estimates.push(v),
                Err(gap) => check.gaps.extend(sources.into_iter().map(|s| (s, gap))),
            }
        }
        check
    })
}
pub(super) fn local(db: &Connection, s: &mut sweep::Summary, now: Time) -> rusqlite::Result<()> {
    let fits = operator_fits(db, now, &s.map_events)?;
    let mut check = checker(db, now, Some(&fits))?;
    let mut summary = sweep::Verification::default();
    for event in &mut s.map_events {
        let e = &event.approach;
        let result = check(e.ids, e.tca);
        let supgp_feeds = e.ids.map(|id| {
            fits.get(&id)
                .and_then(|(_, v, feed)| v.is_ok().then(|| feed.chars().take(64).collect()))
        });
        let status = summary.record(&result);
        let review = sweep::PairReview {
            ids: e.ids,
            tca: e.tca,
            status,
            supgp_feeds,
            check: result,
        };
        if summary.closest.len() < 10 {
            summary.closest.push(review.clone())
        }
        event.review = Some(review);
    }
    s.verification = Some(summary);
    Ok(())
}
pub(super) fn populate(db: &Connection, review: &mut Review, now: Time) -> rusqlite::Result<()> {
    let mut run = checker(db, now, None)?;
    let mut check = |e: &mut Approach| e.cross_check = run(e.ids, e.tca);
    let mut coverage = super::FitCoverage {
        unlisted: review.events - review.shortlist.len(),
        ..Default::default()
    };
    for e in &mut review.shortlist {
        check(e);
        match e.cross_check.estimates.len() {
            0 => coverage.unavailable += 1,
            1 => coverage.single += 1,
            _ => coverage.multiple += 1,
        }
    }
    review.fit_coverage = coverage;
    if let Some(first) = &mut review.earliest {
        if let Some(e) = review
            .shortlist
            .iter()
            .find(|e| e.ids == first.ids && e.tca == first.tca)
        {
            *first = e.clone()
        } else {
            check(first)
        }
    }
    Ok(())
}
