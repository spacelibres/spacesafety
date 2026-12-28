//! Two illustrative fits for one object, compared at the later epoch.
use spacesafety_gp::MeanElements;
use spacesafety_gp::agreement::{Context, Input, compare};

fn main() {
    let first = MeanElements {
        norad_id: 42,
        epoch: "2026-02-01T00:00:00.123456789Z".parse().unwrap(),
        ephemeris_type: 0,
        inclination_deg: 52.,
        raan_deg: 33.,
        eccentricity: 0.0005,
        arg_perigee_deg: 88.,
        mean_anomaly_deg: 29.,
        mean_motion_rev_per_day: 15.4,
        bstar: 0.0001,
    };
    let second = MeanElements {
        epoch: "2026-02-01T00:01:00.123456789Z".parse().unwrap(),
        mean_anomaly_deg: 32.85,
        ..first
    };
    let comparison = first.compare_joint(&second).expect("valid GP pair");
    assert_eq!(comparison.joint_epoch, second.epoch);
    assert_eq!(comparison.epoch_offset_ns, 60_000_000_000);
    assert!(comparison.separation_km_per_day.is_none());
    // A missing source stays visible without changing the two usable fits.
    let sources = [
        ("first", Input::Elements(first)),
        ("second", Input::Elements(second)),
        ("third", Input::Unavailable),
    ];
    let report = compare(first.norad_id, &sources, Context::default()).unwrap();
    assert_eq!(report.reference_source.as_deref(), Some("second"));
    assert_eq!(report.entries[2].status, "unavailable");
    assert!((report.worst_delta_km.unwrap() * 1000. - comparison.separation_m).abs() < 1e-6);
    println!(
        "EME2000 at {}: separation {:.3} m",
        comparison.joint_epoch, comparison.separation_m
    );
}
