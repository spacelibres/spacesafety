use super::*;

fn history() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE objects(id,operator_id,object_name,norad_id,hard_body_radius,alive,maneuverability);
    INSERT INTO objects VALUES('x','mine','LEO A',1,1,1,1);
    CREATE TABLE operators(id,name);
    INSERT INTO operators VALUES('mine','Mine');
    CREATE TABLE cdms(operator1_id,operator2_id,is_hypothetical,is_active,object1_id,object2_id);
    CREATE TABLE trajectories(id TEXT PRIMARY KEY,seq INTEGER,operator_id,object_id,state_source,upload_type,file_format,uploaded_at,point_count,start_at,end_at,companion_id);
    CREATE TABLE itc_origins(trajectory_id TEXT,norad_id INTEGER);
    CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT);").unwrap();
    for n in 1..=14 {
        let kind = match n {
            10 => "oem",
            9 => "itc",
            _ => "utc",
        };
        let id = format!("t{n}");
        db.execute("INSERT INTO trajectories VALUES(?1,?2,'mine','x','operator_ephemeris','definitive',?3,?4,6,'2025-01-01T00:00:00Z','2025-01-01T00:05:00Z',NULL)",
            params![id,n,kind,format!("2024-12-31T23:{n:02}:00Z")]).unwrap();
        let mut text =
            crate::feeds::tests::fixture(kind).replace("6900 0 0", &format!("6900.{n:03} 0 0"));
        if n == 8 {
            text = text.replace("00:01:00.000", "00:01:30.000")
        }
        if n == 7 {
            text = text.replace("EME2000", "UNSUPPORTED")
        }
        db.execute(
            "INSERT INTO trajectory_files VALUES(?1,?2)",
            params![id, text],
        )
        .unwrap();
    }
    db.execute_batch(
        "UPDATE trajectories SET operator_id='other' WHERE seq=14;
    UPDATE trajectories SET object_id='y' WHERE seq=13;
    UPDATE trajectories SET upload_type='hypothetical' WHERE seq=12;
    UPDATE trajectories SET state_source='spacex_optical' WHERE seq=11;
    PRAGMA query_only=ON;",
    )
    .unwrap();
    db
}
fn render(db: &Connection, lang: &str, reference: &str, minutes: &str) -> Api<String> {
    let mut args = Words::from([
        ("section".into(), "compare".into()),
        ("minutes".into(), minutes.into()),
        ("lang".into(), lang.into()),
    ]);
    if !reference.is_empty() {
        args.insert("reference".into(), reference.into());
    }
    let p = Page::parse("/objects/x", &args, "")?;
    Ok(p.layout(p.workspace(db, "mine")?, true))
}
#[test]
fn scoped_comparisons() {
    let db = history();
    for id in ["t11", "t12", "t13", "t14", "no-such-id"] {
        assert_eq!(render(&db, "en", id, "1").unwrap_err().0, 404)
    }
    let html = render(&db, "en", "", "1").unwrap();
    assert!(html.contains("OEM · t10") && !html.contains("UTC · t1</bdi>"));
    assert!(
        html.contains("Compared · 6 / 8")
            && html.contains("Sampling gap too large")
            && html.contains("Unavailable"),
        "{html}"
    );
    assert!(html.contains("CDF · |Δ|/σ") && html.contains("-1 / 1000"));
    let past = render(&db, "en", "t6", "1").unwrap();
    assert!(past.contains("Compared · 5 / 5") && !past.contains("OEM · t10"));
    assert!(!past.contains("CDF · |Δ|/σ"));
    let outside = render(&db, "en", "t6", "180").unwrap();
    assert!(outside.contains("Outside coverage") && !outside.contains("RMS"));
    let failed = render(&db, "en", "t7", "1").unwrap();
    assert!(failed.contains("Reference · Unavailable") && !failed.contains("RMS"));
    for lang in LANGS.keys() {
        let body = render(&db, lang, "", "1").unwrap();
        assert!(body.contains("RMS") && !body.contains("<script"));
        if let Ok(dir) = std::env::var("SS_COMPARE_PREVIEW") {
            std::fs::write(
                std::path::Path::new(&dir).join(format!("{lang}.html")),
                body,
            )
            .unwrap()
        }
    }
}
#[test]
fn bounded_support_preserves_gap_and_exact_hits() {
    let arc = (0..16384)
        .map(|i| Sample {
            epoch_ms: i * 60_000,
            state: spacesafety::State {
                r: [6900., 0., 0.],
                v: [0., 7., 0.],
            },
            position_covariance_km2: None,
        })
        .collect::<Vec<_>>();
    for horizon_ms in [
        0,
        1,
        60_000,
        10_800_000,
        10_801_000,
        16383 * 60_000,
        16384 * 60_000,
    ] {
        let kept = support(&arc, horizon_ms);
        assert!(kept.len() <= 3);
        for max_gap_ms in [0, 60_000] {
            let report = Comparison {
                horizon_ms,
                max_gap_ms,
            }
            .evaluate(&arc, [arc.as_slice(), &kept])
            .unwrap();
            assert_eq!(
                report.evaluations[0].difference.map(|v| v.error_m),
                report.evaluations[1].difference.map(|v| v.error_m)
            );
        }
    }
}
