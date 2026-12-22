use crate::{run, scenario::drag};
use spaceenv::atmosphere::*;
fn args(line: &str) -> Vec<String> {
    line.split_whitespace().map(String::from).collect()
}
fn close(actual: f64, expected: f64, rtol: f64) {
    assert!(
        (actual / expected - 1.).abs() < rtol,
        "{actual} vs {expected}"
    );
}

#[test]
fn t96_explicit_gsm_inputs_only() {
    let cmd = args("field-t96 2 -20 3 -4 0.2 1.08 0 0");
    let result = &run(&cmd).unwrap()["result"];
    let v = result["external_field_gsm_nt"].as_array().unwrap();
    assert_eq!(v.len(), 3);
    assert!(v.iter().all(|x| x.as_f64().is_some_and(f64::is_finite)));
    assert_eq!(result["position_gsm_re"], serde_json::json!([1.08, 0., 0.]));
    for (i, bad) in [
        (1, "0"),
        (2, "-101"),
        (3, "11"),
        (4, "-11"),
        (5, "2"),
        (6, "1"),
        (6, "60"),
    ] {
        let mut invalid = cmd.clone();
        invalid[i] = bad.into();
        assert!(run(&invalid).is_err());
    }
    assert!(run(&cmd[..8]).is_err());
}
#[test]
fn nrl_reference_case() {
    // Brodowski 20041227 test case 0. Input in degrees/km, reference in cm and grams.
    // https://github.com/st-bender/pynrlmsise00/blob/master/tests/msis_testoutput.txt
    let out = nrlmsise00(&Nrlmsise00Input {
        day_of_year: 172,
        utc_seconds: 29000.,
        altitude_m: 400000.,
        latitude_rad: 60_f64.to_radians(),
        longitude_rad: (-70_f64).to_radians(),
        local_apparent_solar_time_hours: 16.,
        activity: Nrlmsise00Activity {
            daily_f107_sfu: 150.,
            mean81_f107_sfu: 150.,
            ap: Nrlmsise00Ap::Daily(4.),
        },
    })
    .unwrap();
    let s = out.species;
    for (actual, reference) in [
        (out.density_kg_m3, 4.074714e-12),
        (out.temperature_k, 1241.416),
        (out.exospheric_temperature_k, 1250.540),
        (s.he_m3, 6.665177e11),
        (s.o_m3, 1.138806e14),
        (s.n2_m3, 1.998211e13),
        (s.o2_m3, 4.022764e11),
        (s.ar_m3, 3.557465e9),
        (s.h_m3, 3.475312e10),
        (s.n_m3, 4.095913e12),
        (s.anomalous_o_m3, 2.667273e10),
    ] {
        close(actual, reference, 1e-5)
    }
    close(
        out.effective_density_kg_m3 - out.density_kg_m3,
        16. * 1.66e-27 * s.anomalous_o_m3,
        1e-8,
    );
}
#[test]
fn drag_direction_and_scale() {
    let acc = |params: &str| drag(1e-12, &args(params)).unwrap()["acceleration_ecef_m_s2"].clone();
    assert_eq!(acc("2 10 100 0 0 0"), serde_json::json!([0., 0., 0.]));
    close(
        acc("2 10 100 3000 4000 0")[0].as_f64().unwrap(),
        -1.5e-6,
        1e-12,
    );
    assert!(drag(1e-12, &args("2 10 0 1 2 3")).is_err());
}
#[test]
fn solar_limits() {
    for (x, f) in [(7, 1.), (-7, 0.)] {
        let out = run(&args(&format!("solar {x} 0 0 107 0 0 10 6 100 1361"))).unwrap();
        assert_eq!(out["result"]["visible_fraction"], f);
        assert_eq!(out["result"]["direct_normal_w_m2"], 1361. * f);
    }
}
#[test]
fn layer_peak_and_integral() {
    let calc = |lo, hi| {
        run(&args(&format!(
            "chapman 1e12 300000 50000 300000 {lo} {hi}"
        )))
        .unwrap()["result"]
            .clone()
    };
    let tec = |a, b| calc(a, b)["vertical_electrons_m2"].as_f64().unwrap();
    close(calc(0, 300000)["density_m3"].as_f64().unwrap(), 1e12, 1e-12);
    close(
        tec(100000, 1000000),
        tec(100000, 300000) + tec(300000, 1000000),
        1e-10,
    );
}
#[test]
fn no_inferred_inputs() {
    for s in [
        "atmosphere",
        "planet 1 2 3 4 5 6 NaN",
        "field",
        "radiation foo x 1 2 3",
        "debris",
        "solar 0 0 0 107 0 0 10 6 100 1361",
        "chapman 1e12 300000 50000 300000 400000 100000",
    ] {
        assert!(run(&args(s)).is_err())
    }
}
#[test]
fn version_matches_compatibility_runtime() {
    let legacy: serde_json::Value =
        serde_json::from_str(include_str!("../../package.json")).unwrap();
    assert_eq!(legacy["version"], env!("CARGO_PKG_VERSION"));
    for manifest in [
        include_str!("../../Cargo.toml"),
        include_str!("../../mcp/Cargo.toml"),
    ] {
        let version = manifest
            .lines()
            .find_map(|line| line.strip_prefix("version = "))
            .unwrap();
        assert_eq!(version.trim_matches('"'), env!("CARGO_PKG_VERSION"));
    }
}
