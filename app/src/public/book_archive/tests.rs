use super::*;
use crate::public::prepare;
use std::fmt::Write as _;
const ROW: &str = r#"{"NORAD_CAT_ID":42,"OBJECT_ID":"2024-001A","CCSDS_OMM_VERS":"3.0","CENTER_NAME":"EARTH","REF_FRAME":"TEME","TIME_SYSTEM":"UTC","MEAN_ELEMENT_THEORY":"SGP4","EPHEMERIS_TYPE":"0","CLASSIFICATION_TYPE":"U","EPOCH":"2025-01-01T23:59:59.000000","MEAN_MOTION":15.5,"ECCENTRICITY":0.001,"INCLINATION":51.5,"RA_OF_ASC_NODE":1,"ARG_OF_PERICENTER":2,"MEAN_ANOMALY":3,"BSTAR":0.0001,"TLE_LINE1":"not persisted"}"#;

fn payload(source: Source) -> String {
    let mut body = String::from("[\r\n");
    for n in 1..=source.min_rows() {
        if n != 1 {
            body.push_str(",\n")
        }
        if source == Source::BookOmm {
            body.push_str(&ROW.replace("\"NORAD_CAT_ID\":42", &format!("\"NORAD_CAT_ID\":{n}")));
        } else {
            write!(
                &mut body,
                r#"{{"noradId":{n},"name":"}} \" [ 你好","intlId":"2025-001A"}}"#
            )
            .unwrap();
        }
    }
    body.push_str("\r\n] \t");
    body
}

