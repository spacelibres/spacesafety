//! Shared CLI and MCP representation of source evidence.
use super::Result;
use serde_json::{Value, json};
use spacesafety::catalogue::{CATALOGUE_FIELDS, CatalogueField, fusion::Object};
use std::collections::{BTreeMap, BTreeSet};
pub type Fields = Vec<&'static CatalogueField>;
pub fn tables() -> BTreeMap<&'static str, Fields> {
    let mut out = BTreeMap::<_, Fields>::new();
    for f in CATALOGUE_FIELDS {
        if let Some((table, _)) = f.projection {
            out.entry(table).or_default().push(f);
        }
    }
    out
}

/// A projection can be absent even when another table from the same site exists.
/// Supplied rows do not establish which columns were available upstream.
#[derive(Default)]
struct FillAudit {
    confirmed: BTreeMap<&'static str, &'static str>,
    unverified: BTreeMap<&'static str, &'static str>,
    missing: BTreeSet<&'static str>,
}

fn enrichment(object: &Object, inventory: &Value, include: &dyn Fn(&str) -> bool) -> Value {
    use spacesafety::catalogue::fusion::{ViewField, ViewState};
    let mut views = object.enrichment();
    views.missing.retain(|key| include(key));
    let indices = |group: &BTreeMap<&'static str, ViewField<'_>>| {
        group
            .iter()
            .filter(|(key, _)| include(key))
            .map(|(&key, f)| (key, f.candidate))
            .collect::<BTreeMap<_, _>>()
    };
    let mut providers = json!({});
    let mut audit = BTreeMap::new();
    for (site, view) in views.providers {
        if view.state == ViewState::Present {
            let mut result = FillAudit::default();
            let mut observed = BTreeSet::new();
            for f in CATALOGUE_FIELDS.iter().filter(|f| f.provider() == site) {
                let Some((table, column)) = f.projection else {
                    continue;
                };
                if views.missing.contains(f.key) {
                    result.missing.insert(f.key);
                }
                let row = &inventory[table];
                if view.filled.contains_key(f.key)
                    && matches!(row["state"].as_str(), Some("observed" | "linked"))
                    && row["missing_columns"]
                        .as_array()
                        .is_some_and(|cols| !cols.iter().any(|c| c == column))
                {
                    observed.insert(f.key);
                }
            }
            for (&key, donor) in &view.filled {
                if include(key) {
                    let group = if observed.contains(key) {
                        &mut result.confirmed
                    } else {
                        &mut result.unverified
                    };
                    group.insert(key, donor.provider);
                }
            }
            audit.insert(site, json!({"confirmed":result.confirmed,"unverified":result.unverified,"missing":result.missing}));
        }
        let state = match view.state {
            ViewState::Present => "present",
            ViewState::Absent => "absent",
            ViewState::Quarantined => "quarantined",
        };
        providers[site] = json!({"state":state,"native":indices(&view.native),
            "filled":indices(&view.filled),"extended":indices(&view.extended)});
    }
    json!({"providers":providers,"missing":views.missing,"audit":audit})
}

pub fn render(
    object: Object,
    inventory: Value,
    choices: BTreeMap<String, String>,
    columns: &BTreeMap<&'static str, Fields>,
    include: &dyn Fn(&str) -> bool,
) -> Result<Value> {
    let id = object.norad_id;
    let mut fields = json!({});
    let mut unused = choices;
    unused.retain(|key, _| include(key));
    let mut selected = 0;
    let mut differing = 0;
    let mut review = 0;
    let mut providers = BTreeSet::new();
    for (&key, field) in &object.fields {
        if !include(key) {
            continue;
        }
        if field.manual {
            unused.remove(key);
        }
        let mut evidence = Vec::new();
        let mut unit = None;
        for c in &field.candidates {
            let r = &object.records[c.record];
            let def = columns[r.table]
                .iter()
                .find(|f| f.key == key)
                .ok_or("unregistered claim")?;
            unit = def.unit();
            evidence.push(json!({"record_index":c.record,"table":r.table,"feed":def.feed,"path":def.path,"column":def.projection.unwrap().1,"provider":r.provider(),"value":r.values[key],"observed_at":r.observed_at,"excluded":c.excluded}));
        }
        let index = field
            .selected
            .and_then(|i| field.candidates.iter().position(|c| c.record == i));
        if let Some(i) = field.selected {
            selected += 1;
            providers.insert(object.records[i].provider());
        }
        if field.differs {
            differing += 1;
        }
        let difference = object.difference(key);
        let needs_review = difference.is_some_and(|d| d.needs_review());
        review += usize::from(needs_review);
        let orbit = spacesafety::catalogue::fusion::ORBIT_SUMMARY_FIELDS.contains(&key);
        let reason =
            if index.is_none() && orbit && field.candidates.iter().any(|c| c.excluded.is_none()) {
                "orbit_withheld"
            } else if index.is_none() {
                "excluded"
            } else if field.manual {
                "manual"
            } else if orbit {
                "orbit_record"
            } else if difference
                == Some(spacesafety::catalogue::fusion::Difference::CheckDimensions)
                && object.fields["length_m"].selected == object.fields["diameter_m"].selected
            {
                "paired_dimensions"
            } else if field
                .candidates
                .iter()
                .filter(|c| c.excluded.is_none())
                .count()
                == 1
            {
                "single"
            } else {
                "priority"
            };
        fields[key] = json!({"value":object.value(key),"unit":unit,"selected_index":index,"reason":reason,"differs":field.differs,"difference":difference.map(|d|d.code()),"needs_review":needs_review,"evidence":evidence});
    }
    Ok(
        json!({"norad_id":id,"enrichment":enrichment(&object,&inventory,include),"selected_fields":selected,"differing_fields":differing,"review_fields":review,"selected_providers":providers,"quarantine":object.quarantine,"unused_preferences":unused,"tables":inventory,"fields":fields}),
    )
}
