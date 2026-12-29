//! Field-level catalogue evidence, independent of databases and transport.
//! Descriptive only. Never construct an orbit from individually selected values.
mod difference;
mod enrichment;
#[cfg(test)]
mod measurements;
mod orbit;
mod radius;
use super::CATALOGUE_FIELDS;
use crate::Error;
pub use difference::{Agreement, Difference};
pub use enrichment::{Enrichment, ProviderView, ViewField, ViewState};
pub use orbit::ORBIT_SUMMARY_FIELDS;
pub use radius::MeanRadius;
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
    /// Explicit source label only. A numeric range never establishes identity.
    pub fn is_analyst_id(&self) -> bool {
        self.records.iter().any(analyst_label)
    }
    pub fn value(&self, key: &str) -> Option<&str> {
        self.records.get(self.fields.get(key)?.selected?)?.get(key)
    }
}

fn analyst_label(record: &Record) -> bool {
    record.get("name").is_some_and(is_analyst_name)
}

/// Explicit analyst designation in a source name. Never infer it from a number.
pub fn is_analyst_name(name: &str) -> bool {
    const LABEL: &[u8] = b"Analyst Sat";
    name.as_bytes()
        .windows(LABEL.len())
        .any(|s| s.eq_ignore_ascii_case(LABEL))
}

