use super::*;

fn sample() -> Eop {
    Eop {
        xp: 2.55060238e-7,
        yp: 1.860359247e-6,
        dx: 0.,
        dy: 0.,
        dut1: 0.,
        lod: 0.,
        dat: 33,
    }
}

#[test]
fn erfa_reference_direction_and_covariance() {
    // ERFA t_erfa_c.c, t_c2t06a. The published matrix is celestial to terrestrial.
    let expected = [
        [
            -0.18103321283058973,
            0.9834769806938592,
            0.00006555550962998437,
        ],
        [
            -0.9834768134136215,
            -0.18103322036491308,
            0.0005749800844905594,
        ],
        [
            0.0005773474024748546,
            0.00003961816829632691,
            0.9999998325501748,
        ],
    ];
    let r = rotation(2400000.5, 53736., 53736., sample());
    let fixed = |rotation| Transform {
        rotation,
        rate: [[0.; 3]; 3],
    };
    let cov = [[1., 0.2, -0.1], [0.2, 2., 0.3], [-0.1, 0.3, 3.]];
    let output = fixed(r).position_covariance(cov).unwrap();
    let back = fixed(transpose(r)).position_covariance(output).unwrap();
    for i in 0..3 {
        let unit = apply(r, r[i]);
        for j in 0..3 {
            assert!((r[i][j] - expected[j][i]).abs() < 1e-12);
            assert!((unit[j] - f64::from(i == j)).abs() < 1e-12);
            assert!((back[i][j] - cov[i][j]).abs() < 1e-12);
        }
    }
    assert!(fixed(r).position_covariance([[0.; 3]; 3]).is_none());
}

#[test]
fn rotating_velocity_includes_transport_and_offsets() {
    let a = Eop {
        dut1: 0.2,
        lod: 0.001,
        dx: 0.002 * ARCSEC,
        dy: -0.003 * ARCSEC,
        ..sample()
    };
    let w = Window {
        mjd: 60000,
        a,
        b: Eop { dut1: 0.199, ..a },
    };
    let center = 43200.;
    let s = State {
        r: [6900., 0., 0.],
        v: [0.; 3],
    };
    let inertial = Transform::at(&w, center).state(s).unwrap();
    let lo = apply(w.rotation(center - 2.), s.r);
    let hi = apply(w.rotation(center + 2.), s.r);
    for i in 0..3 {
        assert!((inertial.v[i] - (hi[i] - lo[i]) / 4.).abs() < 1e-7)
    }
    assert!(inertial.r[0] * inertial.v[1] - inertial.r[1] * inertial.v[0] > 3400.);
    let basic = Window {
        mjd: w.mjd,
        a: sample(),
        b: sample(),
    };
    assert!((basic.rotation(center)[0][0] - w.rotation(center)[0][0]).abs() > 1e-6);
    for t in [0., 86399.999] {
        let edge = Transform::at(&w, t).state(s).unwrap();
        assert!((crate::propagation::norm(edge.v) - 0.503_155_94).abs() < 1e-6);
    }
}

#[test]
fn leap_is_not_smeared_into_ut1() {
    let a = Eop {
        dat: 36,
        dut1: -0.4,
        ..sample()
    };
    let b = Eop {
        dat: 37,
        dut1: 0.6,
        ..sample()
    };
    let day = Window { mjd: 57753, a, b };
    assert_eq!(day.duration(), 86401.);
    assert_eq!(day.interpolate(43200.).dut1, -0.4);
    let next = Window {
        mjd: 57754,
        a: b,
        b,
    };
    let before = day.rotation(86401.);
    let after = next.rotation(0.);
    for i in 0..3 {
        for j in 0..3 {
            assert!((before[i][j] - after[i][j]).abs() < 1e-12)
        }
    }
}

#[test]
fn requires_adjacent_observations() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../environment.sql"))
        .unwrap();
    db.execute_batch(
        "INSERT INTO environment_snapshot VALUES('CelesTrak EOP CSV','test','2025-01-01','t',1);
        INSERT INTO earth_orientation VALUES(60676,0,0,0,0,0,0,0,0,37),(60677,0,0,0,0,0,0,0,0,37);",
    )
    .unwrap();
    assert!(Window::load(&db, 60676).is_err());
    db.execute(
        "UPDATE environment_snapshot SET last_observed='2025-01-02'",
        [],
    )
    .unwrap();
    assert!(Window::load(&db, 60676).is_ok());
    db.execute(
        "UPDATE earth_orientation SET ut1_utc_s=NULL WHERE mjd=60677",
        [],
    )
    .unwrap();
    assert!(Window::load(&db, 60676).is_err());
    assert!(Window::load(&db, 60675).is_err());
}
