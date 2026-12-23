//! Fuse supplied catalogue rows without a database or runtime.
use spacesafety::catalogue::fusion::{Record, fuse};
use std::collections::BTreeMap;
fn main() -> Result<(), spacesafety::Error> {
    let rows = vec![
        Record {
            table: "space_track_satcat",
            values: BTreeMap::from([("norad_id", "42".into()), ("name", "Example".into())]),
            ..Record::default()
        },
        Record {
            table: "keeptrack_object",
            values: BTreeMap::from([("norad_id", "42".into()), ("purpose", "science".into())]),
            ..Record::default()
        },
    ];
    let object = fuse(42, rows, &BTreeMap::new())?;
    assert_eq!(object.value("name"), Some("Example"));
    assert_eq!(object.value("purpose"), Some("science"));
    assert_eq!(object.difference("purpose"), None);
    let enriched = object.enrichment();
    let kt = &enriched.providers["keeptrack"];
    assert_eq!(kt.native["purpose"].value, "science");
    assert_eq!(kt.filled["name"].provider, "space-track");
    assert_eq!(
        enriched.providers["space-track"].extended["purpose"].value,
        "science"
    );
    println!("{} catalogue fields", object.fields.len());
    // In a real application, check both directions in all three reference catalogues first.
    use spacesafety::catalogue::fusion::{ConfirmedIdentity, fuse_confirmed};
    let key = "2025-001A";
    let rows = [
        ("space_track_satcat", "100001"),
        ("sb_reference", "100001"),
        ("keeptrack_object", "0"),
    ]
    .into_iter()
    .map(|(table, id)| Record {
        table,
        values: BTreeMap::from([("norad_id", id.into()), ("cospar_id", key.into())]),
        ..Record::default()
    })
    .collect();
    let reference = ConfirmedIdentity {
        norad_id: 100001,
        cospar_id: key,
    };
    let confirmed = fuse_confirmed(reference, rows, &BTreeMap::new())?;
    assert_eq!(confirmed.value("norad_id"), Some("100001"));
    assert_eq!(
        confirmed.enrichment().providers["keeptrack"].filled["norad_id"].value,
        "100001"
    );
    // Two suppliers use different axes. Never take one value from each pair.
    let pairs = [
        ("object_launch_info", "0.2", "2.8"),
        ("keeptrack_object", "2.8", "0.2"),
    ];
    let shape = fuse(
        42,
        pairs
            .into_iter()
            .map(|(table, l, d)| Record {
                table,
                values: BTreeMap::from([
                    ("norad_id", "42".into()),
                    ("length_m", l.into()),
                    ("diameter_m", d.into()),
                ]),
                ..Record::default()
            })
            .collect(),
        &BTreeMap::new(),
    )?;
    assert_eq!(
        shape.fields["length_m"].selected,
        shape.fields["diameter_m"].selected
    );
    assert_eq!(shape.value("diameter_m"), Some("2.8"));
    let summary = fuse(
        42,
        vec![
            Record {
                table: "space_track_satcat",
                values: BTreeMap::from([("norad_id", "42".into()), ("period_min", "91".into())]),
                ..Default::default()
            },
            Record {
                table: "sb_reference",
                values: BTreeMap::from([
                    ("norad_id", "42".into()),
                    ("period_min", "90".into()),
                    ("inclination_deg", "0".into()),
                ]),
                ..Default::default()
            },
        ],
        &BTreeMap::new(),
    )?;
    assert_eq!(summary.value("period_min"), Some("90"));
    assert_eq!(summary.value("inclination_deg"), Some("0"));
    Ok(())
}
