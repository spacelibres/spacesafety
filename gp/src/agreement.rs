//! Compare alternative estimates of one object's position, never two objects.
//! These labels describe model consistency only. They are not collision risk.
use crate::{
    Error, Frame, MeanElements, Orbit,
    chrono::{DateTime, Utc},
};

#[derive(Clone, Copy, Debug)]
pub enum Input {
    Elements(MeanElements),
    /// Already transformed to EME2000. This instant is not an element epoch.
    Sample {
        norad_id: u64,
        utc: DateTime<Utc>,
        position_km: [f64; 3],
    },
    Unavailable,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Context {
    pub uncontrolled: bool,
    pub semi_major_axis_km: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "kebab-case")
)]
pub enum Verdict {
    Agree,
    Stale,
    Suspect,
    SingleSource,
    Unpropagatable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "kebab-case")
)]
pub enum Cause {
    SameEpochDisagreement,
    UncontrolledObject,
    HighOrbit,
    Unexplained,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Entry {
    pub source_id: String,
    pub epoch: Option<DateTime<Utc>>,
    pub epoch_offset_hours: Option<f64>,
    pub position_km: Option<[f64; 3]>,
    pub delta_km: Option<f64>,
    pub delta_inclination_deg: Option<f64>,
    pub delta_mean_motion_rev_per_day: Option<f64>,
    pub status: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Comparison {
    pub norad_id: u64,
    pub reference_source: Option<String>,
    pub reference_epoch: Option<DateTime<Utc>>,
    pub entries: Vec<Entry>,
    pub worst_delta_km: Option<f64>,
    /// Equivalent travel time, not an orbital phase angle.
    pub worst_phase_minutes: Option<f64>,
    pub worst_drift_km_per_day: Option<f64>,
    /// True when any usable source differs from the reference by over 5 km,
    /// even if the time-scaled heuristic labels the comparison as agree.
    pub exceeds_five_km: Option<bool>,
    pub verdict: Verdict,
    pub suspect_cause: Option<Cause>,
}

fn length(v: [f64; 3]) -> f64 {
    v[0].hypot(v[1]).hypot(v[2])
}

fn state(g: &MeanElements, t: DateTime<Utc>) -> Result<crate::State, Error> {
    Orbit::from_gp(g)?.at_utc(t, Frame::Eme2000)
}

/// Newest usable GP epoch, breaking ties by source name. Use this to sample
/// a separate operator trajectory before calling compare().
pub fn reference<'a>(sources: &[(&'a str, Input)]) -> Option<(&'a str, MeanElements)> {
    best(sources).map(|(name, g, _)| (name, g))
}
fn best<'a>(sources: &[(&'a str, Input)]) -> Option<(&'a str, MeanElements, crate::State)> {
    let mut candidates: Vec<_> = sources
        .iter()
        .filter_map(|&(name, input)| match input {
            Input::Elements(g) => Some((name, g)),
            _ => None,
        })
        .collect();
    candidates.sort_unstable_by_key(|(name, g)| (std::cmp::Reverse(g.epoch), *name));
    candidates
        .into_iter()
        .find_map(|(n, g)| state(&g, g.epoch).ok().map(|s| (n, g, s)))
}

fn classify(
    same: bool,
    km: f64,
    minutes: Option<f64>,
    context: Context,
) -> (Verdict, Option<Cause>) {
    if same || minutes.is_none() {
        return if km <= 5. {
            (Verdict::Agree, None)
        } else {
            (
                Verdict::Suspect,
                Some(if same {
                    Cause::SameEpochDisagreement
                } else {
                    Cause::Unexplained
                }),
            )
        };
    }
    match minutes {
        Some(m) if m <= 2. => (Verdict::Agree, None),
        Some(m) if m <= 120. => (Verdict::Stale, None),
        _ => (
            Verdict::Suspect,
            Some(if context.uncontrolled {
                Cause::UncontrolledObject
            } else if context
                .semi_major_axis_km
                .map_or(km > 5000., |a| a > 25000.)
            {
                Cause::HighOrbit
            } else {
                Cause::Unexplained
            }),
        ),
    }
}

