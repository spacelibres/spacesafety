use crate::tools::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use spacesafety::catalogue::{Heights, LeoStatus, SatcatEntry};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    source: String,
    snapshot_received_ms: Option<u64>,
    records: Vec<Record>,
    #[serde(default)]
    missing: Vec<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    norad_id: u32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    kind: String,
    center: String,
    orbit_type: String,
    decay_date: String,
    perigee_km: Option<f64>,
    apogee_km: Option<f64>,
}
pub(super) fn schema() -> Value {
    let id = json!({"type":"integer","minimum":1,"maximum":u32::MAX});
    let height = json!({"type":["number","null"]});
    let code = json!({"type":"string","maxLength":32});
    json!({"type":"object","additionalProperties":false,"required":["source","records"],
        "properties":{"source":{"type":"string","enum":["celestrak_satcat"]},
        "snapshot_received_ms":{"type":["integer","null"],"minimum":0,"maximum":253402300799999_u64},
        "missing":{"type":"array","items":id,"uniqueItems":true,"maxItems":256},
        "records":{"type":"array","maxItems":256,"description":"1–256 unique IDs across records and missing. Empty decay_date means no reported decay.",
        "items":{"type":"object","additionalProperties":false,"required":["norad_id","center","orbit_type","decay_date"],
        "properties":{"norad_id":id,"name":{"type":"string","maxLength":256},"kind":code,"center":code,"orbit_type":code,"decay_date":code,
        "perigee_km":height,"apogee_km":height}}}}})
}
pub(super) fn call(args: Value) -> Result<Value> {
    let s: Sample = serde_json::from_value(args).map_err(|_| "invalid SATCAT arguments")?;
    let mut seen = BTreeSet::new();
    if s.source != "celestrak_satcat"
        || s.snapshot_received_ms.is_some_and(|t| t > 253402300799999)
        || !(1..=256).contains(&(s.records.len() + s.missing.len()))
        || s.records
            .iter()
            .map(|r| r.norad_id)
            .chain(s.missing.iter().copied())
            .any(|id| id == 0 || !seen.insert(id))
    {
        return Err("expected public SATCAT and 1–256 distinct positive NORAD IDs".into());
    }
    let mut items = Vec::new();
    let mut counts = BTreeMap::<_, usize>::new();
    for r in s.records {
        if r.name.chars().count() > 256
            || [&r.kind, &r.center, &r.orbit_type, &r.decay_date]
                .iter()
                .any(|v| v.chars().count() > 32)
        {
            return Err("SATCAT field too long".into());
        }
        let entry = SatcatEntry {
            name: &r.name,
            kind: &r.kind,
            center: &r.center,
            orbit_type: &r.orbit_type,
            decay_date: &r.decay_date,
            heights: r
                .perigee_km
                .zip(r.apogee_km)
                .map(|(perigee_km, apogee_km)| Heights {
                    perigee_km,
                    apogee_km,
                }),
        };
        let c = entry.classify();
        let status = entry.leo_status();
        if status == LeoStatus::Included {
            *counts.entry(c.object_class.code()).or_default() += 1
        }
        items.push(json!({"norad_id":r.norad_id,"leo_status":status.code(),"regime":c.regime.code(),"regime_basis":c.basis.code(),
            "object_class":c.object_class.code(),"constellation":c.constellation}));
    }
    let total: usize = counts.values().sum();
    Ok(
        json!({"source":s.source,"snapshot_received_ms":s.snapshot_received_ms,"missing":s.missing,
        "records":items,"in_orbit_leo":total,"in_orbit_leo_classes":counts}),
    )
}
