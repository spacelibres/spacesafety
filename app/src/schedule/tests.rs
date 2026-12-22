use super::*;
fn db() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    public::prepare(&db)?;
    db.execute_batch(include_str!("../environment.sql"))?;
    Ok(db)
}
#[test]
fn due_boundaries_keep_legacy_checks_and_configured_minima() -> Result<()> {
    let db = db()?;
    db.execute_batch("INSERT INTO public_sync(feed,checked) VALUES('gp',1000),('satcat',2000);
    INSERT INTO observation_feed(source,checked_at) VALUES ('radio',3000),('solar',4000);
    INSERT INTO data_sources(id,label,kind,format,refresh_minutes,enabled,created_at,updated_at) VALUES
    ('public-radio','','','',10,1,'',''),('public-solar','','','',1,1,'',''),('public-satcat','','','',1,0,'','');")?;
    for (source, deadline) in [
        (Source::Gp, 7_201_000),
        (Source::Radio, 603_000),
        (Source::Solar, 304_000),
    ] {
        let endpoint = Endpoint::Public(source);
        let p = endpoint.plan(&db, deadline - 1)?;
        assert_eq!(p.status, "not_due");
        assert_eq!(p.next, Some(deadline));
        assert_eq!(endpoint.plan(&db, deadline)?.status, "due");
    }
    let off = Endpoint::Public(Source::Satcat).plan(&db, 99_999_999)?;
    assert_eq!(off.status, "disabled");
    assert_eq!(off.next, None);
    Ok(())
}
#[test]
fn environment_uses_matching_digest_and_latest_deadline() -> Result<()> {
    let db = db()?;
    let endpoint = Endpoint::Environment(Feed::Weather);
    db.execute_batch(
        "INSERT INTO environment_snapshot VALUES ('CelesTrak SW CSV','abc','1970-01-01','',3);
    INSERT INTO source_fetches(id,source_id,started_at,finished_at,status,seq,sha256,etag) VALUES
    ('1','celestrak-sw-csv','','1970-01-01T00:00:00.123Z','unchanged',1,'abc','A'),
    ('2','celestrak-sw-csv','','1970-01-02T00:00:00.123Z','ok',2,'def','B');",
    )?;
    let p = endpoint.plan(&db, 86_400_122)?;
    assert_eq!(p.status, "not_due");
    assert_eq!(p.validators.etag.as_deref(), Some("A"));
    assert_eq!(endpoint.plan(&db, 86_400_123)?.status, "due");
    db.execute_batch("UPDATE environment_snapshot SET sha256='new';
    INSERT INTO data_sources(id,label,kind,format,last_attempt_at,last_error,created_at,updated_at) VALUES
    ('celestrak-sw-csv','','','','1970-01-01 00:00:01','redacted','','');
    INSERT INTO source_fetches(id,source_id,started_at,status,seq) VALUES('3','celestrak-sw-csv','1970-01-01 00:11:00','running',3);")?;
    let p = endpoint.plan(&db, 0)?;
    assert_eq!(p.status, "running");
    assert_eq!(p.next, Some(960_000));
    assert!(p.validators.etag.is_none());
    assert_eq!(endpoint.plan(&db, 960_000)?.status, "due");
    db.execute_batch("DELETE FROM source_fetches WHERE id='3'")?;
    assert_eq!(endpoint.plan(&db, 900_999)?.status, "retry_later");
    assert_eq!(endpoint.plan(&db, 901_000)?.status, "due");
    Ok(())
}
#[test]
fn authorized_schedule_only_exposes_known_failure_labels() -> Result<()> {
    let mut db = db()?;
    let mut c = Cycle::read(
        &mut db,
        Authorization {
            keeptrack: Some("private"),
            ..Default::default()
        },
        Lane::All,
    )?;
    c.execute(|e| match e {
        Endpoint::KeepTrack(Group::Metrics) => {
            Ok(json!({"status":"failed","reason":"rate_limited","body":"private"}))
        }
        _ => Ok(json!({"status":"failed","reason":"private"})),
    });
    let report = c.report(true).to_string();
    assert_eq!(report.matches("rate_limited").count(), 1);
    assert!(!report.contains("private"));
    Ok(())
}
#[test]
fn separate_faults_and_hide_payloads() -> Result<()> {
    let mut db = db()?;
    db.execute_batch("INSERT INTO source_fetches(id,source_id,started_at,status,seq) VALUES('1','celestrak-eop-csv','bad','running',1);")?;
    let mut c = Cycle::read(&mut db, Authorization::default(), Lane::All)?;
    let mut calls = 0;
    c.execute(|e| {
        calls += 1;
        match e {
            Endpoint::Public(Source::Radio) => Err("sensitive".into()),
            Endpoint::Public(Source::Gp) => Ok(json!({"status":"failed","error":"sensitive"})),
            _ => Ok(json!({"status":"unchanged","wire_bytes":0})),
        }
    });
    assert_eq!(calls, 7);
    assert!(c.failed);
    let r = c.report(true);
    assert!(!r.to_string().contains("sensitive"));
    assert_eq!(r["sources"][7]["state"], "invalid_ledger");
    assert_eq!(r["sources"][6]["result"]["status"], "unchanged");
    Ok(())
}
#[test]
fn concurrent_claim_between_plan_and_execution_never_fetches() -> Result<()> {
    let mut db = db()?;
    let mut c = Cycle::read(&mut db, Authorization::default(), Lane::All)?;
    let now = store::now_ms()?;
    db.execute(
        "INSERT INTO public_sync(feed,checked) VALUES ('gp',?)",
        [now],
    )?;
    db.execute("INSERT INTO source_fetches(id,source_id,started_at,status,seq) VALUES('1','celestrak-eop-csv',?,'running',1)",[store::utc(&db,now)?])?;
    c.execute(|e| match e {
        Endpoint::Public(Source::Gp) | Endpoint::Environment(Feed::Orientation) => {
            e.execute(&mut db, Authorization::default(), false)
        }
        _ => Ok(json!({"status":"disabled"})),
    });
    assert!(!c.failed, "{}", c.report(true));
    assert_eq!(c.rows[3]["result"]["status"], "not_due");
    assert_eq!(c.rows[7]["result"]["status"], "running");
    assert_eq!(
        db.query_row("SELECT count(*) FROM source_fetches", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    let mut next = Cycle::read(&mut db, Authorization::default(), Lane::All)?;
    next.plans.retain(|p| p.status != "due");
    assert_eq!(
        next.delay(now, Duration::from_secs(600)),
        Duration::from_secs(300)
    );
    assert_eq!(
        next.delay(now, Duration::from_secs(60)),
        Duration::from_secs(60)
    );
    Ok(())
}
#[test]
fn independent_observation_deadline() -> Result<()> {
    let mut db = db()?;
    let now = store::now_ms()?;
    db.execute(
        "INSERT INTO public_sync(feed,checked,error) VALUES('socrates',?,'timeout: global')",
        [now],
    )?;
    let fast = Cycle::read(&mut db, Authorization::default(), Lane::Observations)?;
    let rest = Cycle::read(&mut db, Authorization::default(), Lane::Remaining)?;
    assert_eq!(fast.plans.len(), 2);
    assert_eq!(rest.plans.len(), 6);
    assert!(
        fast.plans
            .iter()
            .all(|p| p.status == "due" && !Lane::Remaining.accepts(p.endpoint))
    );
    assert!(
        rest.plans
            .iter()
            .any(|p| p.endpoint.id() == "public-socrates" && p.next == Some(now + 28_800_000))
    );
    Ok(())
}
#[test]
fn decay_summary_accepts_only_counts() -> Result<()> {
    let mut db = db()?;
    let mut c = Cycle::read(&mut db, Authorization::default(), Lane::All)?;
    let endpoint = Endpoint::Track(crate::space_track::Feed::Decay);
    let plan = endpoint.plan(&db, store::now_ms()?)?;
    c.rows.push(plan.row(&db)?);
    c.plans.push(plan);
    c.execute(|_|Ok(json!({"status":"ok","decay_precision":{"unknown":1,"day":2,"minute":"private","timestamp":-1,"extra":"private"}})));
    let result = &c.rows.last().unwrap()["result"];
    assert_eq!(result["decay_precision"], json!({"unknown":1,"day":2}));
    assert!(!c.report(true).to_string().contains("private"));
    Ok(())
}

#[test]
fn decay_failure_filter_rejects_untrusted_categories() -> Result<()> {
    let mut db = db()?;
    let good = json!({"scanned":2,"array_end":true,"counts":{"blank":1}});
    for issues in [
        good.clone(),
        json!({"scanned":2,"array_end":true,"counts":{"private":1}}),
        json!({"scanned":2,"array_end":true,"counts":{"blank":3}}),
        json!({"scanned":2,"array_end":true,"counts":{"blank":1},"detail":"private"}),
        json!({"scanned":200001,"array_end":false,"counts":{"blank":1}}),
    ] {
        let mut c = Cycle::read(&mut db, Authorization::default(), Lane::All)?;
        let endpoint = Endpoint::Track(crate::space_track::Feed::Decay);
        let plan = endpoint.plan(&db, store::now_ms()?)?;
        c.rows.push(plan.row(&db)?);
        c.plans.push(plan);
        c.execute(|_|Ok(json!({"status":"failed","reason":"invalid_response","location":{"record":1,"field":"decay_epoch_format"},"decay_issues":issues})));
        let result = &c.rows.last().unwrap()["result"];
        assert_eq!(
            result.get("decay_issues"),
            (issues == good).then_some(&good)
        );
        assert!(!c.report(true).to_string().contains("private"));
    }
    Ok(())
}
