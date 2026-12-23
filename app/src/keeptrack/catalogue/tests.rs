use super::*;
use crate::transport::Validators;

#[test]
fn fields_identity_and_fallback() -> Result<()> {
    let raw = json!({"tle1":"1 00123U 56067CY ","name":"  Name ","sources":["['https://a','https://b']","https://a"],
        "launchMass":"0","length":"1.5","span":-1,"diameter":"NaN","rcs":"2.3","owner":" ","type":3});
    let row = serde_json::to_value(Record::parse(&raw, None, false)?)?;
    assert_eq!(row["noradId"], 123);
    assert_eq!(row["cosparId"], "2056-067CY");
    assert_eq!(row["name"], "Name");
    assert_eq!(row["sourceUrls"], json!(["https://a", "https://b"]));
    assert_eq!(row["lengthM"], 1.5);
    assert_eq!(row["rcsM2"], 2.3);
    for k in ["tle1", "launchMassKg", "spanM", "diameterM", "owner"] {
        assert!(row[k].is_null())
    }
    let object = json!({"NAME":"A","TLE_LINE_1":"1 12345U 57001A  ","LAUNCH_MASS":"120.5","ELSET_SOURCE":"example","reference_urls":"https://e"});
    assert!(Record::parse(&object, Some(23456), true).is_err());
    let r = serde_json::to_value(Record::parse(&object, Some(12345), true)?)?;
    assert_eq!(r["cosparId"], "1957-001A");
    assert_eq!(r["launchMassKg"], 120.5);
    assert_eq!(r["source"], "example");
    assert!(Record::parse(&json!({"tle1":"invalid"}), None, false)?.is_none());
    Ok(())
}
#[test]
fn alpha_five_identity() -> Result<()> {
    for (field, id) in [
        ("A0000", 100000),
        ("H9999", 179999),
        ("J0000", 180000),
        ("P0123", 230123),
        ("Z9999", 339999),
        ("  123", 123),
    ] {
        let row = json!({"tle1":format!("1 {field}U 26001A")});
        assert_eq!(Record::parse(&row, None, false)?.unwrap().norad_id, id);
    }
    for field in ["I0000", "O1234", "z0123", "A0+01", "A0 01", "00000"] {
        let row = json!({"tle1":format!("1 {field}U 26001A")});
        assert_eq!(Record::parse(&row, None, false)?.unwrap().norad_id, 0);
    }
    assert!(Record::parse(&json!({"TLE_LINE_1":"1 A0000U 26001A"}), Some(100001), true).is_err());
    Ok(())
}
fn sample(n: i64) -> Vec<u8> {
    use std::io::Write;
    let mut v = Vec::new();
    v.push(b'[');
    for i in 1..=n {
        write!(v,r#"{{"tle1":"1 {i:05}U 26001A  ","name":"N{i}","manufacturer":"M","launchMass":"2","span":0,"sources":"https://a"}},"#).unwrap();
    }
    v.extend_from_slice(br#"{"tle1":"1 00000U 26067CY ","name":"first"},{"tle1":"1 00000U 26067CY ","name":"last"},{"name":"none"}]"#);
    v
}
fn response(db: &mut Connection, input: &[u8], archive: bool) -> Result<Response<Snapshot>> {
    Ok(Response {
        body: Some(Snapshot::read(db, &mut &input[..], archive)?),
        bytes: input.len() as i64,
        validators: Validators::default(),
    })
}
#[test]
fn migrate_and_protect_current_snapshot() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch("PRAGMA trusted_schema=OFF;CREATE TABLE keeptrack_object(norad_id INTEGER PRIMARY KEY,name TEXT);INSERT INTO keeptrack_object VALUES(1,'legacy')")?;
    let bad = refresh(&mut db, None, |db| response(db, &sample(5), false))?;
    assert_eq!(bad["status"], "failed");
    assert_eq!(
        db.query_row("SELECT name FROM keeptrack_object", [], |r| r
            .get::<_, String>(0))?,
        "legacy"
    );
    let due = |db: &Connection| {
        db.execute("UPDATE data_sources SET last_attempt_at=datetime('now','-3 days'),last_success_at=datetime('now','-3 days')",[])
    };
    due(&db)?;
    let root = std::env::temp_dir().join(store::uuid(&db)?);
    let result = refresh(&mut db, Some(&root), |db| {
        response(db, &sample(12000), true)
    })?;
    assert_eq!(result["processed"], 12001, "{result}");
    assert_eq!(result["archive"], true);
    let stats = &result["catalogue"];
    assert_eq!(stats["numbered"], 12000);
    let fields = &stats["field_audit"]["known"];
    assert_eq!(fields["span"]["parsed_empty"], 12000);
    assert_eq!(fields["name"]["seen"], 12003);
    assert_eq!(fields["name"]["skipped_identity"], 1);
    assert_eq!(fields["sources"]["parsed_empty"], 0);
    assert_eq!(stats["missing_id"], 1);
    assert_eq!(stats["provisional"], 1);
    assert_eq!(stats["duplicates"], 1);
    assert_eq!(stats["coverage"]["manufacturer"]["n"], 12000);
    assert_eq!(stats["coverage"]["span_m"]["n"], 0);
    assert!(db.query_row(
        "SELECT name='last' AND cospar_id='2026-067CY' FROM keeptrack_object WHERE norad_id=0",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    assert!(db.query_row("SELECT count(*)=12000 FROM keeptrack_object WHERE norad_id>0 AND manufacturer='M' AND launch_mass_kg=2 AND span_m IS NULL AND json_extract(source_urls,'$[0]')='https://a'",[],|r|r.get::<_,bool>(0))?);
    let dir = fs::read_dir(&root)?.next().unwrap()?.path();
    let file = fs::read_dir(dir)?.next().unwrap()?.path();
    let export: Value = serde_json::from_reader(fs::File::open(file)?)?;
    assert_eq!(export.as_array().unwrap().len(), 12001);
    assert_eq!(export[0]["tle1"], "1 00001U 26001A");
    fs::remove_dir_all(root)?;
    assert_eq!(
        refresh(&mut db, None, |_| panic!("not due"))?["status"],
        "not_due"
    );
    for bad in [
        sample(10000),
        b"[{}".to_vec(),
        b"[]".to_vec(),
        br#"[{"tle1":"1 00001U 20001ABC"},{"tle1":"1 00001U 20001ABD"}]"#.to_vec(),
    ] {
        due(&db)?;
        assert_eq!(
            refresh(&mut db, None, |db| response(db, &bad, false))?["status"],
            "failed"
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM keeptrack_object", [], |r| r
                .get::<_, i64>(0))?,
            12001
        );
        assert!(db.query_row(
            "SELECT count(*)=0 FROM sqlite_temp_master WHERE name='kt_stage'",
            [],
            |r| r.get::<_, bool>(0)
        )?);
    }
    Ok(())
}
#[test]
fn other_writer_can_commit_during_stream_and_expired_worker_cannot_publish() -> Result<()> {
    use std::io::Read;
    struct Reader<'a> {
        other: &'a Connection,
        data: &'a [u8],
        called: bool,
    }
    impl Read for Reader<'_> {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if !self.called && self.data.len() < 300000 {
                self.other
                    .execute(
                        "UPDATE source_fetches SET status='aborted' WHERE status='running'",
                        [],
                    )
                    .unwrap();
                self.called = true;
            }
            self.data.read(out)
        }
    }
    let filename = std::env::temp_dir().join(store::uuid(&Connection::open_in_memory()?)?);
    let mut db = Connection::open(&filename)?;
    let second = Connection::open(&filename)?;
    second.busy_timeout(Duration::from_millis(100))?;
    let data = sample(10000);
    let mut reader = Reader {
        other: &second,
        data: &data,
        called: false,
    };
    let report = refresh(&mut db, None, |db| {
        Ok(Response {
            body: Some(Snapshot::read(db, &mut reader, false)?),
            bytes: data.len() as i64,
            validators: Validators::default(),
        })
    })?;
    assert!(reader.called);
    assert_eq!(report["status"], "failed");
    assert!(!second.table_exists(None, "keeptrack_object")?);
    assert!(
        second.query_row("SELECT status='aborted' FROM source_fetches", [], |r| r
            .get::<_, bool>(0))?
    );
    drop(second);
    drop(db);
    fs::remove_file(filename)?;
    Ok(())
}
