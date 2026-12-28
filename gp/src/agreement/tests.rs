use super::*;
#[test]
fn older_set_cannot_hide_a_simultaneous_conflict() {
    let a = gp();
    let b = MeanElements {
        mean_anomaly_deg: a.mean_anomaly_deg + 0.5,
        ..a
    };
    let c = MeanElements {
        epoch: a.epoch - Duration::seconds(61),
        ..a
    };
    let r = compare(
        42,
        &[
            ("a", Input::Elements(a)),
            ("b", Input::Elements(b)),
            ("c", Input::Elements(c)),
        ],
        Context::default(),
    )
    .unwrap();
    assert_eq!(r.suspect_cause, Some(Cause::SameEpochDisagreement));
    assert_eq!(r.exceeds_five_km, Some(true));
}
use crate::chrono::Duration;
fn gp() -> MeanElements {
    MeanElements {
        norad_id: 42,
        epoch: "2026-02-01T23:59:59.999999999Z".parse().unwrap(),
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
#[test]
fn boundaries() {
    let c = Context::default();
    assert_eq!(classify(true, 5., Some(0.), c).0, Verdict::Agree);
    assert_eq!(
        classify(true, 5.0001, Some(0.), c).1,
        Some(Cause::SameEpochDisagreement)
    );
    for (m, v) in [
        (2., Verdict::Agree),
        (2.0001, Verdict::Stale),
        (120., Verdict::Stale),
        (120.001, Verdict::Suspect),
    ] {
        assert_eq!(classify(false, 6000., Some(m), c).0, v);
    }
    for (a, u, cause) in [
        (None, false, Cause::HighOrbit),
        (Some(25000.), false, Cause::Unexplained),
        (Some(25001.), false, Cause::HighOrbit),
        (Some(40000.), true, Cause::UncontrolledObject),
    ] {
        assert_eq!(
            classify(
                false,
                6000.,
                Some(121.),
                Context {
                    semi_major_axis_km: a,
                    uncontrolled: u
                }
            )
            .1,
            Some(cause)
        );
    }
}
#[test]
fn exact_epoch_boundaries() {
    let a = gp();
    for gap in [
        Duration::seconds(60) - Duration::nanoseconds(1),
        Duration::seconds(60),
        Duration::hours(6) - Duration::nanoseconds(1),
        Duration::hours(6),
        Duration::days(7),
        Duration::days(7) + Duration::nanoseconds(1),
    ] {
        let b = MeanElements {
            epoch: a.epoch - gap,
            ..a
        };
        let out = compare(
            42,
            &[("b", Input::Elements(b)), ("a", Input::Elements(a))],
            Context::default(),
        )
        .unwrap();
        assert_eq!(out.reference_source.as_deref(), Some("a"));
        if gap > Duration::days(7) {
            assert_eq!(out.verdict, Verdict::Unpropagatable);
            assert_eq!(out.entries[0].status, "outside_time_domain");
            continue;
        }
        let pair = a.compare_joint(&b).unwrap();
        assert!((out.worst_delta_km.unwrap() * 1000. - pair.separation_m).abs() < 1e-7);
        assert_eq!(
            out.worst_drift_km_per_day.is_some(),
            gap >= Duration::hours(6)
        );
        assert_eq!(
            out.suspect_cause == Some(Cause::SameEpochDisagreement),
            gap < Duration::seconds(60)
        );
    }
}
#[test]
fn operator_is_not_a_fitted_epoch() {
    let a = gp();
    let position_km = state(&a, a.epoch).unwrap().position_km;
    for utc in [a.epoch, a.epoch - Duration::nanoseconds(1)] {
        let x = Input::Sample {
            utc,
            position_km,
            norad_id: 42,
        };
        let out = compare(
            42,
            &[("arc", x), ("gp", Input::Elements(a))],
            Context::default(),
        )
        .unwrap();
        assert!(out.entries[0].epoch.is_none() && out.worst_drift_km_per_day.is_none());
        if utc == a.epoch {
            assert_eq!(out.worst_delta_km, Some(0.));
            assert_eq!(out.verdict, Verdict::Agree)
        } else {
            assert_eq!(out.entries[0].status, "wrong_sample_time");
            assert!(out.worst_delta_km.is_none())
        }
    }
}
#[test]
fn invalid_and_single() {
    let s = ("a", Input::Elements(gp()));
    assert!(compare(43, &[s], Context::default()).is_err());
    assert!(compare(42, &[s, s], Context::default()).is_err());
    assert_eq!(
        compare(42, &[s], Context::default()).unwrap().verdict,
        Verdict::SingleSource
    );
    assert_eq!(
        compare(42, &[], Context::default()).unwrap().verdict,
        Verdict::Unpropagatable
    );
    let broken = MeanElements {
        epoch: gp().epoch + Duration::hours(1),
        eccentricity: 1.1,
        ..gp()
    };
    let mut inputs = [s, ("b", Input::Elements(broken)), ("0", s.1)];
    let first = compare(42, &inputs, Context::default()).unwrap();
    inputs.reverse();
    assert_eq!(first.reference_source.as_deref(), Some("0"));
    assert_eq!(first.entries[1].status, "invalid_elements");
    assert_eq!(
        first.reference_source,
        compare(42, &inputs, Context::default())
            .unwrap()
            .reference_source
    );
}
