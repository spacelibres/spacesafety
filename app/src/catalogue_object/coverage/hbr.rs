//! Aggregate registered source evidence without building a second catalogue.
use super::*;
use fusion::{MeanRadius, Object};
use serde::Serialize;
use std::collections::BTreeSet;

type Counts = BTreeMap<String, u64>;
fn inc(counts: &mut Counts, key: &str) {
    *counts.entry(key.to_owned()).or_default() += 1;
}

const CLUES: [&str; 8] = [
    "diameter_m",
    "adopted_diameter_m",
    "cross_section_avg_m2",
    "cross_section_median_m2",
    "hbr_median_m",
    "hbr_lo_m",
    "hbr_hi_m",
    "hbr_encap_m",
];

#[derive(Default, Serialize)]
struct Group {
    objects: u64,
    available: u64,
    missing: u64,
    selected_by: Counts,
    missing_reasons: Counts,
    by_class: BTreeMap<String, [u64; 2]>,
    by_status: BTreeMap<String, [u64; 2]>,
    missing_by_sources: Counts,
    missing_by_maker: Counts,
    missing_by_constellation: Counts,
    gaps_with_geometry: u64,
    gaps_without_geometry: u64,
    clues_by_provider: BTreeMap<String, Counts>,
    samples: Vec<Value>,
}
fn split(map: &mut BTreeMap<String, [u64; 2]>, key: &str, gap: bool) {
    let pair = map.entry(key.into()).or_default();
    pair[0] += 1;
    pair[1] += u64::from(gap);
}

struct Evidence<'a> {
    obj: &'a Object,
    status: &'a str,
    sites: String,
    class: &'a str,
    constellation: Option<String>,
    mean: MeanRadius,
    clues: BTreeSet<(&'static str, &'static str)>,
}

impl Group {
    fn add(&mut self, e: &Evidence<'_>) {
        self.objects += 1;
        let missing = !matches!(e.mean, MeanRadius::Available { .. });
        split(&mut self.by_class, e.class, missing);
        split(&mut self.by_status, e.status, missing);
        let o = e.obj;
        let reason = match e.mean {
            MeanRadius::Available { record, .. } => {
                self.available += 1;
                inc(&mut self.selected_by, o.records[record].provider());
                return;
            }
            MeanRadius::Invalid => "invalid_measurement",
            MeanRadius::Missing => "no_value",
            MeanRadius::Placeholder => "placeholder",
            MeanRadius::Quarantined => "quarantined",
        };
        self.missing += 1;
        inc(&mut self.missing_reasons, reason);
        inc(&mut self.missing_by_sources, &e.sites);
        inc(
            &mut self.missing_by_maker,
            o.value("manufacturer").unwrap_or("(unknown)"),
        );
        inc(
            &mut self.missing_by_constellation,
            e.constellation.as_deref().unwrap_or("(unknown)"),
        );
        if e.clues.iter().any(|(_, key)| CLUES[..4].contains(key)) {
            self.gaps_with_geometry += 1;
        } else {
            self.gaps_without_geometry += 1;
        }
        for &(site, key) in &e.clues {
            inc(self.clues_by_provider.entry(site.into()).or_default(), key);
        }
        if self.samples.len() < 20 {
            self.samples.push(json!({"norad_id":o.norad_id,"name":o.value("name"),"cospar_id":o.value("cospar_id"),
                "class":e.class,"manufacturer":o.value("manufacturer"),"sources":e.sites,"satcat":e.status,
                "reason":reason,"clues":e.clues,"diameter_m":o.value("diameter_m"),"cross_section_avg_m2":o.value("cross_section_avg_m2")}));
        }
    }
}
pub(super) struct Audit<'a> {
    all: Group,
    leo: Group,
    decay_reported: Group,
    no_report: Group,
    space_track_candidates: Group,
    classification: Option<rusqlite::Statement<'a>>,
}
impl Audit<'_> {
    pub(super) fn add(&mut self, o: &Object, status: &str) -> Result<()> {
        let mean = o.mean_radius();
        let mut clues = BTreeSet::new();
        let mut constellation = None;
        let mut sites = BTreeSet::new();
        if !matches!(mean, MeanRadius::Available { .. }) {
            for key in CLUES {
                if let Some(field) = o.fields.get(key) {
                    for c in field.candidates.iter().filter(|c| c.excluded.is_none()) {
                        clues.insert((o.records[c.record].provider(), key));
                    }
                }
            }
            for r in &o.records {
                if !o.quarantine.contains_key(r.provider()) {
                    sites.insert(r.provider());
                }
            }
            if let Some(stmt) = self.classification.as_mut() {
                constellation = stmt.query_row([o.norad_id], |r| r.get(0))?;
            }
        }
        let e = Evidence {
            obj: o,
            status,
            mean,
            clues,
            constellation,
            sites: if sites.is_empty() {
                "(none)".into()
            } else {
                sites.iter().copied().collect::<Vec<_>>().join("+")
            },
            class: o
                .value("object_type")
                .or_else(|| o.value("object_class"))
                .unwrap_or("(unknown)"),
        };
        self.all.add(&e);
        if status == LeoStatus::Included.code() {
            self.leo.add(&e);
        }
        if status == LeoStatus::DecayReported.code()
            || o.value("decay_date").is_some()
            || o.value("gcat_decay_date").is_some()
        {
            self.decay_reported.add(&e);
        } else {
            self.no_report.add(&e);
            if sites.contains("space-track") {
                self.space_track_candidates.add(&e);
            }
        }
        Ok(())
    }
}

fn audit_hbr(db: &Connection) -> Result<Value> {
    let has = db.table_exists(None, "object_classification")?;
    let mut report=Audit{
        classification:has.then(||db.prepare("SELECT CASE WHEN count(*)=1 THEN min(NULLIF(trim(constellation),'')) END FROM main.object_classification WHERE norad_id=?")).transpose()?,
        all:Group::default(),leo:Group::default(),decay_reported:Group::default(),no_report:Group::default(),space_track_candidates:Group::default()
    };
    let tables = scan_objects(
        db,
        Some(&mut |o, status| report.add(o, status)),
        None,
        false,
    )?;
    Ok(
        json!({"field":"hbr_mean_m","split_order":["objects","missing"],"tables":tables,
        "classification_present":has,"satcat_present":db.table_exists(None,"ct_satcat")?,
        "all":report.all,"leo":report.leo,"decay_reported":report.decay_reported,
        "no_decay_report":report.no_report,"space_track_candidates":report.space_track_candidates}),
    )
}

pub(crate) fn run() -> Result<Value> {
    let mut db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    let tx = db.transaction()?;
    let out = audit_hbr(&tx)?;
    tx.commit()?;
    Ok(out)
}
#[cfg(test)]
mod tests;