/// Compare up to 64 distinct sources. Per-source failures are retained.
/// Travel time uses the reference speed. Drift requires a six-hour epoch gap.
pub fn compare(id: u64, sources: &[(&str, Input)], context: Context) -> Result<Comparison, Error> {
    if id == 0
        || sources.len() > 64
        || context
            .semi_major_axis_km
            .is_some_and(|a| !a.is_finite() || a <= 0.)
    {
        return Err(Error::Elements);
    }
    for (i, &(name, x)) in sources.iter().enumerate() {
        if name.trim().is_empty()
            || name.trim() != name
            || sources[..i].iter().any(|(n, _)| *n == name)
        {
            return Err(Error::Elements);
        }
        let n = match x {
            Input::Elements(g) => g.norad_id,
            Input::Sample { norad_id, .. } => norad_id,
            Input::Unavailable => continue,
        };
        if n != id {
            return Err(Error::Elements);
        }
    }
    let best = best(sources);
    let selected = best.map(|(n, g, _)| (n, g));
    let r = selected.map(|(_, g)| g);
    let origin = best.map(|(_, _, s)| s);
    let mut entries = Vec::with_capacity(sources.len());
    let mut worst: Option<f64> = None;
    let mut drift: Option<f64> = None;
    let mut same = true;
    let mut conflict = false;
    for &(name, x) in sources {
        let g = if let Input::Elements(g) = x {
            Some(g)
        } else {
            None
        };
        let offset = g
            .zip(r)
            .map(|(a, b)| (a.epoch - b.epoch).as_seconds_f64() / 3600.);
        let (pos, status) = match (x, r) {
            (Input::Unavailable, _) => (None, "unavailable"),
            (_, None) => (None, "no_reference"),
            (Input::Elements(_), Some(_)) if selected.is_some_and(|(n, _)| n == name) => {
                (origin.map(|s| s.position_km), "ok")
            }
            (Input::Elements(g), Some(b)) => match state(&g, b.epoch) {
                Ok(s) => (Some(s.position_km), "ok"),
                Err(Error::Time) => (None, "outside_time_domain"),
                Err(Error::Decayed) => (None, "decayed"),
                Err(_) => (None, "invalid_elements"),
            },
            (
                Input::Sample {
                    utc, position_km, ..
                },
                Some(b),
            ) => {
                if utc != b.epoch {
                    (None, "wrong_sample_time")
                } else if !length(position_km).is_finite() || length(position_km) < 6378.135 {
                    (None, "invalid_position")
                } else {
                    (Some(position_km), "ok")
                }
            }
        };
        let delta = pos
            .zip(origin)
            .map(|(p, o)| length(std::array::from_fn(|i| p[i] - o.position_km[i])));
        if let Some(d) = delta
            && selected.is_some_and(|(n, _)| n != name)
        {
            if !d.is_finite() {
                return Err(Error::Propagation);
            }
            worst = Some(worst.unwrap_or_default().max(d));
            let close = offset.is_some_and(|h| h.abs() < 1. / 60.);
            same &= close;
            conflict |= close && d > 5.;
            if let Some(h) = offset
                && h.abs() >= 6.
            {
                drift = Some(drift.unwrap_or_default().max(d * 24. / h.abs()));
            }
        }
        entries.push(Entry {
            source_id: name.into(),
            epoch: g.map(|a| a.epoch),
            epoch_offset_hours: offset,
            position_km: pos,
            delta_km: delta,
            delta_inclination_deg: g
                .zip(r)
                .map(|(a, b)| a.inclination_deg - b.inclination_deg)
                .filter(|d| d.is_finite()),
            delta_mean_motion_rev_per_day: g
                .zip(r)
                .map(|(a, b)| a.mean_motion_rev_per_day - b.mean_motion_rev_per_day)
                .filter(|d| d.is_finite()),
            status,
        });
    }
    let minutes = worst.zip(origin).and_then(|(d, o)| {
        let v = length(o.velocity_km_s);
        (v > 0.).then(|| d / v / 60.)
    });
    let (verdict, suspect_cause) = if let Some(km) = worst {
        classify(same || conflict, km, minutes, context)
    } else if sources.len() == 1 {
        (Verdict::SingleSource, None)
    } else {
        (Verdict::Unpropagatable, None)
    };
    Ok(Comparison {
        norad_id: id,
        reference_source: selected.map(|(n, _)| n.into()),
        reference_epoch: r.map(|a| a.epoch),
        entries,
        worst_delta_km: worst,
        exceeds_five_km: worst.map(|d| d > 5.),
        worst_phase_minutes: minutes,
        worst_drift_km_per_day: drift,
        verdict,
        suspect_cause,
    })
}

#[cfg(test)]
mod tests;
