use super::*;
#[test]
fn asset_scope() {
    for path in [
        "/viewer/../Cargo.toml",
        "/viewer/Workers/../Cesium.js",
        "/viewer/assets/test",
        "/viewer/clock.rs",
    ] {
        assert!(resource(path).is_none());
    }
    if let Some((mime, wasm)) = resource("/viewer/clock.wasm") {
        assert_eq!(mime, "application/wasm");
        assert!(wasm.starts_with(b"\0asm") && wasm.len() <= 16384);
        let script = std::str::from_utf8(resource("/viewer/Cesium.js").unwrap().1).unwrap();
        assert!(!script.contains("(0,eval)") && script.contains("this||globalThis"));
        let (mime, logo) = resource("/viewer/Assets/Images/ion-credit.png").unwrap();
        assert_eq!(mime, "image/png");
        assert!(logo.starts_with(b"\x89PNG"));
        for x in 0..4 {
            for y in 0..2 {
                let (mime, jpg) = resource(&format!(
                    "/viewer/Assets/Textures/NaturalEarthII/1/{x}/{y}.jpg"
                ))
                .unwrap();
                assert_eq!(mime, "image/jpeg");
                assert!(jpg.starts_with(&[255, 216]));
            }
        }
    } else {
        assert!(resource("/viewer/Cesium.js").is_none());
    }
    assert!(resource("/viewer/Assets/Textures/NaturalEarthII/1/4/0.jpg").is_none());
    assert!(resource("/viewer/Workers/transferTypedArrayTest.js").is_none());
    assert!(id("/replay/a%2Fb").is_none());
    assert!(track(&Connection::open_in_memory().unwrap(), &[]).is_err());
}
#[test]
#[ignore = "requires observed EOP and ITC"]
fn fixed_replay() {
    let db = database(false).unwrap();
    let (norad,tid):(i64,String)=db.query_row("SELECT norad_id,trajectory_id FROM itc_origins i JOIN trajectories t ON i.trajectory_id=t.id WHERE file_format='itc' AND upload_type='definitive' ORDER BY t.start_at LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    let (samples, _) = crate::itc::lookup(&db, norad, Some(&tid)).unwrap();
    let points = track(&db, &samples).unwrap();
    assert!(points.len() <= 121 && points.len() > 1);
    assert!(points.last().unwrap().ms - points[0].ms <= 7200000);
    for (p, s) in points.iter().zip(&samples) {
        assert_eq!(p.ms, s.epoch_ms);
        assert!(
            (crate::propagation::norm(p.metres) - crate::propagation::norm(s.state.r) * 1000.)
                .abs()
                < 1.
        );
        assert!((0.0..=720.).contains(&p.x) && (0.0..=360.).contains(&p.y));
    }
    assert!(track(&Connection::open_in_memory().unwrap(), &samples).is_err());
    assert!(track(&db, &[samples[0], samples[0]]).is_err());
    let path = format!("/replay/{tid}");
    let args = Words::new();
    let page = Page::parse(&path, &args, "").unwrap().render(&db).unwrap();
    assert!(page.contains("data-track=") && !page.contains("covariance"));
    assert!(page.contains(r#"<svg id="trace""#));
    assert_eq!(
        page.contains("<script"),
        resource("/viewer/clock.wasm").is_some()
    );
}