fn db() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    prepare(&db)?;
    db.execute_batch(spacebook::SCHEMA)?;
    Ok(db)
}
fn attempt(
    db: &mut Connection,
    root: &Path,
    src: Source,
    at: i64,
    body: Option<&str>,
    conditional: bool,
) -> Result<Value> {
    let lease = claim(db, src, at)?.ok_or("test source not due")?;
    let mut requests = 0;
    let result = capture(db, src, root, &lease, false, |v, consume| {
        requests += 1;
        assert_eq!(v.etag.is_some(), conditional);
        Ok(Response {
            body: body.map(|s| consume(&mut s.as_bytes())).transpose()?,
            bytes: body.map_or(0, |s| s.len() as i64),
            validators: Validators {
                etag: Some("v1".into()),
                modified: None,
            },
        })
    });
    assert_eq!(requests, 1);
    complete(db, src, lease, result)
}
#[test]
fn single_response_round_trip_both_formats_and_existing_db_protected() -> Result<()> {
    let mut db = db()?;
    let dir = tempfile::tempdir()?;
    let sources = [Source::BookCat, Source::BookOmm];
    for src in sources {
        let data = payload(src);
        let result = attempt(
            &mut db,
            dir.path(),
            src,
            store::now_ms()?,
            Some(&data),
            false,
        )?;
        assert_eq!(result["status"], "ok", "{result}");
        assert_eq!(result["archive_created"], true);
        let path = Path::new(result["archive"].as_str().unwrap());
        assert_eq!(fs::read(path)?, data.as_bytes());
        let saved: (String, String) = db.query_row(
            "SELECT path,sha256 FROM source_fetches WHERE source_id=?",
            [src.id()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(Path::new(&saved.0), path);
        assert_eq!(saved.1, digest(path)?.1);
    }
    db.execute("DELETE FROM sb_catalogue WHERE norad=42", [])?;
    let restored = attempt(
        &mut db,
        dir.path(),
        Source::BookCat,
        store::now_ms()? + 172800000,
        Some(&payload(Source::BookCat)),
        false,
    )?;
    assert_eq!(restored["archive_created"], false);
    assert_eq!(restored["status"], "ok");
    let output = dir.path().join("replay.sqlite");
    let verified = verify_archives(dir.path(), &sources, None)?;
    assert_eq!(verified["verified"], true);
    let r = replay(&output, dir.path(), &sources, None)?;
    assert_eq!(r["rows"], verified["rows"]);
    assert_eq!(r["offline"], true);
    assert!(replay(&output, dir.path(), &sources, None).is_err());
    db.execute("ATTACH DATABASE ? AS other", [output.to_str().unwrap()])?;
    for src in sources {
        let t = src.table()?;
        for (a, b) in [("main", "other"), ("other", "main")] {
            let sql = format!(
                "SELECT count(*) FROM (SELECT * FROM {a}.{t} EXCEPT SELECT * FROM {b}.{t})"
            );
            assert_eq!(db.query_row(&sql, [], |r| r.get::<_, i64>(0))?, 0);
        }
    }
    assert_eq!(
        db.query_row("SELECT count(*) FROM other.source_fetches", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    let absent = dir.path().join("absent.sqlite");
    assert!(replay(&absent, dir.path(), &sources, Some("1970-01-01")).is_err());
    assert!(!absent.exists());
    Ok(())
}

#[test]
fn identical_or_missing_body_and_lost_validator() -> Result<()> {
    let mut db = db()?;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let src = Source::BookCat;
    let data = payload(src);
    let mut at = store::now_ms()?;
    let mut request = |body: Option<&str>, conditional| {
        at += 2 * 86_400_000;
        attempt(&mut db, root, src, at, body, conditional)
    };
    let first = request(Some(&data), false)?;
    let path = Path::new(first["archive"].as_str().unwrap());
    for body in [None, Some(data.as_str())] {
        let r = request(body, true)?;
        assert_eq!(r["status"], "unchanged");
        assert_eq!(r["archive"], first["archive"]);
        assert_eq!(r["archive_created"], false);
    }
    fs::write(path, b"damaged")?;
    assert_eq!(request(None, false)?["status"], "failed");
    fs::remove_file(path)?;
    assert_eq!(request(None, false)?["status"], "failed");
    let new = request(Some(&data), false)?;
    assert_eq!(new["status"], "unchanged");
    assert_eq!(new["archive_created"], true);
    assert_eq!(fs::read(new["archive"].as_str().unwrap())?, data.as_bytes());
    Ok(())
}

#[test]
fn invalid_markers_across_reads_never_enter_writer() {
    for record in [
        r#"{"noradId":1,"CCSDS_\u004fCM_VERS":"3.0"}"#,
        r#"{"noradId":1,"OCM":"x"}"#,
        r#"{"noradId":1,"x":"<ocm","x":"ok"}"#,
        r#"{"noradId":1,"x":"TRAJ_START"}"#,
        r#"{"noradId":1,"x":{"a":0}}"#,
        r#"{"noradId":1,"x":"Traj_ref_Frame"}"#,
        r#"{"other":"missing id"}"#,
    ] {
        let mut out = vec![];
        let mut empty = io::empty();
        let mut guard = Checked::new(Schema::BookCat, &mut empty, &mut out);
        assert!(
            record
                .as_bytes()
                .chunks(1)
                .try_for_each(|chunk| guard.inspect(chunk))
                .is_err()
        );
        assert!(out.is_empty());
    }
}

#[test]
fn no_visible_capture_on_truncation_stale_claim_or_post_publish_failure() -> Result<()> {
    let mut db = db()?;
    let src = Source::BookCat;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let data = payload(src);
    let at = store::now_ms()?;
    db.execute("INSERT INTO sb_catalogue VALUES(90000,'OLD',NULL)", [])?;
    for (i, body) in [
        r#"[{"noradId":1}]"#,
        &data[..data.len() - 4],
        &format!("[{{\"noradId\":1,\"x\":\"{}\"}}]", "a".repeat(65536)),
    ]
    .into_iter()
    .enumerate()
    {
        let r = attempt(
            &mut db,
            root,
            src,
            at + i as i64 * 172800000,
            Some(body),
            false,
        )?;
        assert_eq!(r["status"], "failed");
    }
    let old = claim(&mut db, src, at + 3 * 172800000)?.unwrap();
    let _new = claim(&mut db, src, at + 4 * 172800000)?.unwrap();
    assert!(
        capture(&mut db, src, root, &old, false, |_, consume| Ok(Response {
            body: Some(consume(&mut data.as_bytes())?),
            bytes: 1,
            validators: Validators::default()
        }))
        .is_err()
    );
    db.execute_batch("CREATE TRIGGER abort_commit BEFORE UPDATE OF status ON source_fetches WHEN NEW.status='ok' BEGIN SELECT RAISE(ABORT,'private test error'); END;")?;
    let result = attempt(&mut db, root, src, at + 5 * 172800000, Some(&data), false)?;
    assert_eq!(result["status"], "failed");
    assert!(!result.to_string().contains("private"));
    assert_eq!(
        db.query_row("SELECT intl FROM sb_catalogue", [], |r| r
            .get::<_, String>(0))?,
        "OLD"
    );
    let base = root.join(id(src)?);
    assert!(latest(&base, None, "json")?.is_none());
    assert!(fs::read_dir(&base)?.all(|p| p.unwrap().path().is_dir()));
    Ok(())
}

#[test]
fn forced_archive_drops_validators_but_requires_a_due_claim() -> Result<()> {
    let mut db = db()?;
    let dir = tempfile::tempdir()?;
    let src = Source::BookCat;
    let data = payload(src);
    let at = store::now_ms()?;
    attempt(&mut db, dir.path(), src, at, Some(&data), false)?;
    assert!(claim(&mut db, src, at)?.is_none());
    let lease = claim(&mut db, src, at + 172800000)?.unwrap();
    assert!(lease.validators.etag.is_some());
    let result = capture(&mut db, src, dir.path(), &lease, true, |v, consume| {
        assert!(v.etag.is_none() && v.modified.is_none());
        Ok(Response {
            body: Some(consume(&mut data.as_bytes())?),
            bytes: data.len() as i64,
            validators: Validators::default(),
        })
    });
    let report = complete(&mut db, src, lease, result)?;
    assert_eq!(report["archive_created"], false);
    assert_eq!(report["status"], "unchanged");
    Ok(())
}
