//! Offline check with a public SGP4 test vector and a second estimate.
use spacesafety_gp::{
    Elements, MeanElements,
    agreement::{Context, Input, compare},
};

fn main() {
    let tle = Elements::from_tle(
        None,
        b"1 00005U 58002B   00179.78495062  .00000023  00000-0  28098-4 0  4753",
        b"2 00005  34.2682 348.7242 1859667 331.7664  19.3264 10.82419157413667",
    )
    .unwrap();
    let a = MeanElements::from(&tle);
    // Synthetic offsets demonstrate timing and units without storing an ephemeris.
    let orbit = spacesafety_gp::Orbit::from_gp(&a).unwrap();
    let points = [0, 60000].map(|dt| {
        let epoch_ms = a.epoch.timestamp_millis() + dt;
        let utc = spacesafety_gp::chrono::DateTime::from_timestamp_millis(epoch_ms).unwrap();
        let mut position_km = orbit
            .at_utc(utc, spacesafety_gp::Frame::Eme2000)
            .unwrap()
            .position_km;
        position_km[0] += 3.;
        position_km[1] += 4.;
        spacesafety_gp::arc::Position {
            epoch_ms,
            position_km,
        }
    });
    let profile = a.compare_arc(5, points).unwrap();
    assert!((profile.all.rms_km.unwrap() - 5.).abs() < 1e-10);
    let b = MeanElements {
        mean_anomaly_deg: a.mean_anomaly_deg + 0.01,
        ..a
    };
    let inputs = [("a", Input::Elements(a)), ("b", Input::Elements(b))];
    let report = compare(a.norad_id, &inputs, Context::default()).unwrap();
    assert!(report.worst_delta_km.is_some_and(|d| d > 0.));
    println!(
        "NORAD {} EME2000 {:?} km",
        report.norad_id, report.worst_delta_km
    );
}
