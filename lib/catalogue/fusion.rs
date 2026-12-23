//! Field-level catalogue evidence, independent of databases and transport.
//! Descriptive only. Never construct an orbit from individually selected values.
use super::CATALOGUE_FIELDS;
use crate::Error;
use std::collections::{BTreeMap, BTreeSet};

/// One projected row. Keys are CatalogueField::key, values are source text or
/// lossless numeric strings. Never collapse duplicate rows before calling fuse.
#[derive(Debug, Clone, Default)]
pub struct Record {
    pub table: &'static str,
    pub observed_at: Option<String>,
    pub values: BTreeMap<&'static str, String>,
}
impl Record {
    pub fn provider(&self) -> &'static str {
        CATALOGUE_FIELDS
            .iter()
            .find(|f| f.projection.is_some_and(|(table, _)| table == self.table))
            .map_or("unknown", |f| f.provider())
    }
    fn get(&self, key: &str) -> Option<&str> {
        self.values
            .get(key)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null"))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub record: usize,
    pub excluded: Option<&'static str>,
}
#[derive(Debug, Clone, Default)]
pub struct Resolution {
    pub candidates: Vec<Candidate>,
    pub selected: Option<usize>,
    pub differs: bool,
    pub manual: bool,
}
#[derive(Debug, Clone)]
pub struct Object {
    pub norad_id: u32,
    pub records: Vec<Record>,
    pub quarantine: BTreeMap<&'static str, &'static str>,
    pub fields: BTreeMap<&'static str, Resolution>,
}
impl Object {
    pub fn value(&self, key: &str) -> Option<&str> {
        self.records.get(self.fields.get(key)?.selected?)?.get(key)
    }
}

type Issues = BTreeMap<&'static str, &'static str>;
fn identity(id: u32, records: &[Record]) -> Result<Issues, Error> {
    let mut issues = Issues::new();
    let mut seen = BTreeSet::new();
    let mut ids = BTreeMap::<_, BTreeSet<_>>::new();
    let mut book = BTreeSet::new();
    let mut reference = None;
    for r in records {
        let provider = r.provider();
        if provider == "unknown"
            || r.values.keys().any(|key| {
                !CATALOGUE_FIELDS
                    .iter()
                    .any(|f| f.key == *key && f.projection.is_some_and(|(t, _)| t == r.table))
            })
        {
            return Err(Error::Invalid("unregistered catalogue column"));
        }
        if !seen.insert(r.table) {
            issues.insert(provider, "duplicate_rows");
        }
        if r.table != "sb_status" && r.get("norad_id").and_then(|s| s.parse().ok()) != Some(id) {
            return Err(Error::Invalid("different NORAD number"));
        }
        if let Some(value) = r.get("cospar_id") {
            ids.entry(provider)
                .or_default()
                .insert(value.to_ascii_uppercase());
        }
        if r.table == "sb_reference" {
            reference = r.get("comspoc_id");
        }
        if let Some(s) = r.get("comspoc_id").or_else(|| r.get("spacebook_id")) {
            book.insert(s.to_ascii_lowercase());
        }
    }
    if book.len() > 1
        || records.iter().any(|r| {
            r.table == "sb_status" && (reference.is_none() || r.get("spacebook_id") != reference)
        })
    {
        issues.insert("spacebook", "source_id_conflict");
    }
    for (&p, values) in &ids {
        if values.len() > 1 {
            issues.entry(p).or_insert("cospar_conflict");
        }
    }
    let valid = ids
        .iter()
        .filter(|(p, _)| !issues.contains_key(**p))
        .flat_map(|(_, v)| v)
        .collect::<BTreeSet<_>>();
    if valid.len() > 1 {
        let anchor = ids
            .get("space-track")
            .filter(|_| !issues.contains_key("space-track"));
        for r in records {
            let p = r.provider();
            if anchor.is_none() || ids.get(p) != anchor {
                issues.entry(p).or_insert("cospar_conflict");
            }
        }
    }
    Ok(issues)
}
fn rank(key: &str, r: &Record) -> (usize, usize, &'static str) {
    let order = match key {
        "diameter_m" => ["keeptrack", "spacebook", "discos", "space-track"],
        "shape" => ["discos", "keeptrack", "spacebook", "space-track"],
        "cospar_id" => ["space-track", "discos", "spacebook", "keeptrack"],
        _ => ["space-track", "spacebook", "discos", "keeptrack"],
    };
    let sub = match r.table {
        "sb_reference" | "sb_status" => 0,
        "sb_details" | "object_physics" | "object_launch_info" => 1,
        "satcat" => 3,
        _ => 2,
    };
    (
        order.iter().position(|p| *p == r.provider()).unwrap_or(4),
        sub,
        r.table,
    )
}
fn excluded(r: &Record, key: &str, debris: bool) -> Option<&'static str> {
    let number = |k| r.get(k).and_then(|s| s.parse::<f64>().ok());
    if r.table == "object_physics"
        && key != "norad_id"
        && number("adopted_mass_kg") == Some(5.)
        && number("hbr_mean_m") == Some(5.)
    {
        return Some("placeholder");
    }
    if debris
        && r.table == "keeptrack_object"
        && matches!(
            key,
            "launch_mass_kg" | "dry_mass_kg" | "span_m" | "length_m"
        )
        && matches!(number(key), Some(1. | 2. | 5. | 10. | 20. | 100.))
    {
        return Some("placeholder");
    }
    if key.ends_with("_kg") || key.ends_with("_m") || key.ends_with("_m2") || key == "period_min" {
        if !number(key).is_some_and(|v| v.is_finite() && v > 0.) {
            return Some("invalid_measurement");
        }
    } else if key.ends_with("_deg") && !number(key).is_some_and(|v| (0.0..=180.).contains(&v)) {
        return Some("invalid_angle");
    }
    None
}

