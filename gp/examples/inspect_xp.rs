//! Inspect a type 4 pair without initializing an ordinary SGP4 orbit.
use spacesafety_gp::{TleEpochError, tle};

fn main() -> Result<(), TleEpochError> {
    let first = "1 00005U 58002B   26361.23922388 +.00000000 -17124-1  11816 0 4 00016";
    let second = "2 00005  34.2562  78.4009 1835409 289.1086  81.7478 10.85587406000000";
    let record = tle::inspect(first, second)?;
    assert_eq!(record.norad_id, 5);
    assert_eq!(record.cospar_id.as_deref(), Some("1958-002B"));
    assert_eq!(record.ephemeris_type, 4);
    assert_eq!(record.fields_45_52, "-17124-1");
    assert_eq!(record.fields_54_61, " 11816 0");
    assert!(tle::inspect(first, &second[..68]).is_err());
    println!(
        "NORAD {} at {} UTC, type {}, inclination {} deg",
        record.norad_id,
        record.epoch.naive_utc(),
        record.ephemeris_type,
        record.inclination_deg
    );
    Ok(())
}
