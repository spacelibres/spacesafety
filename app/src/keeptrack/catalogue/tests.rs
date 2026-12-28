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
        if i == 1 {
            v.extend_from_slice(br#"{"tle1":"1 00001U 26001A  ","name":"N1","manufacturer":"M","launchMass":"2","span":0,"sources":"https://a","Mass":"unspecified","vmag":-1.5,"payload":"Science","stableDate":"2020","status":"X","mission":"Survey","equipment":"Cam","adcs":"A","transmitterFrequencies":"range","launchPad":"pad"},"#);
            continue;
        }
        write!(v,r#"{{"tle1":"1 {i:05}U 26001A  ","name":"N{i}","manufacturer":"M","launchMass":"2","span":0,"sources":"https://a"}},"#).unwrap();
    }
    v.extend_from_slice(br#"{"tle1":"1 00000U 26067CY ","name":"same"},{"tle1":"1 00000U 26067CY ","name":"same"},{"name":"none"}]"#);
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
    assert_eq!(stats["field_audit"]["unknown_sha256"], json!({}));
    assert_eq!(fields["Mass"]["nonempty"], 1);
    assert!(db.query_row("SELECT mass_raw='unspecified' AND launch_mass_kg=2 AND vmag=-1.5 AND payload='Science' AND stable_date='2020' AND status='X' AND mission='Survey' AND equipment='Cam' AND adcs='A' AND transmitter_frequencies='range' AND launch_pad='pad' FROM keeptrack_object WHERE norad_id=1",[],|r|r.get::<_,bool>(0))?);
    let object = spacesafety_catalogue::query::lookup(&db, None, 1)?;
    assert_eq!(
        object["fields"]["keeptrack_mass_raw"]["value"],
        "unspecified"
    );
    assert!(object["fields"]["keeptrack_mass_raw"]["unit"].is_null());
    assert_eq!(object["fields"]["keeptrack_vmag"]["value"], "-1.5");
    assert_eq!(fields["span"]["parsed_empty"], 12000);
    assert_eq!(fields["name"]["seen"], 12003);
    assert_eq!(fields["name"]["skipped_identity"], 1);
    assert_eq!(fields["sources"]["parsed_empty"], 0);
    assert_eq!(stats["missing_id"], 1);
    let key: String = db.query_row(
        "SELECT source_key FROM keeptrack_pending WHERE norad_id IS NULL AND cospar_id IS NULL",
        [],
        |r| r.get(0),
    )?;
    let row = spacesafety_catalogue::query::source::lookup_source(&db, "keeptrack", &key, false)?;
    assert_eq!(row["records"][0]["table"], "keeptrack_pending");
    assert_eq!(row["records"][0]["fields"]["name"]["value"], "none");
    assert!(row["records"][0]["fields"]["norad_id"]["value"].is_null());
    assert!(!key.contains("none"));
    assert_eq!(stats["provisional"], 1);
    assert_eq!(stats["duplicates"], 1);
    let latest =
        crate::field_audit::report(&db, &root)?["latest_input"]["keeptrack-catalogue"].clone();
    assert_eq!(latest["state"], "same_batch");
    assert_eq!(latest["input"]["rows"], 12003);
    assert_eq!(latest["input"]["tle_epoch"]["missing_pair"], 12002);
    assert_eq!(latest["projected_rows"], 12001);
    assert_eq!(latest["pending"]["state"], "same_batch");
    assert_eq!(latest["pending"]["rows"], 1);
    assert_eq!(latest["pending"]["nonempty"]["name"], 1);
    db.execute("UPDATE keeptrack_pending SET fetched_at='old'", [])?;
    let stale =
        crate::field_audit::report(&db, &root)?["latest_input"]["keeptrack-catalogue"].clone();
    assert_eq!(stale["state"], "stale");
    assert!(stale["pending"]["nonempty"].is_null());
    db.execute(
        "UPDATE keeptrack_pending SET fetched_at=?",
        [latest["recorded_at"].as_str().unwrap()],
    )?;
    assert_eq!(latest["projected_nonempty"]["launch_mass_kg"], 12000);
    assert_eq!(stats["coverage"]["manufacturer"]["n"], 12000);
    assert_eq!(stats["coverage"]["span_m"]["n"], 0);
    assert!(db.query_row(
        "SELECT name='same' AND cospar_id='2026-067CY' FROM keeptrack_object WHERE norad_id=0",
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
            db.query_row("SELECT source_key FROM keeptrack_pending", [], |r| r
                .get::<_, String>(0))?,
            key
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM keeptrack_object", [], |r| r
                .get::<_, i64>(0))?,
            12001
        );
        assert!(db.query_row(
            "SELECT count(*)=0 FROM sqlite_temp_master WHERE name IN ('kt_stage','kt_unlinked')",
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
const FIRST: &str = "1 00005U 58002B   00179.78495062  .00000023  00000-0  28098-4 0  4753";
const SECOND: &str = "2 00005  34.2682 348.7242 1859667 331.7664  19.3264 10.82419157413667";
const EPOCH: &str = "2000-06-27T18:50:19.733568000Z";

#[test]
fn pending_rows_are_snapshot_local_and_atomic() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../catalogue.sql"))?;
    let identified = json!({"tle1":FIRST, "name":"same"});
    let unresolved = json!({"name":"same","vmag":0,"Mass":"120 lb","unknown":"not projected"});
    let raw = json!([identified, unresolved, unresolved]).to_string();
    for _ in 0..2 {
        let snap = Snapshot::read(&mut db, &mut raw.as_bytes(), false)?;
        assert_eq!(snap.count, 1);
        assert_eq!(snap.report["missing_id"], 2);
        assert_eq!(snap.report["duplicates"], 0);
        let tx = db.transaction()?;
        assert_eq!(stage::publish_pending(&tx, "batch one")?, 2);
        tx.commit()?;
    }
    assert!(db.query_row(
        "SELECT count(*)=2 AND count(DISTINCT source_key)=2
        AND count(norad_id)=0 AND count(cospar_id)=0 FROM keeptrack_pending
        WHERE vmag=0 AND mass_raw='120 lb'",
        [],
        |r| r.get::<_, bool>(0)
    )?);
    assert_eq!(
        db.query_row("SELECT count(*) FROM keeptrack_object", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    let first: String = db.query_row("SELECT min(source_key) FROM keeptrack_pending", [], |r| {
        r.get(0)
    })?;
    let clean = json!([identified]).to_string();
    Snapshot::read(&mut db, &mut clean.as_bytes(), false)?;
    let tx = db.transaction()?;
    assert_eq!(stage::publish_pending(&tx, "batch two")?, 0);
    tx.rollback()?;
    let report =
        spacesafety_catalogue::query::source::lookup_source(&db, "keeptrack", &first, false)?;
    assert_eq!(report["records"][0]["observed_at"], "batch one");
    assert!(!report.to_string().contains("not projected"));
    let tx = db.transaction()?;
    assert_eq!(stage::publish_pending(&tx, "batch two")?, 0);
    tx.commit()?;
    let report =
        spacesafety_catalogue::query::source::lookup_source(&db, "keeptrack", &first, false)?;
    assert_eq!(report["records"], json!([]));
    let forbidden = json!([identified,{"name":"TRAJ_START"}]).to_string();
    assert!(Snapshot::read(&mut db, &mut forbidden.as_bytes(), false).is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM temp.kt_unlinked", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn epoch_without_retaining_lines() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let row = json!({"tle1":FIRST,"tle2":SECOND,"name":"TEST"});
    let input = json!([row, row]).to_string();
    let snap = Snapshot::read(&mut db, &mut input.as_bytes(), false)?;
    assert_eq!(snap.report["coverage"]["tle_epoch"]["n"], 1);
    assert_eq!(snap.report["field_audit"]["tle_epoch"]["valid"], 2);
    assert_eq!(snap.report["duplicates"], 1);
    let item: String = db.query_row("SELECT item FROM temp.kt_stage", [], |r| r.get(0))?;
    assert!(!item.contains(FIRST) && !item.contains(SECOND));
    db.execute_batch(include_str!("../catalogue.sql"))?;
    stage::publish(&db, "test-time")?;
    let got = spacesafety_catalogue::query::lookup(&db, None, 5)?;
    let field = &got["fields"]["tle_epoch"];
    assert_eq!(field["value"], EPOCH);
    assert_eq!(field["evidence"][0]["feed"], "keeptrack-catalogue");
    assert_eq!(field["evidence"][0]["path"], "tle1");
    assert_eq!(field["evidence"][0]["observed_at"], "test-time");
    let single = serde_json::to_value(Record::parse(
        &json!({"TLE_LINE_1":FIRST,"TLE_LINE_2":SECOND}),
        Some(5),
        true,
    )?)?;
    assert_eq!(single["tleEpoch"], EPOCH);
    assert_eq!(single["tleEpochStatus"], "valid");
    for (a, b, reason) in [
        (FIRST.to_string(), "".to_string(), "missing_pair"),
        (
            FIRST.to_string(),
            SECOND.replace("00005", "00006"),
            "identity_conflict",
        ),
        (
            FIRST.to_string(),
            SECOND.replace("348.", "349."),
            "invalid_format",
        ),
        (
            FIRST.replace("00179.", "00367."),
            SECOND.into(),
            "invalid_date",
        ),
        (FIRST.replace("00005", "00000"), SECOND.into(), "unassigned"),
    ] {
        let row = serde_json::to_value(Record::parse(
            &json!({"tle1":a,"tle2":b,"name":"retained"}),
            None,
            false,
        )?)?;
        assert_eq!(row["tleEpochStatus"], reason);
        assert!(row["tleEpoch"].is_null());
        assert_eq!(row["name"], "retained");
    }
    Ok(())
}

#[test]
fn conflicting_duplicate_never_overwrites() -> Result<()> {
    for line in [FIRST, "1 00000U 26067CY "] {
        for key in ["name", "unknown", "tle2"] {
            for (a, b) in [("a", "b"), ("b", "a")] {
                let mut db = Connection::open_in_memory()?;
                db.execute_batch("CREATE TABLE keeptrack_object(norad_id,name); INSERT INTO keeptrack_object VALUES(5,'previous')")?;
                let input = json!([{"tle1":line,(key):a},{"tle1":line,(key):b}]).to_string();
                let r = refresh(&mut db, None, |db| response(db, input.as_bytes(), false))?;
                assert_eq!(r["reason"], "duplicate_identity_conflict");
                assert_eq!(
                    db.query_row("SELECT name FROM keeptrack_object", [], |r| r
                        .get::<_, String>(0))?,
                    "previous"
                );
            }
        }
    }
    let mut db = Connection::open_in_memory()?;
    let raw = json!([{"tle1":FIRST,"name":"TRAJ_START"}]).to_string();
    assert!(Snapshot::read(&mut db, &mut raw.as_bytes(), false).is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM temp.kt_stage", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
#[ignore = "requires local GP reference pairs in SS_TEST_GP_ARCHIVE_DB"]
fn local_pairs_verify_parser_only() -> Result<()> {
    use spacesafety_gp::chrono::{DateTime, Utc};
    let db = crate::diagnostics::open(Path::new(
        &std::env::var_os("SS_TEST_GP_ARCHIVE_DB").ok_or("missing GP database")?,
    ))?;
    let mut q=db.prepare("SELECT norad_id,epoch,line1,line2 FROM space_track_gp WHERE length(line1)=69 AND length(line2)=69")?;
    let mut rows = q.query([])?;
    let (mut count, mut exact, mut max_us) = (0, 0, 0);
    while let Some(row) = rows.next()? {
        let id: u32 = row.get(0)?;
        let reference = row.get::<_, String>(1)?.parse::<DateTime<Utc>>()?;
        let item = Record::parse(
            &json!({"tle1":row.get::<_,String>(2)?,"tle2":row.get::<_,String>(3)?}),
            None,
            false,
        )?
        .ok_or("missing identity")?;
        assert_eq!(id, item.norad_id);
        let value = serde_json::to_value(item)?;
        let epoch = value["tleEpoch"]
            .as_str()
            .ok_or("invalid reference pair")?
            .parse::<DateTime<Utc>>()?;
        let delta = (epoch - reference).abs();
        assert!(delta <= spacesafety_gp::chrono::Duration::milliseconds(1));
        max_us = max_us.max(delta.num_microseconds().unwrap());
        count += 1;
        exact += i32::from(delta.is_zero());
    }
    assert!(count > 0);
    eprintln!("reference pairs {count}, identical epochs {exact}, max delta {max_us} us");
    Ok(())
}
