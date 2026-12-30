//! Read-only local acceptance. No source rows, credentials or trajectories are exported.
use super::*;
use spacesafety_catalogue::{assessment, query};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Residuals {
    samples: usize,
    squares: f64,
    maximum: f64,
}

#[test]
#[ignore = "requires the local four-source, POD and space weather snapshot"]
fn leo_five_systems() -> Result<()> {
    let mut db = connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = db.transaction()?;
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as i64;
    let r = assessment::read(&tx, at)?;
    let pop = &r.population;
    assert_eq!(
        pop.objects,
        pop.payloads + pop.debris + pop.rocket_bodies + pop.unknown
    );
    assert_eq!(
        pop.objects,
        r.bands.iter().map(|b| b.objects).sum::<usize>()
    );
    let mut transfers = 0;
    for id in [25544, 20580, 44713, 48274, 30668, 60843] {
        let obj = query::lookup(&tx, None, id)?;
        let e = &obj["enrichment"];
        for (site, p) in e["providers"].as_object().unwrap() {
            let audit = &e["audit"][site];
            if p["state"] != "present" {
                assert!(audit.is_null());
                continue;
            }
            let fills = p["filled"].as_object().unwrap();
            assert_eq!(
                fills.len(),
                audit["confirmed"].as_object().unwrap().len()
                    + audit["unverified"].as_object().unwrap().len()
            );
            for (key, i) in fills {
                let claim = &obj["fields"][key]["evidence"][i.as_u64().unwrap() as usize];
                assert!(claim["excluded"].is_null());
                let donor = claim["provider"].as_str().unwrap();
                assert_ne!(donor, site);
                assert_eq!(e["providers"][donor]["state"], "present");
                assert_ne!(
                    audit["confirmed"][key] == donor,
                    audit["unverified"][key] == donor
                );
                transfers += 1;
            }
        }
    }
    assert!(transfers > 0);
    println!("{} leo={} transfers={transfers}", r.as_of, pop.objects);

    let mut totals = BTreeMap::<u32, Residuals>::new();
    let mut products = BTreeSet::new();
    let mut previous = BTreeMap::new();
    for w in &r.pod_validation {
        assert!(w.samples > 0 && w.archived < w.start && w.end < w.created && w.created <= r.as_of);
        assert_eq!(
            (w.end - w.start).num_microseconds().unwrap(),
            (w.samples as i64 - 1) * 60_000_000
        );
        assert!(
            previous
                .insert(w.norad, w.end)
                .is_none_or(|last| last < w.start)
        );
        assert!(products.insert(&w.product_sha256));
        for hash in [&w.product_sha256, &w.archive_sha256] {
            assert!(hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()));
        }
        assert!(
            [w.rms_m, w.p95_m, w.max_m]
                .iter()
                .all(|&v| v.is_finite() && v >= 0. && v <= w.max_m)
        );
        let item = totals.entry(w.norad).or_default();
        item.samples += w.samples;
        item.squares += w.samples as f64 * w.rms_m.powi(2);
        item.maximum = item.maximum.max(w.max_m);
    }
    assert!(totals.contains_key(&62261) && totals.contains_key(&66315));
    println!("products={}", products.len());
    for (id, v) in totals {
        println!(
            "{id} n={} rms_m={:.6} max_m={:.6}",
            v.samples,
            (v.squares / v.samples as f64).sqrt(),
            v.maximum
        );
    }

    for day in ["2026-10-01", "2026-11-01"] {
        let inputs = window(&tx, day)?;
        let mut lower = None;
        for altitude_m in [400000., 500000.] {
            let model = weather::atmosphere(
                &inputs,
                day,
                weather::Point {
                    utc_seconds: 43200.,
                    altitude_m,
                    latitude_rad: 0.,
                    longitude_rad: 0.,
                    solar_hours: 12.,
                },
                &[],
            )?;
            let density = model["gtd7d_kg_m3"].as_f64().unwrap();
            assert!(density.is_finite() && density > 0.);
            if let Some(base) = lower {
                assert!(density < base);
            }
            lower = Some(density);
            println!(
                "{day} {altitude_m}m density={density:e} ap={}",
                model["ap_history"]
            );
        }
    }
    let w = r.last_observed.ok_or("missing daily weather")?;
    let err = window(&tx, &w.day).unwrap_err();
    assert!(err.to_string().contains("requires 81 daily observations"));
    let x = r.solar_xray.ok_or("missing GOES")?;
    assert!(x.latest.at <= x.received_at && x.received_at <= r.as_of);
    assert_eq!(x.stale, at - x.latest.at.timestamp_millis() > 1_800_000);
    println!(
        "{err}, Kp max={} GOES-{} {} stale={}",
        w.max_kp, x.latest.satellite, x.latest.at, x.stale
    );

    let mut ids = BTreeSet::new();
    assert_eq!(r.debris_families.len(), 3);
    for f in r.debris_families {
        assert_eq!(f.objects, f.ids.len());
        assert!(f.ids.iter().all(|&id| ids.insert(id)));
        println!("{} objects={}", f.source, f.objects);
    }
    println!(
        "distinct_group_members={} classified_debris={}",
        ids.len(),
        pop.debris
    );
    Ok(())
}
