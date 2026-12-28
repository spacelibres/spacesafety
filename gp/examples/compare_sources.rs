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
