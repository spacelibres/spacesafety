//! Aggregate only. Reuse the exact identity checks and source reader used by lookup.
use super::*;
use serde::Serialize;
use spacesafety_catalogue::{Options, query::elements::Report, scan_snapshot};

#[derive(Default, Serialize)]
struct Distances {
    samples: u64,
    failed: u64,
    max_m: Option<f64>,
    rms_m: Option<f64>,
    #[serde(skip)]
    norm: f64,
}
impl Distances {
    fn add(&mut self, sample: Option<f64>) {
        if let Some(x) = sample {
            self.samples += 1;
            self.max_m = Some(self.max_m.unwrap_or(0.).max(x));
            self.norm = self.norm.hypot(x);
            self.rms_m = Some(self.norm / (self.samples as f64).sqrt());
        } else {
            self.failed += 1
        }
    }
}
#[derive(Default, Serialize)]
struct Group {
    conflict_fields: BTreeMap<&'static str, u64>,
    conflict_reference: BTreeMap<&'static str, u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    separation: BTreeMap<&'static str, Distances>,
    objects: u64,
    selected: u64,
    reasons: BTreeMap<&'static str, u64>,
    #[serde(rename = "space-track")]
    track: BTreeMap<&'static str, u64>,
    spacebook: BTreeMap<&'static str, u64>,
}
impl Group {
    fn add(&mut self, r: &Report, samples: Option<[Option<f64>; 2]>) {
        if let Some(c) = &r.conflict {
            *self.conflict_reference.entry(c.reference).or_default() += 1;
            for &k in &c.fields {
                *self.conflict_fields.entry(k).or_default() += 1
            }
        }
        if let Some([now, later]) = samples {
            self.separation.entry("epoch").or_default().add(now);
            self.separation.entry("plus_24h").or_default().add(later);
        }
        self.objects += 1;
        self.selected += u64::from(r.selected_provider.is_some());
        *self.reasons.entry(r.reason).or_default() += 1;
        *self.track.entry(r.track.state).or_default() += 1;
        *self.spacebook.entry(r.spacebook.state).or_default() += 1;
    }
}
fn audit(db: &Connection, separation: bool) -> Result<Value> {
    let options = Options {
        elements: true,
        ..Options::default()
    };
    let mut all = Group::default();
    let mut leo = Group::default();
    let summary = scan_snapshot(db, options, |entry| {
        let report = entry.elements.ok_or("missing GP report")?;
        let samples = match (&report.track.elements, &report.spacebook.elements) {
            (Some(a), Some(b)) if separation && report.conflict.is_some() => {
                Some([0, 86_400_000].map(|offset| a.separation_m(b, offset).ok()))
            }
            _ => None,
        };
        all.add(&report, samples);
        if entry.classification == Some(LeoStatus::Included) {
            leo.add(&report, samples)
        }
        Ok(std::ops::ControlFlow::Continue(()))
    })?;
    Ok(json!({"all":all,"leo":leo,"satcat_present":summary.satcat_present}))
}
pub(crate) fn run(args: &[String]) -> Result<Value> {
    let separation = match args {
        [] => false,
        [s] if s == "--separation" => true,
        _ => return Err("expected catalogue-elements [--separation]".into()),
    };
    let mut db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    let tx = db.transaction()?;
    let value = audit(&tx, separation)?;
    tx.commit()?;
    Ok(value)
}
#[cfg(test)]
mod tests;
