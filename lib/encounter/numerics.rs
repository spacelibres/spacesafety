//! B3 synthetic EME2000 regression. These tolerances do not certify orbit predictions.
use super::*;
use crate::Error;

const EPOCH: i64 = 1_956_528_000_000;
const TIME_S: f64 = 0.01;
const DISTANCE_M: f64 = 1.;
const ABS_PC: f64 = 1e-6;
const REL_PC: f64 = 0.001;

#[derive(Clone, Copy)]
enum Input {
    Normal,
    Missing,
    Singular,
    Disjoint,
}

#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    radius_km: f64,
    speed: f64,
    relative: f64,
    miss_km: f64,
    phase_ms: i64,
    input: Input,
}
const LEO: Case = Case {
    name: "LEO",
    radius_km: 6900.,
    speed: 7.6,
    relative: 1.,
    miss_km: 0.05,
    phase_ms: 0,
    input: Input::Normal,
};
const CASES: [Case; 10] = [
    LEO,
    Case {
        name: "HEO perigee",
        radius_km: 7300.,
        speed: 9.8,
        relative: 0.5,
        ..LEO
    },
    Case {
        name: "GEO low speed",
        radius_km: 42164.,
        speed: 3.0746,
        relative: 0.01,
        ..LEO
    },
    Case {
        name: "opposing velocities",
        relative: -15.2,
        phase_ms: 500,
        ..LEO
    },
    Case {
        name: "off-grid TCA",
        phase_ms: 375,
        ..LEO
    },
    Case {
        name: "central encounter",
        miss_km: 0.,
        ..LEO
    },
    Case {
        name: "low probability",
        miss_km: 0.6,
        ..LEO
    },
    Case {
        name: "missing covariance",
        input: Input::Missing,
        ..LEO
    },
    Case {
        name: "degenerate covariance",
        input: Input::Singular,
        ..LEO
    },
    Case {
        name: "disjoint",
        input: Input::Disjoint,
        ..LEO
    },
];
fn diagonal([x, y, z]: Vector) -> Position {
    [[x, 0., 0.], [0., y, 0.], [0., 0., z]]
}

impl Case {
    fn track(self, peer: bool) -> Vec<Sample> {
        let vy = self.speed + if peer { self.relative } else { 0. };
        let x = self.radius_km + if peer { self.miss_km } else { 0. };
        let shift = if peer && matches!(self.input, Input::Disjoint) {
            300_000
        } else {
            0
        };
        let covariance = match self.input {
            Input::Missing if peer => None,
            Input::Singular => Some([[0.; 3]; 3]),
            _ => Some(diagonal([0.005; 3])),
        };
        (-60..=60)
            .map(|i| {
                let ms = i * 1000 - self.phase_ms;
                Sample {
                    epoch_ms: EPOCH + ms + shift,
                    state: State {
                        r: [x, vy * (ms as f64 / 1000.), 0.],
                        v: [0., vy, 0.],
                    },
                    position_covariance_km2: covariance,
                }
            })
            .collect()
    }
}