type Issues = BTreeMap<&'static str, &'static str>;
fn identity(id: u32, records: &[Record], linked: Option<usize>) -> Result<Issues, Error> {
    let mut issues = Issues::new();
    let mut seen = BTreeSet::new();
    let mut ids = BTreeMap::<_, BTreeSet<_>>::new();
    let mut book = BTreeSet::new();
    let mut reference = None;
    for (index, r) in records.iter().enumerate() {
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
        if linked != Some(index)
            && r.table != "sb_status"
            && r.get("norad_id").and_then(|s| s.parse().ok()) != Some(id)
        {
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
    // A temporary number is not a durable join key, even for a manual choice.
    if records.iter().any(analyst_label) {
        for row in records {
            issues.entry(row.provider()).or_insert("analyst_id");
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
/// DISCOS xSectMin permits zero. This is not a mean area, RCS or radius.
pub fn valid_min_cross_section_m2(value: f64) -> bool {
    value.is_finite() && value >= 0.
}

fn excluded(r: &Record, key: &str, debris: bool) -> Option<&'static str> {
    let number = |k| r.get(k).and_then(|s| s.parse::<f64>().ok());
    if r.table == "keeptrack_object"
        && key == "name"
        && matches!(
            r.get(key),
            Some("UNKNOWN" | "TBA - TO BE ASSIGNED" | "UNKNOWN OBJECT")
        )
    {
        return Some("placeholder");
    }
    // A bare question mark is meaningful in GCAT uncertainty flags.
    if matches!(
        key,
        "manufacturer" | "configuration" | "motor" | "purpose" | "bus" | "gcat_dest"
    ) && r.get(key) == Some("?")
    {
        return Some("placeholder");
    }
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
    if matches!(key, "apogee_km" | "perigee_km") {
        if !number(key).is_some_and(f64::is_finite) {
            return Some("invalid_measurement");
        }
        if let (Some(a), Some(p)) = (number("apogee_km"), number("perigee_km"))
            && a.is_finite()
            && p.is_finite()
            && a < p
        {
            return Some("inverted_heights");
        }
    }
    if key == "cross_section_min_m2" {
        return (!number(key).is_some_and(valid_min_cross_section_m2))
            .then_some("invalid_measurement");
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
    resolve(norad_id, records, preferences, None)
}

/// A unique CelesTrak SATCAT mapping checked in the same snapshot as the source rows.
/// Callers must verify uniqueness in both directions across the full catalogues.
#[derive(Debug, Clone, Copy)]
pub struct ConfirmedIdentity<'a> {
    pub norad_id: u32,
    pub cospar_id: &'a str,
}

/// Structural check only. Uniqueness must be established separately.
pub fn complete_cospar(key: &str) -> bool {
    (9..=11).contains(&key.len())
        && key.is_ascii()
        && key.as_bytes()[4] == b'-'
        && key[..4]
            .bytes()
            .chain(key[5..8].bytes())
            .all(|b| b.is_ascii_digit())
        && &key[..4] >= "1957"
        && &key[5..8] != "000"
        && key[8..].bytes().all(|b| b.is_ascii_uppercase())
}

/// Link exactly one provisional KeepTrack row. Never accept the zero identifier as evidence.
/// Space-Track and Spacebook must independently agree with the supplied public reference.
pub fn fuse_confirmed(
    reference: ConfirmedIdentity<'_>,
    records: Vec<Record>,
    preferences: &BTreeMap<String, String>,
) -> Result<Object, Error> {
    let key = reference.cospar_id;
    if !complete_cospar(key) {
        return Err(Error::Invalid("incomplete COSPAR identifier"));
    }
    let mut linked = None;
    for table in ["space_track_satcat", "sb_reference", "keeptrack_object"] {
        let mut rows = records.iter().enumerate().filter(|(_, r)| r.table == table);
        let Some((index, r)) = rows.next() else {
            return Err(Error::Invalid("missing identity source"));
        };
        if rows.next().is_some() || r.get("cospar_id") != Some(key) {
            return Err(Error::Invalid("ambiguous identity"));
        }
        if table == "keeptrack_object" {
            if r.get("norad_id") != Some("0") {
                return Err(Error::Invalid("expected provisional row"));
            }
            linked = Some(index);
        }
    }
    let object = resolve(reference.norad_id, records, preferences, linked)?;
    if ["space-track", "spacebook", "keeptrack"]
        .iter()
        .any(|p| object.quarantine.contains_key(*p))
    {
        return Err(Error::Invalid("conflicting identity"));
    }
    Ok(object)
}

fn resolve(
    norad_id: u32,
    records: Vec<Record>,
    preferences: &BTreeMap<String, String>,
    linked: Option<usize>,
) -> Result<Object, Error> {
    if !(1..=999999999).contains(&norad_id) || records.is_empty() {
        return Err(Error::Invalid("invalid or missing object"));
    }
    let quarantine = identity(norad_id, &records, linked)?;
    let debris = records
        .iter()
        .any(|r| !quarantine.contains_key(r.provider()) && r.get("object_type") == Some("DEBRIS"));
    let mut fields = BTreeMap::<_, Resolution>::new();
    for (index, r) in records.iter().enumerate() {
        for &key in r.values.keys() {
            if r.get(key).is_none() {
                continue;
            }
            let reason = if linked == Some(index) && key == "norad_id" {
                Some("provisional_id")
            } else {
                quarantine
                    .get(r.provider())
                    .copied()
                    .or_else(|| excluded(r, key, debris))
            };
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
    let mut object = Object {
        norad_id,
        records,
        quarantine,
        fields,
    };
    object.keep_dimension_pair();
    object.select_orbit_summary();
    Ok(object)
}

#[test]
fn analyst_number_cannot_join_or_override() {
    for id in [81008, 270005, 290011, 42] {
        let mut rows = vec![
            Record {
                table: "sb_reference",
                values: BTreeMap::from([
                    ("norad_id", id.to_string()),
                    ("name", format!("{id} - ANALYST sat")),
                ]),
                ..Default::default()
            },
            Record {
                table: "keeptrack_object",
                values: BTreeMap::from([
                    ("norad_id", id.to_string()),
                    ("name", "TBA - TO BE ASSIGNED".into()),
                    ("manufacturer", "example".into()),
                ]),
                ..Default::default()
            },
        ];
        let prefs = BTreeMap::from([("manufacturer".into(), "keeptrack_object".into())]);
        let o = fuse(id, rows.clone(), &prefs).unwrap();
        assert!(o.is_analyst_id());
        assert_eq!(o.quarantine.len(), 2);
        assert!(o.fields.values().all(|r| r.selected.is_none() && !r.manual));
        assert_eq!(o.records[1].get("manufacturer"), Some("example"));
        assert!(o.enrichment().providers["keeptrack"].filled.is_empty());
        rows[0].values.insert("name", "UNKNOWN OBJECT".into());
        let normal = fuse(id, rows, &prefs).unwrap();
        assert!(!normal.is_analyst_id());
        assert_eq!(normal.value("manufacturer"), Some("example"));
    }
}
#[test]
fn temporary_names_are_evidence_only() {
    for name in [
        "UNKNOWN",
        " TBA - TO BE ASSIGNED ",
        "UNKNOWN OBJECT",
        "UNKNOWN OBJECT 12",
    ] {
        let row = Record {
            table: "keeptrack_object",
            values: BTreeMap::from([("norad_id", "1".into()), ("name", name.into())]),
            ..Default::default()
        };
        let obj = fuse(1, vec![row], &BTreeMap::new()).unwrap();
        assert_eq!(
            obj.value("name"),
            (name == "UNKNOWN OBJECT 12").then_some(name)
        );
        assert_eq!(obj.records[0].values["name"], name);
    }
}
#[test]
fn unknown_description_preserves_flags() {
    let row = |table, values| Record {
        table,
        values,
        ..Record::default()
    };
    let obj = fuse(
        1,
        vec![
            row(
                "keeptrack_object",
                BTreeMap::from([
                    ("norad_id", "1".into()),
                    ("motor", " ? ".into()),
                    ("manufacturer", "?".into()),
                    ("purpose", "Science?".into()),
                    ("configuration", "?".into()),
                ]),
            ),
            row(
                "object_launch_info",
                BTreeMap::from([
                    ("norad_id", "1".into()),
                    ("motor", "None".into()),
                    ("bus", "?".into()),
                ]),
            ),
            row(
                "sb_details",
                BTreeMap::from([
                    ("norad_id", "1".into()),
                    ("gcat_dest", "?".into()),
                    ("gcat_mass_flag", "?".into()),
                ]),
            ),
        ],
        &BTreeMap::from([("motor".into(), "keeptrack_object".into())]),
    )
    .unwrap();
    assert_eq!(obj.value("motor"), Some("None"));
    assert_eq!(obj.value("purpose"), Some("Science?"));
    assert_eq!(obj.value("gcat_mass_flag"), Some("?"));
    assert_eq!(
        obj.enrichment().providers["keeptrack"].filled["motor"].provider,
        "spacebook"
    );
    for k in ["manufacturer", "configuration", "bus", "gcat_dest", "motor"] {
        assert_eq!(obj.fields[k].candidates[0].excluded, Some("placeholder"));
    }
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
