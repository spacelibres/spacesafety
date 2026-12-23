use super::*;
use crate::catalogue::fusion::{Record, fuse};
use std::collections::BTreeMap;
fn row(table: &'static str, values: &[(&'static str, &str)]) -> Record {
    let mut r = Record {
        table,
        ..Default::default()
    };
    r.values.insert("norad_id", "42".into());
    for &(k, v) in values {
        r.values.insert(k, v.into());
    }
    r
}
fn compare(rows: Vec<Record>) -> Object {
    fuse(42, rows, &BTreeMap::new()).unwrap()
}

#[test]
fn valid_days_only() {
    let leap = Some((2000, 2, 29));
    assert_eq!(day("sb_reference", "2/29/2000 12:00:00\u{202f}AM"), leap);
    assert_eq!(day("keeptrack_object", "2000-02-29T23:59:59.999Z"), leap);
    for s in [
        "1900-02-29",
        "2001-02-29",
        "2025-04-31",
        "2001-02-00",
        "0000-01-02",
        "2000-02-29T24:00:00Z",
        "2000-02-29T00:01:61Z",
        "2000-02-29T20:01:00+03:00",
        "2000-02-29Z",
        "2000-02-29…",
        "2000-02-29T01:01:01.Z",
        "1/2/2020 12:00:00 PM",
    ] {
        assert!(day("sb_reference", s).is_none(), "{s}");
    }
    assert!(day("keeptrack_object", "1/2/2020 12:00:00 AM").is_none());
}
#[test]
fn all_dates_and_precision() {
    let mut rows = vec![
        row("space_track_satcat", &[("launch_date", "1998-11-20")]),
        row("sb_reference", &[("launch_date", "11/20/1998 12:00:00 AM")]),
        row(
            "keeptrack_object",
            &[("launch_date", "1998-11-20T06:40:00.000Z")],
        ),
    ];
    let obj = compare(rows.clone());
    assert_eq!(obj.difference("launch_date"), Some(Difference::SameDay));
    assert!(obj.fields["launch_date"].differs);
    assert_eq!(obj.value("launch_date"), Some("1998-11-20"));
    rows[2].values.insert("launch_date", "1998-11-19".into());
    assert_eq!(
        compare(rows.clone()).difference("launch_date"),
        Some(Difference::DifferentValue)
    );
    rows[2].values.insert("launch_date", "unknown".into());
    assert_eq!(
        compare(rows).difference("launch_date"),
        Some(Difference::Unparsed)
    );
}
#[test]
fn decimal_and_epoch() {
    for (a, b) in [("53.100", "531e-1"), ("-0", "+0.000"), ("000.0030", "3E-3")] {
        assert!(decimal(a).is_some() && decimal(a) == decimal(b));
    }
    assert!(decimal("1.00000000000000001") != decimal("1"));
    for s in [
        "",
        "+",
        "-.",
        ".",
        "12 m",
        "NaN",
        "Infinity",
        "3e1e1",
        "1.0e-2147483648",
    ] {
        assert!(decimal(s).is_none(), "{s}");
    }
    let o = compare(vec![
        row(
            "space_track_satcat",
            &[
                ("inclination_deg", "0"),
                ("period_min", "91"),
                ("apogee_km", "400"),
            ],
        ),
        row(
            "sb_reference",
            &[
                ("inclination_deg", "0.00"),
                ("period_min", "91.01"),
                ("apogee_km", "400 m"),
            ],
        ),
    ]);
    assert_eq!(
        o.difference("inclination_deg"),
        Some(Difference::SameNumber)
    );
    assert_eq!(o.difference("period_min"), Some(Difference::UnknownEpoch));
    // A unit suffix is not a numeric altitude. Retain it only as rejected evidence.
    assert_eq!(o.difference("apogee_km"), None);
    assert_eq!(
        o.fields["apogee_km"].candidates[1].excluded,
        Some("invalid_measurement")
    );
    assert_eq!(o.value("apogee_km"), Some("400"));
}
#[test]
fn axis_requires_two_complete_eligible_pairs() {
    let mut rows = vec![
        row(
            "keeptrack_object",
            &[("length_m", "4.1"), ("diameter_m", "0.3")],
        ),
        row(
            "object_launch_info",
            &[("length_m", "0.30"), ("diameter_m", "4.10")],
        ),
    ];
    for key in ["length_m", "diameter_m"] {
        assert_eq!(
            compare(rows.clone()).difference(key),
            Some(Difference::CheckDimensions)
        );
    }
    rows.push(row("discos_objects", &[("diameter_m", "1.2")]));
    let with_extra = compare(rows.clone());
    assert_eq!(
        with_extra.difference("length_m"),
        Some(Difference::CheckDimensions)
    );
    assert_eq!(with_extra.fields["diameter_m"].candidates.len(), 3);
    assert_eq!(with_extra.value("diameter_m"), Some("4.10"));
    rows[2].values.insert("diameter_m", "0".into());
    assert_eq!(
        compare(rows.clone()).difference("length_m"),
        Some(Difference::CheckDimensions)
    );
    rows[0].values.remove("length_m");
    assert_eq!(
        compare(rows.clone()).difference("diameter_m"),
        Some(Difference::DifferentValue)
    );
    assert_eq!(compare(rows).difference("length_m"), None);
}
#[test]
fn crossed_axes_preserve_choices_and_source_rows() {
    let mut rows = vec![
        row(
            "keeptrack_object",
            &[("length_m", "2.8"), ("diameter_m", "0.2")],
        ),
        row(
            "object_launch_info",
            &[("length_m", "2e-1"), ("diameter_m", "2.80")],
        ),
        row("discos_objects", &[("diameter_m", "1.5")]),
    ];
    for _ in 0..2 {
        rows.reverse();
        for (l, d, want_l, want_d) in [
            ("", "", "2e-1", "2.80"),
            ("keeptrack_object", "", "2.8", "0.2"),
            ("", "keeptrack_object", "2.8", "0.2"),
            ("", "object_launch_info", "2e-1", "2.80"),
            ("", "discos_objects", "2e-1", "1.5"),
            ("keeptrack_object", "object_launch_info", "2.8", "2.80"),
            ("invalid", "unknown", "2e-1", "2.80"),
        ] {
            let prefs = BTreeMap::from([
                ("length_m".into(), l.into()),
                ("diameter_m".into(), d.into()),
            ]);
            let o = fuse(42, rows.clone(), &prefs).unwrap();
            assert_eq!(o.value("length_m"), Some(want_l));
            assert_eq!(o.value("diameter_m"), Some(want_d));
            assert_eq!(
                o.difference("diameter_m"),
                Some(Difference::CheckDimensions)
            );
            let views = o.enrichment();
            assert_eq!(views.providers["keeptrack"].native["length_m"].value, "2.8");
            assert_eq!(
                views.providers["spacebook"].native["diameter_m"].value,
                "2.80"
            );
        }
    }
    rows[0].values.insert("length_m", "2.80001".into());
    let non_cross = compare(rows.clone());
    assert_eq!(non_cross.value("diameter_m"), Some("0.2"));
    assert_eq!(
        non_cross.difference("length_m"),
        Some(Difference::DifferentValue)
    );
    rows[0].values.insert("length_m", "2.8".into());
    rows[0].values.insert("cospar_id", "2000-001B".into());
    rows.push(row("space_track_satcat", &[("cospar_id", "2000-001A")]));
    let isolated = compare(rows);
    assert_eq!(isolated.difference("length_m"), None);
    assert!(isolated.quarantine.contains_key("keeptrack"));
}