// CDF of a noncentral chi-square with two degrees of freedom. Positive terms
// avoid subtracting nearly equal tails for the small probabilities in B3.
fn reference(miss: f64, sigma: f64, radius: f64) -> f64 {
    let lambda = 0.5 * (miss / sigma).powi(2);
    let x = 0.5 * (radius / sigma).powi(2);
    let mut weight = (-lambda).exp();
    let mut first = (-x).exp() * x;
    let mut pc = 0.;
    for k in 0..100 {
        let mut gamma = first;
        let mut term = first;
        for j in k + 2..k + 30 {
            term *= x / f64::from(j);
            gamma += term;
        }
        pc += weight * gamma;
        first *= x / f64::from(k + 2);
        weight *= lambda / f64::from(k + 1);
    }
    pc
}
#[test]
fn analytic_replay() {
    println!(
        "2032-01-01T00:00:00Z EME2000 limits {TIME_S}s {DISTANCE_M}m abs={ABS_PC} rel={REL_PC}"
    );
    let mut counts = [0; 4];
    for c in CASES {
        let a = c.track(false);
        let b = c.track(true);
        for (first, second, direction) in [(&a, &b, "forward"), (&b, &a, "reverse")] {
            let id = format!("{} {direction}", c.name);
            let result = screen(first, second, Some(10.)).expect(&id);
            if matches!(c.input, Input::Disjoint) {
                assert!(result.is_none(), "{id}");
                println!("{id} empty overlap");
                counts[0] += 1;
                continue;
            }
            let events = result.expect(&id).events;
            assert_eq!(events.len(), 1, "{id}");
            let hit = events[0].approach;
            let seconds = hit.tca_epoch_ms.abs_diff(EPOCH) as f64 / 1000.;
            let metres = (hit.distance_m - c.miss_km * 1000.).abs();
            assert!(seconds <= TIME_S && metres <= DISTANCE_M, "{id} {hit:?}");
            assert_eq!(hit.low_relative_speed(), c.relative.abs() < 0.1, "{id}");
            let actual = match c.input {
                Input::Missing | Input::Singular => {
                    let reason = if matches!(c.input, Input::Missing) {
                        "missing or invalid position covariance"
                    } else {
                        "invalid position covariance"
                    };
                    assert_eq!(hit.pc, Err(Error::Invalid(reason)), "{id}");
                    println!("{id} seconds={seconds} metres={metres:e} pc=unknown reason={reason}");
                    counts[1] += 1;
                    continue;
                }
                Input::Normal if c.relative.abs() < 0.1 => {
                    assert_eq!(hit.pc, Err(Error::Invalid("low relative speed")), "{id}");
                    assert!(hit.plane_covariance_km2.is_none());
                    counts[2] += 1;
                    // Test the legacy mathematical integral separately from the operational gate.
                    let at = |s: &[Sample]| s.iter().find(|p| p.epoch_ms == EPOCH).unwrap().state;
                    let (x, y) = (at(first), at(second));
                    Plane::project(sub(y.r, x.r), sub(y.v, x.v), diagonal([0.01; 3]))
                        .unwrap()
                        .probability(0.01)
                        .unwrap()
                }
                _ => {
                    counts[3] += 1;
                    hit.pc.expect(&id)
                }
            };
            let expected = reference(c.miss_km, 0.1, 0.01);
            let absolute = (expected - actual).abs();
            let relative = absolute / expected;
            let kind = if hit.low_relative_speed() {
                "pc=unknown low-speed integral-only"
            } else {
                "pc"
            };
            println!(
                "{id} seconds={seconds} metres={metres:e} {kind} expected={expected:e} actual={actual:e} absolute={absolute:e} relative={relative:e}"
            );
            assert!(absolute <= ABS_PC && relative <= REL_PC, "{id}");
        }
    }
    assert_eq!(counts, [2, 4, 2, 12]);
}

#[test]
fn disk_references_and_monotonicity() {
    let pc = |d, s: f64, r, v| {
        Plane::project([d, 0., 0.], [0., v, 0.], diagonal([s * s; 3]))
            .unwrap()
            .probability(r)
            .unwrap()
    };
    for (distance, expected) in [
        (0.5, 1.1031e-5),
        (1., 7.5816e-6),
        (3., 1.3887e-7),
        (8., 1.5833e-19),
    ] {
        let actual = pc(distance, 1., 0.005, 10.);
        assert!((actual - expected).abs() / expected < 0.02);
        let analytic = reference(distance, 1., 0.005);
        assert!((actual - analytic).abs() / analytic < REL_PC);
    }
    assert_eq!(pc(0.0005, 1e-4, 0.01, 10.), 1.);
    let central = pc(0., 0.1, 0.01, 10.);
    assert!((central + (-0.005_f64).exp_m1()).abs() < 1e-8);
    let mut last = 1.;
    for d in [1., 2., 4., 8., 16., 32., 64.] {
        let p = pc(d, 2., 0.005, 11.);
        assert!(p > 0. && p < last);
        last = p;
    }
    let base = pc(2., 1., 0.02, 10.);
    assert!((pc(8., 4., 0.08, 10.) - base).abs() / base < 1e-6);
}

#[test]
fn disk_rotation_and_invalid_inputs() {
    let a = Plane::project([17., 3., 2.], [1., 9., 0.5], diagonal([3., 5., 2.]))
        .unwrap()
        .probability(0.008)
        .unwrap();
    let b = Plane::project([2., 17., 3.], [0.5, 1., 9.], diagonal([2., 3., 5.]))
        .unwrap()
        .probability(0.008)
        .unwrap();
    assert!((a - b).abs() / a < 1e-3);
    let r = [1., 0., 0.];
    let v = [0., 10., 0.];
    assert!(Plane::project([0.; 3], v, diagonal([0.; 3])).is_err());
    assert!(Plane::project(r, [0.; 3], diagonal([1.; 3])).is_err());
    assert!(Plane::project(r, v, [[1., 2., 0.], [2., 1., 0.], [0., 0., 1.]]).is_err());
    assert!(screen(&LEO.track(false), &LEO.track(true), Some(0.)).is_err());
}