/// Preferences map a semantic key to an exact source table. Missing or rejected
/// preferences never override identity and measurement checks.
pub fn fuse(
    norad_id: u32,
    records: Vec<Record>,
    preferences: &BTreeMap<String, String>,
) -> Result<Object, Error> {
    if !(1..=999999999).contains(&norad_id) || records.is_empty() {
        return Err(Error::Invalid("invalid or missing object"));
    }
    let quarantine = identity(norad_id, &records)?;
    let debris = records
        .iter()
        .any(|r| !quarantine.contains_key(r.provider()) && r.get("object_type") == Some("DEBRIS"));
    let mut fields = BTreeMap::<_, Resolution>::new();
    for (index, r) in records.iter().enumerate() {
        for &key in r.values.keys() {
            if r.get(key).is_none() {
                continue;
            }
            let reason = quarantine
                .get(r.provider())
                .copied()
                .or_else(|| excluded(r, key, debris));
            fields.entry(key).or_default().candidates.push(Candidate {
                record: index,
                excluded: reason,
            });
        }
    }
    for (&key, result) in &mut fields {
        let requested = preferences.get(key).map(String::as_str);
        let mut eligible = result
            .candidates
            .iter()
            .filter(|c| c.excluded.is_none())
            .map(|c| c.record);
        let mut distinct = BTreeSet::new();
        for i in eligible.clone() {
            distinct.insert(records[i].get(key));
        }
        result.differs = distinct.len() > 1;
        result.selected = eligible.find(|i| Some(records[*i].table) == requested);
        result.manual = result.selected.is_some();
        if !result.manual {
            result.selected = result
                .candidates
                .iter()
                .filter(|c| c.excluded.is_none())
                .map(|c| c.record)
                .min_by_key(|i| rank(key, &records[*i]));
        }
    }
    Ok(Object {
        norad_id,
        records,
        quarantine,
        fields,
    })
}

#[test]
fn choice_and_placeholder_are_order_independent() {
    let a = Record {
        table: "space_track_satcat",
        values: BTreeMap::from([
            ("norad_id", "1".into()),
            ("name", "first".into()),
            ("object_type", "DEBRIS".into()),
        ]),
        ..Record::default()
    };
    let b = Record {
        table: "keeptrack_object",
        values: BTreeMap::from([
            ("norad_id", "1".into()),
            ("name", "other".into()),
            ("launch_mass_kg", "10".into()),
        ]),
        ..Record::default()
    };
    for rows in [vec![a.clone(), b.clone()], vec![b.clone(), a.clone()]] {
        let obj = fuse(1, rows.clone(), &BTreeMap::new()).unwrap();
        assert_eq!(obj.value("name"), Some("first"));
        let chosen = fuse(
            1,
            rows,
            &BTreeMap::from([
                ("name".into(), "keeptrack_object".into()),
                ("launch_mass_kg".into(), "keeptrack_object".into()),
            ]),
        )
        .unwrap();
        assert_eq!(chosen.value("name"), Some("other"));
        assert_eq!(chosen.value("launch_mass_kg"), None);
    }
    assert!(fuse(2, vec![a], &BTreeMap::new()).is_err());
}
