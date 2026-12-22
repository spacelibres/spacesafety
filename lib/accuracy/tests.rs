use super::*;
use crate::State;
fn point(t: i64, x: f64) -> Sample {
    Sample {
        epoch_ms: t,
        state: State {
            r: [0., 7000., x],
            v: [0., 0., 7.5],
        },
        position_covariance_km2: Some([[1e-6, 0., 0.], [0., 4e-6, 0.], [0., 0., 9e-6]]),
    }
}
fn grid(x: f64) -> [Sample; 2] {
    [point(0, x), point(1000, x)]
}
const OPTIONS: Comparison = Comparison {
    horizon_ms: 500,
    max_gap_ms: 1000,
};
#[test]
fn rotated_frame_and_statistics() {
    let reference = grid(0.);
    let mut a = grid(0.012);
    let mut b = grid(-0.006);
    b[1].position_covariance_km2 = None;
    for p in &mut a {
        p.state.r[0] = -0.002;
        p.state.r[1] += 0.001;
    }
    let report = OPTIONS.evaluate(&reference, [a.as_slice(), &b]).unwrap();
    let d = report.evaluations[0].difference.unwrap();
    assert!((d.error_m[0] - 1.).abs() < 1e-8);
    assert_eq!(&d.error_m[1..], &[12., -2.]);
    assert_eq!(d.sigma_m, Some([2., 3., 1.]));
    assert!(d.reference_interpolated && d.prediction_interpolated);
    let [_, t, _] = report.rtn.unwrap();
    assert_eq!(
        (t.mean_m, t.population_std_m, t.rms_m),
        (3., 9., 90f64.sqrt())
    );
    assert_eq!(t.sigma_count, 1);
    assert_eq!(t.fraction_outside_3_sigma, Some(1.));
    assert_eq!(t.mean_absolute_z, Some(4.));
    assert_eq!(t.error_cdf[0].value, -6.);
    assert_eq!(t.error_cdf[1].cumulative_probability, 1.);
}
#[test]
fn boundaries_and_gaps() {
    use Unavailable::*;
    let r = grid(0.);
    let late = [point(1000, 0.), point(2000, 0.)];
    let short = [point(0, 0.), point(200, 0.)];
    let exact = [point(0, 0.), point(500, 0.)];
    let report = Comparison {
        max_gap_ms: 0,
        ..OPTIONS
    }
    .evaluate(&r, [late.as_slice(), &short, &r, &exact])
    .unwrap();
    assert!(report.rtn.is_none());
    for (e, expected) in report.evaluations.iter().zip([
        PredictionWindow,
        PredictionGap,
        ReferenceGap,
        PredictionGap,
    ]) {
        assert_eq!(e.difference.unwrap_err(), expected);
    }
    assert_eq!(report.evaluations[3].prediction_index, 0);
    assert_eq!(
        OPTIONS.evaluate(&r, [late.as_slice()]).unwrap().evaluations[0]
            .difference
            .unwrap_err(),
        ReferenceWindow
    );
    let report = Comparison {
        horizon_ms: 1000,
        max_gap_ms: 0,
    }
    .evaluate(&r, [r.as_slice()])
    .unwrap();
    assert_eq!(report.compared, 1);
    assert_eq!(report.evaluations[0].difference.unwrap().error_m, [0.; 3]);
}
#[test]
fn invalid_covariance_is_not_zero() {
    let mut a = grid(0.);
    a[0].position_covariance_km2.as_mut().unwrap()[0][0] = -1e-8;
    let report = OPTIONS.evaluate(&grid(0.), [a.as_slice()]).unwrap();
    let [r, _, _] = report.rtn.unwrap();
    assert_eq!(r.rms_m, 0.);
    assert_eq!(r.sigma_count, 0);
    assert!(r.fraction_outside_3_sigma.is_none());
    assert!(r.absolute_z_cdf.is_empty());
}
#[test]
fn reject_invalid_inputs() {
    let good = grid(0.);
    let mut bad = good;
    bad[1].epoch_ms = 0;
    assert!(OPTIONS.evaluate(&good, [bad.as_slice()]).is_err());
    assert!(
        Comparison {
            horizon_ms: i64::MAX,
            ..OPTIONS
        }
        .evaluate(&good, [good.as_slice()])
        .is_err()
    );
    assert!(
        Comparison {
            max_gap_ms: -1,
            ..OPTIONS
        }
        .evaluate(&good, [good.as_slice()])
        .is_err()
    );
    for p in &mut bad {
        p.state.v = [0.; 3]
    }
    bad[1].epoch_ms = 1000;
    assert!(OPTIONS.evaluate(&bad, [good.as_slice()]).is_err());
}
#[test]
fn correlated_axes_and_exact_threshold() {
    let mut reference = grid(0.);
    for p in &mut reference {
        p.state.r = [5000., 5000., 0.];
        p.state.v = [-5., 5., 0.];
        p.position_covariance_km2 = None;
    }
    let mut prediction = reference;
    for p in &mut prediction {
        p.state.r[2] = 0.003;
        p.position_covariance_km2 = Some([[5e-6, 4e-6, 0.], [4e-6, 5e-6, 0.], [0., 0., 1e-6]]);
    }
    let result = OPTIONS
        .evaluate(&reference, [prediction.as_slice()])
        .unwrap();
    let s = result.evaluations[0].difference.unwrap().sigma_m.unwrap();
    for (x, y) in s.into_iter().zip([3., 1., 1.]) {
        assert!((x - y).abs() < 1e-12)
    }
    assert_eq!(result.rtn.unwrap()[2].fraction_outside_3_sigma, Some(0.));
}
