use super::*;
use serde::Serialize;
use spacesafety_catalogue::{LeoStatus, Options, fusion::MeanRadius, scan_with_preferences};
use std::{collections::BTreeMap, ops::ControlFlow};

#[derive(Default, Serialize)]
struct Field {
    available: u64,
    fraction: Option<f64>,
    review: BTreeMap<&'static str, u64>,
}
#[derive(Default, Serialize)]
struct Gaps {
    total: u64,
    mass_only: u64,
    radius_only: u64,
    both: u64,
    by_class: BTreeMap<String, u64>,
}
#[derive(Default, Serialize)]
struct Group {
    objects: u64,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    applied_preferences: BTreeMap<String, u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    unused_preferences: BTreeMap<String, u64>,
    fields: BTreeMap<&'static str, Field>,
    by_class: BTreeMap<String, u64>,
    missing_physics: Gaps,
    quarantined_sources: BTreeMap<String, u64>,
}
impl Group {
    fn record(&mut self, class: &str, mass: bool, radius: bool) {
        self.objects += 1;
        *self.by_class.entry(class.into()).or_default() += 1;
        let gaps = &mut self.missing_physics;
        match (mass, radius) {
            (true, true) => return,
            (true, false) => gaps.radius_only += 1,
            (false, true) => gaps.mass_only += 1,
            (false, false) => gaps.both += 1,
        }
        gaps.total += 1;
        *gaps.by_class.entry(class.into()).or_default() += 1;
    }
    fn finish(mut self, keys: impl Iterator<Item = &'static str>) -> Self {
        for k in keys {
            let f = self.fields.entry(k).or_default();
            f.fraction = (self.objects > 0).then(|| f.available as f64 / self.objects as f64);
        }
        self
    }
}
pub(super) fn union(db: &Connection, wide: Option<&Connection>) -> Result<Value> {
    let [mut all, mut active, mut leo] = [(); 3].map(|_| Group::default());
    let summary = scan_with_preferences(db, wide, Options::default(), |entry| {
        let o = entry.object;
        let class = o
            .value("object_type")
            .or_else(|| o.value("object_class"))
            .unwrap_or("未分类");
        let mass = ["mass_kg", "adopted_mass_kg", "gcat_mass_kg"]
            .iter()
            .any(|k| o.value(k).is_some());
        let radius = matches!(o.mean_radius(), MeanRadius::Available { .. });
        let mut groups = [
            Some(&mut all),
            o.value("decay_date").is_none().then_some(&mut active),
            (entry.classification == Some(LeoStatus::Included)).then_some(&mut leo),
        ];
        for g in groups.iter_mut().flatten() {
            g.record(class, mass, radius);
            for key in entry.preferences.keys() {
                let group = if o.fields.get(key.as_str()).is_some_and(|f| f.manual) {
                    &mut g.applied_preferences
                } else {
                    &mut g.unused_preferences
                };
                *group.entry(key.clone()).or_default() += 1;
            }
            for (site, reason) in &o.quarantine {
                *g.quarantined_sources
                    .entry(format!("{site}/{reason}"))
                    .or_default() += 1;
            }
        }
        for (&key, res) in &o.fields {
            let diff = o.difference(key).filter(|d| d.needs_review());
            for g in groups.iter_mut().flatten() {
                let f = g.fields.entry(key).or_default();
                f.available += u64::from(res.selected.is_some());
                if let Some(d) = diff {
                    *f.review.entry(d.code()).or_default() += 1;
                }
            }
        }
        Ok(ControlFlow::Continue(()))
    })?;
    let keys = || {
        spacesafety::catalogue::CATALOGUE_FIELDS
            .iter()
            .filter(|f| f.projection.is_some())
            .map(|f| f.key)
    };
    let mut result = json!({"mode":"union","integrity":"ok","tables":summary.tables,"membership":summary.membership,
        "all":all.finish(keys()),"no_decay_report":active.finish(keys()),"leo":summary.satcat_present.then(||leo.finish(keys()))});
    if wide.is_some() {
        result["preferences"] = json!(summary.preferences);
    }
    Ok(result)
}

const OLD: [&str; 17] = [
    "name",
    "norad_id",
    "cospar_id",
    "object_class",
    "country",
    "launch_date",
    "launch_site",
    "decay_date",
    "mass_kg",
    "hard_body_radius_m",
    "cross_section_avg_m2",
    "span_m",
    "ballistic_coefficient",
    "rcs_size",
    "manufacturer",
    "bus",
    "orbit_type",
];
pub(super) fn legacy(db: &Connection) -> Result<Value> {
    let (mut all, mut active) = (Group::default(), Group::default());
    let conditions = OLD.map(|k| match k {
        "object_class" => format!("{k} IS NOT NULL AND {k} NOT IN ('','Unknown')"),
        "cospar_id" | "country" | "launch_date" | "launch_site" | "decay_date" | "rcs_size" => {
            format!("{k} IS NOT NULL AND {k}<>''")
        }
        _ => format!("{k} IS NOT NULL"),
    });
    let mut stmt = db.prepare(&format!(
        "SELECT COALESCE(NULLIF(object_class,''),'未分类'),{} FROM master_object",
        conditions.join(",")
    ))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let class: String = row.get(0)?;
        let mut present = [false; 17];
        for (i, p) in present.iter_mut().enumerate() {
            *p = row.get(i + 1)?;
        }
        for g in [Some(&mut all), (!present[7]).then_some(&mut active)]
            .into_iter()
            .flatten()
        {
            g.record(&class, present[8], present[9]);
            for (k, p) in OLD.into_iter().zip(present) {
                g.fields.entry(k).or_default().available += u64::from(p);
            }
        }
    }
    let mut tables = json!({});
    for t in [
        "satcat",
        "space_track_satcat",
        "discos_objects",
        "object_physics",
        "object_launch_info",
    ] {
        tables[t] = if db.table_exists(None, t)? {
            json!(db.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| {
                r.get::<_, i64>(0)
            })?)
        } else {
            Value::Null
        };
    }
    let mut conflicts = Value::Null;
    if db.table_exists(None, "master_conflict")? {
        conflicts = json!({});
        let mut q = db.prepare("SELECT field,count(*) FROM master_conflict GROUP BY field")?;
        let mut rows = q.query([])?;
        while let Some(row) = rows.next()? {
            conflicts[row.get::<_, String>(0)?] = json!(row.get::<_, i64>(1)?);
        }
    }
    Ok(
        json!({"mode":"legacy","integrity":"ok","all":all.finish(OLD.into_iter()),
        "no_decay_report":active.finish(OLD.into_iter()),"tables":tables,"conflicts":conflicts}),
    )
}
