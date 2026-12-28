//! Three synthetic arcs. No database, network, worker or third-party dependency.
use spacesafety::{
    Sample, State,
    batch::{Options, Outcome, Track},
};

fn main() -> spacesafety::Result<()> {
    let arc = |r, y: f64| {
        [0, 60000].map(|epoch_ms| Sample {
            epoch_ms,
            state: State {
                r: [r, y * (epoch_ms as f64 / 30000. - 1.), 0.],
                v: [0., y / 30., 7.],
            },
            position_covariance_km2: None,
        })
    };
    let samples = [arc(6900., 0.), arc(6900.01, 100.), arc(7600., 0.)];
    let tracks = std::array::from_fn::<_, 3, _>(|i| Track {
        id: ["a", "b", "c"][i],
        samples: &samples[i],
        radius_m: None,
    });
    let report = Options::default().screen(&tracks)?;
    assert_eq!(report.event_count, 1);
    for p in report.pairs {
        match p.outcome {
            Outcome::Screened(s) => println!(
                "{} {} minimum {:.2} m at {} ms",
                p.primary, p.secondary, s.minimum_m, s.closest_ms
            ),
            Outcome::Excluded => println!("{} {} excluded", p.primary, p.secondary),
            Outcome::NoOverlap => println!("{} {} no overlap", p.primary, p.secondary),
        }
    }
    Ok(())
}
