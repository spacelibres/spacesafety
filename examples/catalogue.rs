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
    println!("{} catalogue fields", object.fields.len());
    Ok(())
}
