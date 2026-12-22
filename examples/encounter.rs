use spacesafety::{Sample, State, closest, screen, transport};

fn main() -> spacesafety::Result<()> {
    use spacesafety::risk::{Band, Thresholds};
    assert_eq!(Thresholds::default().classify(Some(1e-4)), Band::High);
    let start = State {
        r: [6900., 0., 0.],
        v: [0., 5.3, 5.4],
    };
    let end = start.propagate(600., 30.)?;
    assert!((end.r[0] - 5443.93713047).abs() < 1e-6);
    let mut covariance = [[0.; 6]; 6];
    for (i, row) in covariance.iter_mut().enumerate() {
        row[i] = if i < 3 { 1e-4 } else { 1e-10 };
    }
    assert!(transport(start, covariance, 600.)?[0][0] > 0.);

    let track = |speed: f64| {
        [0, 60000].map(|epoch_ms| Sample {
            epoch_ms,
            state: State {
                r: [6900., speed * (epoch_ms as f64 / 1000. - 30.), 0.],
                v: [0., speed, 5.],
            },
            position_covariance_km2: Some([[0.001, 0., 0.], [0., 0.001, 0.], [0., 0., 0.001]]),
        })
    };
    let (a, b) = (track(0.), track(10.));
    let approach = closest(&a, &b, Some(2.))?;
    assert_eq!(approach.tca_epoch_ms, 30000);
    assert!((approach.pc? - (1. - (-0.001_f64).exp())).abs() < 1e-6);
    let report = screen(&a, &b, None)?.expect("overlapping tracks");
    assert_eq!(report.events.len(), 1);
    assert!(report.events[0].approach.pc.is_err());
    println!("{approach:?}");
    Ok(())
}
