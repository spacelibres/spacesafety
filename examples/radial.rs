//! Compare two short, synthetic EME2000 arcs without a database or worker.
use spacesafety::{Sample, State, radial::RadialEnvelope};

fn main() -> spacesafety::Result<()> {
    let arc = |r: f64| {
        [0, 10_000].map(|epoch_ms| Sample {
            epoch_ms,
            state: State {
                r: [r, epoch_ms as f64 * 0.007, 0.],
                v: [0., 7., 0.],
            },
            position_covariance_km2: None,
        })
    };
    let lower = RadialEnvelope::from_samples(&arc(6900.))?;
    let upper = RadialEnvelope::from_samples(&arc(7500.))?;
    assert!(lower.excludes(upper));
    assert!(!lower.excludes(RadialEnvelope::from_samples(&arc(6912.))?));
    println!(
        "lower radius {:.3}..{:.3} km",
        lower.min_km(),
        lower.max_km()
    );
    Ok(())
}
