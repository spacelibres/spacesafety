use super::*;

#[test]
fn minimum_is_not_a_typical_area() -> Result<(), Error> {
    let key = "cross_section_min_m2";
    let mut row = Record {
        table: "discos_objects",
        values: BTreeMap::from([
            ("norad_id", "42".into()),
            ("mass_kg", "0".into()),
            ("diameter_m", "0".into()),
            ("cross_section_avg_m2", "0".into()),
            ("cross_section_max_m2", "0".into()),
        ]),
        ..Default::default()
    };
    let other = Record {
        table: "keeptrack_object",
        values: BTreeMap::from([("norad_id", "42".into()), ("rcs_m2", "0".into())]),
        ..Default::default()
    };
    let prefs = BTreeMap::from([(key.to_string(), "discos_objects".into())]);
    for (raw, expected) in [
        ("0", true),
        ("0.0", true),
        ("0.25", true),
        ("-1", false),
        ("NaN", false),
        ("inf", false),
        ("", false),
        ("null", false),
    ] {
        row.values.insert(key, raw.into());
        let o = fuse(42, vec![row.clone(), other.clone()], &prefs)?;
        assert_eq!(o.value(key), expected.then_some(raw));
        assert_eq!(o.fields.get(key).is_some_and(|f| f.manual), expected);
        let views = o.enrichment();
        assert_eq!(views.providers["discos"].native.contains_key(key), expected);
        assert_eq!(
            views.providers["keeptrack"].extended.contains_key(key),
            expected
        );
        for k in [
            "mass_kg",
            "diameter_m",
            "cross_section_avg_m2",
            "cross_section_max_m2",
            "rcs_m2",
        ] {
            assert_eq!(o.value(k), None);
        }
    }
    row.values.insert(key, "0".into());
    let o = fuse(42, vec![row.clone(), row], &prefs)?;
    assert_eq!(o.value(key), None);
    assert_eq!(o.quarantine["discos"], "duplicate_rows");
    Ok(())
}
