use super::*;
use crate::feeds::tests::fixture;
use rusqlite::OpenFlags;

fn observed() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../../environment.sql"))
        .unwrap();
    db.execute_batch(
        "INSERT INTO environment_snapshot VALUES('CelesTrak EOP CSV','test','2025-01-02','t',2);
        INSERT INTO earth_orientation VALUES(60676,0.1,0.2,0.05,0.001,0,0,0,0,37),
        (60677,0.1,0.2,0.049,0.001,0,0,0,0,37);",
    )
    .unwrap();
    db
}

#[test]
fn six_formats_and_transport() {
    let db = observed();
    for format in ["itc", "ocm", "oem", "utc", "jspoc", "nasa"] {
        let input = fixture(format);
        let export = render(&db, format, &input, "A", true).unwrap();
        assert!(export.used_eop);
        let body = export.body;
        let first = body
            .lines()
            .find(|s| s.starts_with("2025-01-01T00:00:00.000 "))
            .unwrap();
        let v: Vec<f64> = first
            .split_ascii_whitespace()
            .skip(4)
            .map(|s| s.parse().unwrap())
            .collect();
        assert!((v[0].hypot(v[1]).hypot(v[2]) - 7.018).abs() < 0.001);
        let states = parse::decode(&db, "oem", &body).unwrap().0;
        assert_eq!(states.len(), 6);
        for (i, s) in states.iter().enumerate() {
            assert_eq!(s.epoch_ms, 1_735_689_600_000 + 60_000 * i as i64);
            for k in 0..3 {
                assert!((s.state.r[k] - [6900., 0., 0.][k]).abs() < 1e-8);
                assert!((s.state.v[k] - [0., 0., 7.][k]).abs() < 1e-10);
            }
        }
        assert_eq!(body.contains("COVARIANCE_START"), format == "itc");
    }
}

#[test]
fn keeps_full_covariance_and_rejects_mislabelled_inputs() {
    let db = observed();
    let source = fixture("itc").replace("1 0 2 0 0 3 0", "1 0 2 0 0 3 0.125");
    let fixed = render(&db, "itc", &source, "test", true).unwrap();
    let back = render(&db, "oem", &fixed.body, "test", false).unwrap();
    let direct = render(&db, "itc", &source, "test", false).unwrap();
    let expected = oem_blocks(&direct.body).unwrap();
    assert_eq!(expected.len(), 6);
    assert_eq!(expected[0].c[0][3], 0.125);
    assert_eq!(expected[0].c[1][1], 3.);
    let read = oem_blocks(&back.body).unwrap();
    assert_eq!(read.len(), 6);
    for (a, b) in expected.iter().zip(read) {
        assert_eq!(a.ms, b.ms);
        for (x, y) in a.c.iter().flatten().zip(b.c.iter().flatten()) {
            assert!((x - y).abs() < 1e-10);
        }
    }
    let invalid = source.replace("1 0 2 0", "-1 0 2 0");
    let result = render(&db, "itc", &invalid, "test", false).unwrap();
    assert_eq!(result.omitted, 6);
    assert!(!result.body.contains("COVARIANCE_START"));
    assert!(
        render(
            &db,
            "oem",
            &back
                .body
                .replace("COV_REF_FRAME = EME2000", "COV_REF_FRAME = TEME"),
            "A",
            false
        )
        .is_err()
    );
    assert!(render(&db, "utc", &fixture("utc"), "X\nREF_FRAME = bad", false).is_err());
    db.execute_batch("DELETE FROM earth_orientation WHERE mjd=60677")
        .unwrap();
    assert!(render(&db, "utc", &fixture("utc"), "A", true).is_err());
}

#[test]
#[ignore = "requires observed ITC files"]
fn observed_export() {
    let mut db = store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let tx = db.transaction().unwrap();
    let (raw, n, id, norad): (String, u32, String, i64) = tx
        .query_row(
            "SELECT f.file_text,t.point_count,t.id,i.norad_id FROM trajectories t
        JOIN itc_origins i ON i.trajectory_id=t.id JOIN trajectory_files f ON f.trajectory_id=t.id
        WHERE t.file_format='itc' ORDER BY i.epoch DESC,t.id LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    let n = n as usize;
    let export = render(&tx, "itc", &raw, "test", false).unwrap();
    let rows = parse::decode(&tx, "oem", &export.body).unwrap().0;
    let blocks = oem_blocks(&export.body).unwrap();
    let reference = crate::itc::lookup(&tx, norad, Some(&id)).unwrap().0;
    assert_eq!(reference.len(), n);
    for (got, expected) in rows.iter().zip(reference) {
        assert_eq!(got.epoch_ms, expected.epoch_ms);
        for i in 0..3 {
            assert!((got.state.r[i] - expected.state.r[i]).abs() < 1e-8);
            assert!((got.state.v[i] - expected.state.v[i]).abs() < 1e-10);
        }
    }
    assert_eq!(rows.len(), n);
    assert_eq!(blocks.len() + export.omitted, n);
    println!(
        "observed ITC: {} bytes, {n} states, {} matrices, {} omitted",
        raw.len(),
        blocks.len(),
        export.omitted
    );
}
#[test]
fn historical_covariance_and_epoch_mismatch() {
    let db = observed();
    let input = fixture("ocm")
        + "COV_START\nCOV_REF_FRAME = EME2000\nCOV_TYPE = CARTPV\nCOV_ORDERING = LTM\n2025-01-01T00:01:00Z 1 0 2 0 0 3 0 0 0 1 0 0 0 0 1 0 0 0 0 0 1\nCOV_STOP\n";
    let export = render(&db, "ocm", &input, "A", false).unwrap();
    let blocks = oem_blocks(&export.body).unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].ms, 1735689660000);
    let unmatched = input.replace("00:01:00Z 1", "00:01:01Z 1");
    assert!(render(&db, "ocm", &unmatched, "A", false).is_err());
}
