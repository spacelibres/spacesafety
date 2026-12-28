//! Recompute local minima from complete, source-consistent GP pairs only.
use super::{Approach, Duration, Review, Time};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use spacesafety::catalogue::fusion::complete_cospar;
use spacesafety_gp::{Frame, MeanElements, Orbit};
use std::collections::BTreeMap;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Gap {
    Missing,
    Identity,
    Future,
    Limit,
    Invalid,
    Boundary,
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
#[derive(Default, Debug, Clone, Serialize)]
pub struct CrossCheck {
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
    tca: Time,
) -> Check<MeanElements> {
    let row = stmt
        .query_row([id], |r| {
            let valid = r
                .get::<_, Option<String>>(0)?
                .zip(r.get::<_, Option<String>>(1)?)
                .is_some_and(|(a, b)| complete_cospar(&a) && a == b);
            let Some(epoch) = r.get::<_, String>(2)?.parse::<Time>().ok() else {
                return Ok(Err(Gap::Invalid));
            };
            if !valid {
                return Ok(Err(Gap::Identity));
            }
            if epoch > now {
                return Ok(Err(Gap::Future));
            }
            if tca + Duration::seconds(WINDOW) - epoch > Duration::days(7) {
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
        .map_err(|_| Gap::Invalid)?;
    row.unwrap_or(Err(Gap::Missing))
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

pub(super) fn populate(db: &Connection, review: &mut Review, now: Time) -> rusqlite::Result<()> {
    let mut statements = vec![];
    for (name, table, key, designator) in FEEDS {
        let sql=format!("SELECT c.intl,{designator},g.epoch,g.motion,g.eccentricity,g.inclination,g.raan,g.argp,g.anomaly,g.ephemeris,g.bstar
            FROM {table} g JOIN ct_satcat c ON c.norad=g.{key} WHERE g.{key}=?1");
        let stmt = if db.table_exists(None, table)?
            && (table != "space_track_omm" || db.table_exists(None, "space_track_satcat")?)
        {
            Some(db.prepare(&sql)?)
        } else {
            None
        };
        statements.push((name, stmt));
    }
    let mut check = |e: &mut Approach| {
        let mut groups: Vec<([MeanElements; 2], Vec<&'static str>)> = vec![];
        for (name, stmt) in &mut statements {
            let pair = stmt.as_mut().ok_or(Gap::Missing).and_then(|s| {
                let [a, b] = e.ids.map(|id| elements(s, id, now, e.tca));
                Ok([a?, b?])
            });
            match pair {
                Ok(data) => {
                    if let Some((_, names)) = groups.iter_mut().find(|(p, _)| *p == data) {
                        names.push(*name)
                    } else {
                        groups.push((data, vec![*name]))
                    }
                }
                Err(gap) => {
                    e.cross_check.gaps.insert(*name, gap);
                }
            }
        }
        for (pair, sources) in groups {
            match estimate(pair, e.tca, sources.clone()) {
                Ok(v) => e.cross_check.estimates.push(v),
                Err(gap) => e
                    .cross_check
                    .gaps
                    .extend(sources.into_iter().map(|s| (s, gap))),
            }
        }
    };
    for e in &mut review.shortlist {
        check(e)
    }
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
