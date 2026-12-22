use spacesafety::{Sample, State, accuracy::Comparison};
fn main() -> spacesafety::Result<()> {
    // Synthetic EME2000 states, one metre of along-track separation at the target.
    let point = |epoch_ms, y| Sample {
        epoch_ms,
        state: State {
            r: [7000., y, 0.],
            v: [0., 7.5, 0.],
        },
        position_covariance_km2: None,
    };
    let reference = [point(0, -7.5), point(1000, 0.)];
    let forecast = [point(0, -7.499), point(1000, 0.001)];
    let report = Comparison {
        horizon_ms: 1000,
        max_gap_ms: 0,
    }
    .evaluate(&reference, [forecast.as_slice()])?;
    let rtn = report.rtn.expect("target is covered");
    assert_eq!(rtn[1].mean_m, 1.);
    assert_eq!(rtn[1].mean_absolute_z, None);
    println!("Transverse difference: {} m", rtn[1].mean_m);
    Ok(())
}
