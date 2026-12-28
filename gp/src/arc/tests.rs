use super::*;
fn model() -> MeanElements {
    MeanElements {
        norad_id: 42,
        epoch: "2026-01-01T00:00:00Z".parse().unwrap(),
        mean_motion_rev_per_day: 15.4,
        eccentricity: 0.0005,
        raan_deg: 33.,
        inclination_deg: 52.,
        mean_anomaly_deg: 29.,
        arg_perigee_deg: 88.,
        bstar: 0.0001,
        ephemeris_type: 0,
    }
}
fn offset(g: &MeanElements, ms: i64, km: f64) -> Position {
    let mut p = Orbit::from_gp(g)
        .unwrap()
        .at(ms, Frame::Eme2000)
        .unwrap()
        .position_km;
    p[0] += km;
    Position {
        epoch_ms: g.epoch.timestamp_millis() + ms,
        position_km: p,
    }
}
#[test]
fn analytic_rms_and_bounds() {
    let g = model();
    let mut pts = [
        offset(&g, -604800000, 3.),
        offset(&g, 0, 4.),
        offset(&g, 21600000, 5.),
        offset(&g, 86400000, 5.),
        offset(&g, 604800000, 0.),
    ]
    .to_vec();
    let mut end = pts[4];
    end.epoch_ms += 1;
    pts.push(end);
    let p = g.compare_arc(42, pts).unwrap();
    assert_eq!(p.input_samples, 6);
    assert_eq!(p.outside_time_domain, 1);
    assert_eq!(p.all.samples, 5);
    assert_eq!(
        p.all.peak_epoch_ms,
        Some(g.epoch.timestamp_millis() + 21600000)
    );
    assert!((p.all.rms_km.unwrap() - 15f64.sqrt()).abs() < 1e-10);
    assert_eq!(
        [
            p.before_epoch.samples,
            p.zero_to_under_six_hours.samples,
            p.six_to_under_24_hours.samples,
            p.day_to_week.samples
        ],
        [1, 1, 1, 2]
    );
}
#[test]
fn no_false_zero_or_rounded_epoch() {
    let mut g = model();
    let past = offset(&g, -604800000, 0.);
    let start = offset(&g, 0, 0.);
    g.epoch += crate::chrono::Duration::nanoseconds(1);
    let out = g.compare_arc(42, [past]).unwrap();
    assert_eq!(out.outside_time_domain, 1);
    assert_eq!(out.all, Distances::default());
    assert_eq!(g.compare_arc(42, [start]).unwrap().before_epoch.samples, 1);
}
#[test]
fn reject_invalid_arcs() {
    let g = model();
    let a = offset(&g, 0, 0.);
    assert_eq!(g.compare_arc(41, [a]), Err(Error::Elements));
    assert_eq!(g.compare_arc(42, []), Err(Error::Time));
    assert_eq!(g.compare_arc(42, [a, a]), Err(Error::Time));
    assert_eq!(g.compare_arc(42, [offset(&g, 10, 0.), a]), Err(Error::Time));
    for p in [[0.; 3], [f64::NAN, 7000., 1.], [f64::INFINITY, 0., 0.]] {
        assert_eq!(
            g.compare_arc(
                42,
                [Position {
                    position_km: p,
                    ..a
                }]
            ),
            Err(Error::Elements)
        );
    }
}
