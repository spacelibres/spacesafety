//! Statistics only. A trace is retained for at most twenty objects.
use super::*;
use serde::Serialize;
use spacesafety::encounter::Sample;
use spacesafety_gp::{
    MeanElements,
    arc::{Position, Profile},
};

pub(super) fn selected(db: &Connection) -> Result<BTreeSet<u32>> {
    if !historical::has_selected(db)? {
        return Err("operator catalogue unavailable".into());
    }
    let mut stmt=db.prepare("SELECT DISTINCT o.norad_id FROM objects o JOIN catalog c ON c.object_id=o.id
      JOIN trajectories t ON t.id=c.trajectory_id AND t.object_id=o.id AND t.operator_id=o.operator_id AND t.state_source=c.state_source
      WHERE o.norad_id BETWEEN 1 AND 999999999 AND c.state_source='operator_ephemeris' AND t.upload_type='definitive'")?;
    Ok(stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

#[derive(Serialize)]
struct Estimate {
    element_epoch: DateTime<Utc>,
    profile: Profile,
}

#[derive(Serialize)]
pub(super) struct Trace {
    norad_id: u32,
    format: String,
    start_ms: i64,
    end_ms: i64,
    input_samples: usize,
    distinct_models: usize,
    providers: BTreeMap<String, Estimate>,
    rejected: BTreeMap<String, &'static str>,
}
impl Trace {
    pub fn read(id: u32, format: &str, samples: &[Sample], sources: &Sources) -> Result<Self> {
        let mut providers = BTreeMap::new();
        let mut rejected = sources.rejected.clone();
        let mut seen: Vec<(MeanElements, Profile)> = Vec::new();
        for (name, input) in &sources.items {
            let Input::Elements(g) = input else { continue };
            let profile = if let Some((_, p)) = seen.iter().find(|(prev, _)| prev == g) {
                *p
            } else {
                let points = samples.iter().map(|s| Position {
                    epoch_ms: s.epoch_ms,
                    position_km: s.state.r,
                });
                let Ok(p) = g.compare_arc(id.into(), points) else {
                    rejected.insert(name.clone(), "invalid_model_or_arc");
                    continue;
                };
                seen.push((*g, p));
                p
            };
            providers.insert(
                name.clone(),
                Estimate {
                    element_epoch: g.epoch,
                    profile,
                },
            );
        }
        Ok(Self {
            norad_id: id,
            format: format.into(),
            start_ms: samples.first().ok_or("empty trajectory")?.epoch_ms,
            end_ms: samples.last().ok_or("empty trajectory")?.epoch_ms,
            input_samples: samples.len(),
            distinct_models: seen.len(),
            providers,
            rejected,
        })
    }
}
#[derive(Serialize, Default)]
struct Total {
    objects: u64,
    samples: u64,
    outside_time_domain: u64,
    decayed: u64,
    propagation_failed: u64,
    peak_km: Option<f64>,
    peak_norad_id: Option<u32>,
    peak_epoch_ms: Option<i64>,
}
#[derive(Serialize, Default)]
pub(super) struct Summary {
    arcs: usize,
    with_positions: usize,
    input_samples: usize,
    distinct_models: usize,
    skipped: BTreeMap<&'static str, usize>,
    providers: BTreeMap<String, Total>,
    details: Vec<Trace>,
}
impl Summary {
    pub fn add(&mut self, id: u32, sources: &mut Sources) {
        let Some(trace) = sources.arc.take() else {
            let reason = sources
                .rejected
                .get("object")
                .or_else(|| sources.rejected.get("operator_ephemeris"))
                .copied()
                .unwrap_or("missing_operator_arc");
            *self.skipped.entry(reason).or_default() += 1;
            return;
        };
        self.arcs += 1;
        self.input_samples += trace.input_samples;
        self.distinct_models += trace.distinct_models;
        self.with_positions +=
            usize::from(trace.providers.values().any(|v| v.profile.all.samples > 0));
        for (name, estimate) in &trace.providers {
            let p = &estimate.profile;
            let t = self.providers.entry(name.clone()).or_default();
            t.objects += 1;
            t.samples += p.all.samples;
            t.outside_time_domain += p.outside_time_domain;
            t.decayed += p.decayed;
            t.propagation_failed += p.propagation_failed;
            if p.all.max_km > t.peak_km {
                t.peak_km = p.all.max_km;
                t.peak_norad_id = Some(id);
                t.peak_epoch_ms = p.all.peak_epoch_ms;
            }
        }
        if self.details.len() < 20 {
            self.details.push(trace)
        }
    }
}
