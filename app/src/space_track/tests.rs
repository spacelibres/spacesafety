use super::*;
use crate::store;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
};
const ROW: &str = r#"[{"CDM_ID":12,"TCA":"2026-12-22 11:22:33","MIN_RNG":"31","PC":"null","SAT_1_ID":"4","SAT_2_ID":5,"EMERGENCY_REPORTABLE":"Y"}]"#;
fn budget() -> Budget {
    Budget {
        dir: std::env::temp_dir()
            .join(store::uuid(&Connection::open_in_memory().unwrap()).unwrap()),
        hourly: 10,
        daily: 20,
    }
}
#[test]
fn vault_flag_is_explicit_and_unique() -> Result<()> {
    let parse = |s: &str| options(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>());
    assert_eq!(
        parse("--only gp --windows-vault")?,
        (true, vec![Feed::Gp], true)
    );
    assert_eq!(
        parse("--windows-vault --status")?,
        (false, Feed::ALL.to_vec(), true)
    );
    assert_eq!(parse("--only gp")?, (true, vec![Feed::Gp], false));
    for args in [
        "--windows-vault",
        "--windows-vault --once --windows-vault",
        "--only --windows-vault",
        "--only ocm --windows-vault",
        "--windows-vault --prompt --once",
    ] {
        assert!(parse(args).is_err())
    }
    Ok(())
}
#[test]
fn selected_feeds_are_closed_and_unique() -> Result<()> {
    let args = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
    assert_eq!(
        selection(&args("--only gp decay"))?,
        (true, vec![Feed::Gp, Feed::Decay])
    );
    assert_eq!(selection(&args("--status"))?, (false, Feed::ALL.to_vec()));
    for s in [
        "",
        "--only",
        "--only gp gp",
        "--only https://example.org",
        "--once gp",
        "--only gp/format/json",
    ] {
        assert!(selection(&args(s)).is_err());
    }
    Ok(())
}
#[test]
fn location_identifies_invalid_record_without_content() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let mut check = |feed: Feed, input: String, n: usize, field: &str| -> Result<()> {
        let err = catalogue::Snapshot::read(&mut db, feed, &mut input.as_bytes())
            .err()
            .expect("invalid batch");
        let loc = err
            .downcast_ref::<fault::Location>()
            .expect("typed location");
        let val = json!(loc);
        assert_eq!(val, json!({"record":n,"field":field}));
        assert_eq!(safe_location(&val), Some(val));
        assert!(!err.to_string().contains("private"));
        Ok(())
    };
    let good = tle(5);
    check(Feed::Gp, format!("{good}private\n"), 2, "title")?;
    check(Feed::Gp, format!("{good}0 private\n"), 2, "line1")?;
    check(Feed::Gp, format!("{good}0 private\n1 x\n2 y\n"), 2, "line1")?;
    check(Feed::Gp, good.repeat(2), 2, "duplicate_id")?;
    check(Feed::Gp, good, 1, "snapshot_count")?;
    for (key, field) in [
        ("MSG_EPOCH", "msg_epoch"),
        ("DECAY_EPOCH", "decay_epoch"),
        ("NORAD_CAT_ID", "norad_cat_id"),
        ("MSG_TYPE", "msg_type"),
    ] {
        let row = event(Feed::Decay.path(), 11);
        let mut bad = row.clone();
        bad[key] = json!({"private":"private"});
        check(Feed::Decay, json!([row, bad]).to_string(), 2, field)?;
        check(Feed::Decay, json!([row, bad, row]).to_string(), 2, field)?;
    }
    for value in [
        json!({"record":0,"field":"private"}),
        json!({"record":1,"field":"title","extra":"private"}),
        json!({"record":-1,"field":"title"}),
    ] {
        assert!(safe_location(&value).is_none());
    }
    assert!(!db.table_exists(None, "space_track_gp")?);
    assert!(!db.table_exists(None, "space_track_decay")?);
    Ok(())
}
pub(super) fn server(replies: Vec<(u16, &'static str)>) -> (Session, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        for (code, body) in replies {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let headers = reader
                .by_ref()
                .lines()
                .map(|s| s.unwrap().to_lowercase())
                .take_while(|s| !s.is_empty())
                .collect::<Vec<_>>();
            let cookie = if line.starts_with("POST") {
                assert_eq!(line, "POST /ajaxauth/login HTTP/1.1\r\n");
                let n: usize = headers
                    .iter()
                    .find_map(|s| s.strip_prefix("content-length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                let mut bytes = vec![0; n];
                reader.read_exact(&mut bytes).unwrap();
                assert_eq!(
                    String::from_utf8(bytes).unwrap().to_lowercase(),
                    "identity=test%40example.org&password=a%26b"
                );
                "Set-Cookie: sid=fake; Secure; HttpOnly\r\nSet-Cookie: other=x; Path=/\r\n"
            } else {
                if let Some((path, n)) = body
                    .split_once('|')
                    .filter(|(path, _)| path.ends_with("/json"))
                {
                    assert_eq!(
                        line,
                        format!("GET /basicspacedata/query/class/{path} HTTP/1.1\r\n")
                    );
                    assert!(headers.contains(&"cookie: sid=fake; other=x".into()));
                    write!(socket, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").unwrap();
                    let mut out = std::io::BufWriter::new(socket);
                    write!(out, "[").unwrap();
                    for id in 1..=n.parse::<u32>().unwrap() {
                        if id > 1 {
                            write!(out, ",").unwrap()
                        }
                        if path == export::PATH {
                            write!(
                                out,
                                "{}",
                                export_fixture(n.parse::<u32>().unwrap() + 1 - id)
                            )
                            .unwrap();
                        } else {
                            serde_json::to_writer(&mut out, &event(path, id)).unwrap();
                        }
                    }
                    write!(out, "]").unwrap();
                    out.flush().unwrap();
                    continue;
                }
                if matches!(body, "gp" | "satcat" | "pairs") {
                    let feed = if body == "satcat" {
                        Feed::Satcat
                    } else {
                        Feed::Gp
                    };
                    assert_eq!(
                        line,
                        format!(
                            "GET /basicspacedata/query/class/{} HTTP/1.1\r\n",
                            feed.path()
                        )
                    );
                    assert!(headers.contains(&"cookie: sid=fake; other=x".into()));
                    write!(socket, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").unwrap();
                    let mut out = std::io::BufWriter::new(socket);
                    if feed == Feed::Gp {
                        write!(out, "[").unwrap();
                        for id in 1..=if body == "pairs" { 8001 } else { 42000 } {
                            if id > 1 {
                                write!(out, ",").unwrap()
                            }
                            let mut row = omm::tests::row(id);
                            if body == "pairs" && id <= 8000 {
                                let raw = tle(id);
                                let mut lines = raw.lines().skip(1);
                                row["TLE_LINE1"] = json!(lines.next());
                                row["TLE_LINE2"] = json!(lines.next());
                            }
                            serde_json::to_writer(&mut out, &row).unwrap();
                        }
                        write!(out, "]").unwrap();
                    } else {
                        write!(out, "[").unwrap();
                        for id in 1..=72000 {
                            if id > 1 {
                                write!(out, ",").unwrap()
                            }
                            serde_json::to_writer(&mut out,&json!({"NORAD_CAT_ID":id.to_string(),"SATNAME":"TEST OBJECT","COUNTRY":"US","SITE":"AFETR","PERIOD":"95.2","LAUNCH":"2026-02-01","INTLDES":"2026-001A","DECAY":null,"OBJECT_TYPE":"PAYLOAD","APOGEE":"475","PERIGEE":"465","INCLINATION":"51.6","RCSVALUE":"0","RCS_SIZE":"LARGE","CURRENT":"Y","LAUNCH_YEAR":"2026","LAUNCH_NUM":"1","LAUNCH_PIECE":"A","COMMENT":null,"COMMENTCODE":"","FILE":"1"})).unwrap()
                        }
                        write!(out, "]").unwrap();
                    }
                    out.flush().unwrap();
                    continue;
                }
                let gp_request = format!(
                    "GET /basicspacedata/query/class/{} HTTP/1.1\r\n",
                    Feed::Gp.path()
                );
                assert_eq!(
                    line,
                    if body == "private" {
                        gp_request.as_str()
                    } else if body.contains("DECAY_EPOCH") {
                        "GET /basicspacedata/query/class/decay/format/json HTTP/1.1\r\n"
                    } else if body == "empty-satcat" {
                        "GET /basicspacedata/query/class/satcat/format/json HTTP/1.1\r\n"
                    } else {
                        "GET /basicspacedata/query/class/cdm_public/format/json HTTP/1.1\r\n"
                    }
                );
                assert!(headers.contains(&"cookie: sid=fake; other=x".into()));
                ""
            };
            let body = if body == "empty-satcat" { "[]" } else { body };
            write!(socket,"HTTP/1.1 {code} Test\r\n{cookie}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    (
        Session {
            base,
            user: "test@example.org".into(),
            password: "a&b".into(),
            budget: budget(),
            cookie: RefCell::default(),
            login_failure: Cell::default(),
            client: Client::with_timeout(Duration::from_secs(3)),
        },
        handle,
    )
}
#[test]
fn bulk_diagnostic_survives_transport_and_respects_backoff() -> Result<()> {
    let (s, t) = server(vec![(200, "{}"), (200, "private")]);
    let mut db = Connection::open_in_memory()?;
    let report = s.poll(&mut db, Feed::Gp)?;
    t.join().unwrap();
    assert_eq!(report["status"], "failed");
    assert_eq!(report["location"], json!({"record":1,"field":"title"}));
    assert!(!report.to_string().contains("private"));
    let reason: String = db.query_row("SELECT last_error FROM data_sources", [], |r| r.get(0))?;
    assert_eq!(reason, "invalid_response");
    assert_eq!(s.poll(&mut db, Feed::Gp)?["status"], "retry_later");
    assert!(!db.table_exists(None, "space_track_gp")?);
    fs::remove_dir_all(s.budget.dir)?;
    Ok(())
}
#[test]
fn refresh_session_once_and_preserve_history() -> Result<()> {
    let (s, t) = server(vec![
        (200, "{}"),
        (401, "no"),
        (200, "{}"),
        (200, ROW),
        (
            200,
            r#"[{"CDM_ID":13,"TCA":"2026-12-23T00:00:00Z","PC":0}]"#,
        ),
        (200, "[]"),
    ]);
    let mut db = Connection::open_in_memory()?;
    assert_eq!(s.poll(&mut db, Feed::Cdm)?["processed"], 1);
    assert_eq!(s.poll(&mut db, Feed::Cdm)?["status"], "not_due");
    assert_eq!(
        db.query_row(
            "SELECT min_range_km,pc,emergency,sat1_norad,tca FROM space_track_cdm_public",
            [],
            |r| Ok((
                r.get::<_, f64>(0)?,
                r.get::<_, Option<f64>>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?
            ))
        )?,
        (0.031, None, true, 4, "2026-12-22T11:22:33.000Z".into())
    );
    for status in ["ok", "failed"] {
        db.execute("UPDATE data_sources SET last_success_at=NULL", [])?;
        assert_eq!(s.poll(&mut db, Feed::Cdm)?["status"], status);
    }
    assert_eq!(s.poll(&mut db, Feed::Cdm)?["status"], "retry_later");
    assert_eq!(
        db.query_row("SELECT count(*) FROM space_track_cdm_public", [], |r| r
            .get::<_, i32>(0))?,
        2
    );
    t.join().unwrap();
    assert_eq!(
        Connection::open(s.budget.dir.join("space-track-budget.sqlite"))?.query_row(
            "SELECT dayCount FROM budget",
            [],
            |r| r.get::<_, i32>(0)
        )?,
        6
    );
    fs::remove_dir_all(s.budget.dir)?;
    Ok(())
}
#[test]
fn contracts_rate_limit_blocks_second_query() -> Result<()> {
    for reply in [(429, "limit"), (200, r#"[{"error":"Query rate limit"}]"#)] {
        let (s, t) = server(vec![(200, "{}"), reply]);
        assert_eq!(
            crate::transport::failure(s.query().unwrap_err().as_ref()),
            "rate_limited"
        );
        t.join().unwrap();
        assert_eq!(
            crate::transport::failure(s.query().unwrap_err().as_ref()),
            "budget_exhausted"
        );

        let db = Connection::open(s.budget.dir.join("space-track-budget.sqlite"))?;
        assert_eq!(
            db.query_row("SELECT dayCount FROM budget", [], |r| r.get::<_, i32>(0))?,
            2
        );
        drop(db);
        fs::remove_dir_all(s.budget.dir)?;
    }
    Ok(())
}
#[test]
fn login_errors_are_private() -> Result<()> {
    for code in [200, 302] {
        let (s, t) = server(vec![(code, "Failed test@example.org")]);
        let mut db = Connection::open_in_memory()?;
        let r = s.poll(&mut db, Feed::Cdm)?;
        assert_eq!(
            r,
            json!({"status":"failed","reason":if code==302 {"redirect_rejected"} else {"authorization_failed"}})
        );
        assert!(s.cookie.borrow().is_none());
        assert!(s.request(Feed::Tip).is_err());
        assert_eq!(
            Connection::open(s.budget.dir.join("space-track-budget.sqlite"))?.query_row(
                "SELECT dayCount FROM budget",
                [],
                |r| r.get::<_, i32>(0)
            )?,
            1
        );
        t.join().unwrap();
        fs::remove_dir_all(s.budget.dir)?;
    }
    Ok(())
}
#[test]
fn claims_share_one_legacy_counter() -> Result<()> {
    let b = budget();
    fs::create_dir(&b.dir)?;
    let path = b.dir.join("space-track-budget.json");
    fs::write(&path, "{")?;
    assert!(b.charge(false).is_err());
    let now = store::utc(&Connection::open_in_memory()?, store::now_ms()?)?;
    fs::write(
        path,
        json!({"hour":&now[..13],"day":&now[..10],"hourCount":0,"dayCount":17}).to_string(),
    )?;
    thread::scope(|scope| {
        let handles = (0..8)
            .map(|_| scope.spawn(|| b.charge(false).is_ok()))
            .collect::<Vec<_>>();
        assert_eq!(
            handles
                .into_iter()
                .filter_map(|h| h.join().ok())
                .filter(|v| *v)
                .count(),
            3
        );
    });
    let db = Connection::open(b.dir.join("space-track-budget.sqlite"))?;
    assert_eq!(
        db.query_row("SELECT dayCount FROM budget", [], |r| r.get::<_, i64>(0))?,
        20
    );
    db.execute(
        "UPDATE budget SET hour='2026-02-30T10',day='2026-02-30'",
        [],
    )?;
    assert!(b.charge(false).is_err());
    db.execute(
        "UPDATE budget SET hour='2026-02-28T10',day='2026-02-28',dayCount=-1",
        [],
    )?;
    assert!(b.charge(false).is_err());
    drop(db);
    fs::remove_dir_all(b.dir)?;
    Ok(())
}
#[test]
fn malformed_and_rollback() -> Result<()> {
    for raw in [
        ROW.replace("null", "1.2"),
        ROW.replace("31", "-2"),
        ROW.replace("12-22", "02-30"),
        format!("{ROW}x"),
        ROW.replace("12,", "{},"),
    ] {
        assert!(cdm::Batch::parse(raw.as_bytes()).is_err());
    }
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("cdm.sql"))?;
    db.execute_batch("CREATE TRIGGER bad BEFORE INSERT ON space_track_cdm_public WHEN new.cdm_id='13' BEGIN SELECT RAISE(ABORT,'bad'); END;")?;
    let batch = cdm::Batch::parse(
        ROW.replace("}]", r#"},{"CDM_ID":13,"TCA":"2026-01-01T00:00:00Z"}]"#)
            .as_bytes(),
    )?;
    assert!(batch.write(&db.transaction()?).is_err());
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM space_track_cdm_public", [], |r| r
            .get::<_, i32>(0))?,
        0
    );
    Ok(())
}
pub(super) fn tle(id: u32) -> String {
    let fix = |s: String| {
        let checksum = s
            .bytes()
            .map(|b| {
                if b.is_ascii_digit() {
                    u32::from(b - b'0')
                } else {
                    u32::from(b == b'-')
                }
            })
            .sum::<u32>()
            % 10;
        format!("{s}{checksum}")
    };
    let a = fix(format!(
        "1 {id:05}U 58002B   00179.78495062  .00000023  00000-0  28098-4 0  475"
    ));
    let b = fix(format!(
        "2 {id:05}  34.2682 348.7242 1859667 331.7664  19.3264 10.8241915741366"
    ));
    format!("0 TEST {id}\r\n{a}\r\n{b}\r\n")
}
#[test]
fn bulk_http_and_sqlite() -> Result<()> {
    let (mut s, t) = server(vec![
        (200, "{}"),
        (200, "gp"),
        (200, "satcat"),
        (200, "empty-satcat"),
    ]);
    s.client = Client::with_timeout(Duration::from_secs(60));
    fs::create_dir(&s.budget.dir)?;
    let file = s.budget.dir.join("isolated.sqlite");
    let mut db = Connection::open(&file)?;
    db.execute_batch("CREATE TABLE ct_gp(norad INTEGER PRIMARY KEY,name TEXT);INSERT INTO ct_gp VALUES(5,'other');")?;
    for (feed, n) in [(Feed::Gp, 42000), (Feed::Satcat, 72000)] {
        let report = s.poll(&mut db, feed)?;
        eprintln!("{feed:?} {report}");
        assert_eq!(report["processed"], n);
        if feed == Feed::Gp {
            assert_eq!(report["tle_unavailable"], n);
        } else {
            assert_eq!(report["field_audit"]["rows"], 72000);
            assert_eq!(
                report["field_audit"]["known"]["RCSVALUE"]["nonempty"],
                72000
            );
            assert_eq!(report["field_audit"]["known"]["COMMENTCODE"]["nonempty"], 0);
        }
        assert_eq!(s.poll(&mut db, feed)?["status"], "not_due");
        assert!(!db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_temp_master WHERE name='st_stage')",
            [],
            |r| r.get::<_, bool>(0)
        )?);
    }
    crate::catalogue::assert_identity_index(&db, "space_track_satcat", "intl_des")?;
    assert_eq!(
        db.query_row("SELECT name FROM ct_gp WHERE norad=5", [], |r| r
            .get::<_, String>(0))?,
        "other"
    );
    assert_eq!(
        db.query_row(
            "SELECT period_min FROM space_track_satcat WHERE norad_id=72000",
            [],
            |r| r.get::<_, f64>(0)
        )?,
        95.2
    );
    assert_eq!(
        db.query_row(
            "SELECT format FROM data_sources WHERE id='space-track-gp'",
            [],
            |r| r.get::<_, String>(0)
        )?,
        "json"
    );
    db.execute(
        "UPDATE data_sources SET last_success_at=NULL WHERE id='space-track-satcat'",
        [],
    )?;
    assert_eq!(s.poll(&mut db, Feed::Satcat)?["status"], "failed");
    let audit: String = db.query_row(
        "SELECT stats FROM catalogue_input_audit WHERE feed='space-track-satcat'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(serde_json::from_str::<Value>(&audit)?["rows"], 72000);
    eprintln!("SATCAT input audit {} bytes", audit.len());
    assert_eq!(
        db.query_row("SELECT count(*) FROM space_track_satcat", [], |r| r
            .get::<_, i64>(0))?,
        72000
    );
    t.join().unwrap();
    drop(db);
    eprintln!("isolated db bytes {}", file.metadata()?.len());
    fs::remove_dir_all(s.budget.dir)?;
    Ok(())
}
#[test]
fn reject_incomplete_or_damaged_catalogues() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    for input in [
        tle(5),
        tle(5).repeat(2),
        tle(5).replace("4753", "4750"),
        "X".repeat(512),
    ] {
        assert!(catalogue::Snapshot::read(&mut db, Feed::Gp, &mut input.as_bytes()).is_err());
    }
    for input in [
        "[]",
        "[{",
        r#"[{"NORAD_CAT_ID":"1","SATNAME":"a","INCLINATION":181}]"#,
    ] {
        assert!(catalogue::Snapshot::read(&mut db, Feed::Satcat, &mut input.as_bytes()).is_err());
    }
    assert!(!db.table_exists(None, "space_track_gp")?);
    Ok(())
}
fn event(path: &str, id: u32) -> Value {
    match path {
        "tip/format/json" => {
            json!({"NORAD_CAT_ID":id,"MSG_EPOCH":"2026-12-22 01:00:00","DECAY_EPOCH":"2026-12-24 02:00:00","WINDOW":"15.5","LAT":"40","LON":"270","INCL":"98.5","DIRECTION":"ascending","HIGH_INTEREST":"Y","ID":id})
        }
        "decay/format/json" => {
            json!({"NORAD_CAT_ID":id,"MSG_EPOCH":"2026-12-22 01:00:00","DECAY_EPOCH":"2026-12-21 02:00:00","OBJECT_NAME":"SIMULATED OBJECT","INTLDES":"2000-001A","COUNTRY":"EX","SOURCE":"TIP","RCS_SIZE":"SMALL","MSG_TYPE":"Historical"})
        }
        "boxscore/format/json" => {
            json!({"COUNTRY":if id==1{"ALL".into()}else{format!("TEST{id}")},"SPADOC_CD":"EX","ORBITAL_PAYLOAD_COUNT":"2","ORBITAL_ROCKET_BODY_COUNT":"3","ORBITAL_DEBRIS_COUNT":"4","ORBITAL_TOTAL_COUNT":"9","DECAYED_PAYLOAD_COUNT":1,"DECAYED_ROCKET_BODY_COUNT":0,"DECAYED_DEBRIS_COUNT":0,"DECAYED_TOTAL_COUNT":1,"COUNTRY_TOTAL":10})
        }
        "launch_site/format/json" => {
            json!({"SITE_CODE":format!("A{id}"),"LAUNCH_SITE":"Test launch site"})
        }
        _ => panic!(),
    }
}
#[test]
fn events_http_and_sqlite() -> Result<()> {
    let (mut s, t) = server(vec![
        (200, "{}"),
        (200, "tip/format/json|26184"),
        (200, "decay/format/json|143546"),
        (200, "boxscore/format/json|122"),
        (200, "launch_site/format/json|45"),
    ]);
    s.client = Client::with_timeout(Duration::from_secs(90));
    fs::create_dir(&s.budget.dir)?;
    let file = s.budget.dir.join("events.sqlite");
    let mut db = Connection::open(&file)?;
    for (feed, n) in [
        (Feed::Tip, 26184),
        (Feed::Decay, 143546),
        (Feed::Boxscore, 122),
        (Feed::LaunchSite, 45),
    ] {
        let report = s.poll(&mut db, feed)?;
        eprintln!("{feed:?} {report}");
        assert_eq!(report["processed"], n);
        if feed == Feed::Decay {
            assert_eq!(
                report["decay_precision"],
                json!({"day":0,"minute":0,"timestamp":n,"unknown":0})
            );
        }
        assert_eq!(s.poll(&mut db, feed)?["status"], "not_due");
    }
    t.join().unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM space_track_tip WHERE window_min=15.5 AND lat_deg=40 AND lon_deg=-90 AND high_interest=1 AND msg_epoch='2026-12-22T01:00:00.000Z'",[],|r|r.get::<_,i64>(0))?,26184);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM space_track_decay WHERE msg_type='Historical'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        143546
    );
    assert_eq!(
        db.query_row(
            "SELECT country_total FROM space_track_boxscore WHERE country='ALL'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        10
    );
    assert_eq!(
        db.query_row(
            "SELECT name FROM launch_site WHERE site_code='A45'",
            [],
            |r| r.get::<_, String>(0)
        )?,
        "Test launch site"
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM source_fetches WHERE status='ok'",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        4
    );
    assert_eq!(
        Connection::open(s.budget.dir.join("space-track-budget.sqlite"))?.query_row(
            "SELECT dayCount FROM budget",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        5
    );
    drop(db);
    eprintln!("isolated db bytes {}", file.metadata()?.len());
    fs::remove_dir_all(s.budget.dir)?;
    Ok(())
}
fn import(db: &mut Connection, feed: Feed, rows: Vec<Value>) -> Result<usize> {
    let bytes = serde_json::to_vec(&rows)?;
    let batch = catalogue::Snapshot::read(db, feed, &mut bytes.as_slice())?;
    let tx = db.transaction()?;
    let count = batch.publish(&tx, "now")?;
    tx.commit()?;
    Ok(count)
}
#[test]
fn prediction_history_and_revisions() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let mut row = event(Feed::Tip.path(), 1);
    row["WINDOW"] = Value::Null;
    import(&mut db, Feed::Tip, vec![row.clone()])?;
    row["DECAY_EPOCH"] = json!("2026-12-25 01:00:00");
    row["WINDOW"] = json!(0);
    import(&mut db, Feed::Tip, vec![row.clone()])?;
    for (k, v) in [
        ("WINDOW", json!(-1)),
        ("MSG_EPOCH", json!("2026-02-30 00:00:00")),
        ("LAT", json!(91)),
        ("NORAD_CAT_ID", json!(0)),
    ] {
        let mut broken = row.clone();
        broken[k] = v;
        assert!(import(&mut db, Feed::Tip, vec![row.clone(), broken]).is_err());
    }
    assert_eq!(
        db.query_row(
            "SELECT count(*),count(window_min) FROM space_track_tip",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        )?,
        (2, 1)
    );
    let confirmed = event(Feed::Decay.path(), 1);
    db.execute_batch("CREATE TRIGGER no_rewrite BEFORE UPDATE ON space_track_tip BEGIN SELECT RAISE(ABORT,'unchanged'); END;")?;
    import(&mut db, Feed::Tip, vec![row])?;
    let mut forecast = confirmed.clone();
    forecast["MSG_TYPE"] = json!("Prediction");
    forecast["DECAY_EPOCH"] = json!("2026-12-26T00:00:00Z");
    import(
        &mut db,
        Feed::Decay,
        vec![confirmed.clone(), forecast.clone()],
    )?;
    db.execute_batch("CREATE TRIGGER no_rewrite_decay BEFORE UPDATE ON space_track_decay BEGIN SELECT RAISE(ABORT,'unchanged'); END;")?;
    import(&mut db, Feed::Decay, vec![confirmed])?;
    import(&mut db, Feed::Decay, vec![forecast.clone()])?;
    forecast["MSG_EPOCH"] = json!("2026-12-23T00:00:00Z");
    import(&mut db, Feed::Decay, vec![forecast])?;
    assert_eq!(
        db.query_row(
            "SELECT count(*),sum(msg_type='Historical') FROM space_track_decay",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        )?,
        (2, 1)
    );
    Ok(())
}
#[test]
fn incomplete_or_failed_reference_keeps_old_data() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    for feed in [Feed::LaunchSite, Feed::Boxscore] {
        let rows = |n| (1..=n).map(|id| event(feed.path(), id)).collect::<Vec<_>>();
        import(&mut db, feed, rows(100))?;
        assert!(import(&mut db, feed, rows(80)).is_err());
        let mut broken = rows(100);
        broken[2] = Value::Null;
        assert!(import(&mut db, feed, broken).is_err());
        let (_, table, _) = events::Dataset::for_feed(feed)?.metadata();
        db.execute_batch(&format!("CREATE TRIGGER reject_{table} BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'test');END;"))?;
        assert!(import(&mut db, feed, rows(99)).is_err());
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))?,
            100
        );
    }
    Ok(())
}

#[test]
fn decay_time_precision_and_unknown_revisions() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let make = |id, epoch: Value| {
        let mut r = event(Feed::Decay.path(), id);
        r["DECAY_EPOCH"] = epoch;
        r
    };
    let day = make(1, json!("2024-02-29"));
    let unknown = make(1, Value::Null);
    let rows = vec![
        day.clone(),
        unknown.clone(),
        make(2, json!("2024-02-29 23:59")),
        make(3, json!("2024-02-29T23:59:59.123456Z")),
        make(4, Value::Null),
    ];
    assert_eq!(import(&mut db, Feed::Decay, rows)?, 4);
    assert_eq!(
        json!(decay::Precision::staged(&db)?),
        json!({"day":1,"minute":1,"timestamp":1,"unknown":1})
    );
    let values = |db: &Connection| {
        db.prepare("SELECT decay_epoch FROM space_track_decay ORDER BY norad_id")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()
    };
    let expected = [
        "2024-02-29",
        "2024-02-29T23:59Z",
        "2024-02-29T23:59:59.123456Z",
        "",
    ];
    assert_eq!(values(&db)?, expected);
    import(&mut db, Feed::Decay, vec![unknown])?;
    assert_eq!(values(&db)?, expected);
    import(
        &mut db,
        Feed::Decay,
        vec![make(4, json!("2025-01-01T01:30Z"))],
    )?;
    assert_eq!(values(&db)?[3], "2025-01-01T01:30Z");
    Ok(())
}

#[test]
fn decay_invalid_batch_is_private_and_atomic() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let row = event(Feed::Decay.path(), 1);
    import(&mut db, Feed::Decay, vec![row.clone()])?;
    for (epoch, field) in [
        (Some("2023-02-29"), "decay_date"),
        (Some("2025-12-01 24:00"), "decay_minute"),
        (Some("private"), "decay_epoch_format"),
        (Some("2025-01-01T12:05:01+01:00"), "decay_epoch_format"),
        (Some(""), "decay_epoch_format"),
        (None, "decay_epoch_missing"),
    ] {
        let mut bad = row.clone();
        if let Some(s) = epoch {
            bad["DECAY_EPOCH"] = json!(s)
        } else {
            bad.as_object_mut().unwrap().remove("DECAY_EPOCH");
        }
        let err = import(
            &mut db,
            Feed::Decay,
            vec![event(Feed::Decay.path(), 2), bad],
        )
        .unwrap_err();
        let loc = err.downcast_ref::<fault::Location>().unwrap();
        assert_eq!(json!(loc), json!({"record":2,"field":field}));
        assert!(!err.to_string().contains("private"));
        assert_eq!(
            db.query_row("SELECT count(*) FROM space_track_decay", [], |r| r
                .get::<_, u32>(0))?,
            1
        );
    }
    for key in ["DECAY_EPOCH", "MSG_EPOCH"] {
        for epoch in [Value::Null, json!("2025-12-01"), json!("2025-12-01 23:00")] {
            let mut bad = event(Feed::Tip.path(), 2);
            bad[key] = epoch.clone();
            assert!(import(&mut db, Feed::Tip, vec![bad]).is_err());
            if key == "MSG_EPOCH" {
                let mut bad = row.clone();
                bad[key] = epoch;
                assert!(import(&mut db, Feed::Decay, vec![bad]).is_err());
            }
        }
    }
    Ok(())
}

#[test]
fn decay_unpadded_hour_is_calendar_checked() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    let mut row = event(Feed::Decay.path(), 1);
    row["DECAY_EPOCH"] = json!("2024-02-29 0:00:00");
    import(&mut db, Feed::Decay, vec![row.clone()])?;
    assert_eq!(
        db.query_row("SELECT decay_epoch FROM space_track_decay", [], |r| r
            .get::<_, String>(0))?,
        "2024-02-29T00:00:00.000Z"
    );
    row["DECAY_EPOCH"] = json!("2024-02-29 9:08:07Z");
    import(&mut db, Feed::Decay, vec![row.clone()])?;
    assert_eq!(
        db.query_row("SELECT decay_epoch FROM space_track_decay", [], |r| r
            .get::<_, String>(0))?,
        "2024-02-29T09:08:07.000Z"
    );
    for s in [
        "2023-02-29 0:00:00",
        "2024-02-29 0:60:00",
        "2024-02-29 9:00:60",
        "2024-02-29  :00:00",
        "2024-02-29 0:00:00+08:00",
    ] {
        row["DECAY_EPOCH"] = json!(s);
        assert!(import(&mut db, Feed::Decay, vec![row.clone()]).is_err());
    }
    let mut tip = event(Feed::Tip.path(), 1);
    tip["DECAY_EPOCH"] = json!("2024-02-29 0:00:00");
    assert!(import(&mut db, Feed::Tip, vec![tip]).is_err());
    Ok(())
}

#[test]
fn decay_failed_scan_is_bounded_private_and_atomic() -> Result<()> {
    let body = r#"[
      {"NORAD_CAT_ID":1,"MSG_EPOCH":"2024-01-01 00:00:00","DECAY_EPOCH":"2024-01-01","MSG_TYPE":"Historical"},
      {"NORAD_CAT_ID":2,"MSG_EPOCH":"2024-01-01 00:00:00","DECAY_EPOCH":"private","MSG_TYPE":"Historical"},
      {"NORAD_CAT_ID":3,"MSG_EPOCH":"2024-01-01 00:00:00","DECAY_EPOCH":"2024-01-01 0:00:00","MSG_TYPE":"Historical"},
      {"NORAD_CAT_ID":4,"MSG_EPOCH":null},
      {"NORAD_CAT_ID":5,"MSG_EPOCH":"2024-01-01 00:00:00","DECAY_EPOCH":"   "},
      {"NORAD_CAT_ID":6,"MSG_EPOCH":"2024-01-01 00:00:00","DECAY_EPOCH":"2024-01-01 12:00:00 UTC"},
      {"NORAD_CAT_ID":0,"OBJECT_NAME":"private"}
    ]"#;
    let (s, t) = server(vec![(200, "{}"), (200, body)]);
    let mut db = Connection::open_in_memory()?;
    import(&mut db, Feed::Decay, vec![event(Feed::Decay.path(), 99)])?;
    let report = s.poll(&mut db, Feed::Decay)?;
    t.join().unwrap();
    assert_eq!(report["reason"], "invalid_response");
    assert_eq!(
        report["location"],
        json!({"record":2,"field":"decay_epoch_format"})
    );
    let issues = &report["decay_issues"];
    assert_eq!(
        issues,
        &json!({"scanned":6,"array_end":true,"counts":{"text":1,"message_time":1,"blank":1,"utc_suffix":1,"norad":1}})
    );
    assert_eq!(safe_issues(issues).as_ref(), Some(issues));
    assert!(!report.to_string().contains("private"));
    assert_eq!(
        db.query_row(
            "SELECT group_concat(norad_id) FROM space_track_decay",
            [],
            |r| r.get::<_, String>(0)
        )?,
        "99"
    );
    assert_eq!(s.poll(&mut db, Feed::Decay)?["status"], "retry_later");
    fs::remove_dir_all(s.budget.dir)?;
    for (tail, n) in [
        ("{}".to_owned(), 1),
        (
            "0,".repeat(decay::DIAGNOSTIC_LIMIT as usize),
            decay::DIAGNOSTIC_LIMIT,
        ),
    ] {
        let raw = format!("[{tail}");
        let err = catalogue::Snapshot::read(&mut db, Feed::Decay, &mut raw.as_bytes())
            .err()
            .unwrap();
        let location = err.downcast_ref::<fault::Location>().unwrap();
        let stats = json!(location.decay_issues);
        assert_eq!(
            stats,
            json!({"scanned":n,"array_end":false,"counts":{"norad":n}})
        );
    }
    Ok(())
}

pub(super) fn export_fixture(id: u32) -> String {
    let mut row = omm::tests::row(id);
    let lines = tle(id);
    let mut lines = lines.lines().skip(1);
    row["TLE_LINE1"] = json!(lines.next());
    row["TLE_LINE2"] = json!(lines.next());
    for (key, v) in [
        ("ORIGINATOR", "TEST LAB"),
        ("CREATION_DATE", "2026-01-01 12:00:00"),
        ("OBJECT_ID", "2000-001A"),
        ("ELEMENT_SET_NO", "123"),
        ("REV_AT_EPOCH", "458"),
        ("MEAN_MOTION_DOT", "0.00000023"),
        ("MEAN_MOTION_DDOT", "0"),
        ("PERIOD", "135.0"),
    ] {
        row[key] = json!(v);
    }
    format!(
        r#"{{ "VENDOR_FIELD" : "preserve this", {}"#,
        &row.to_string()[1..]
    )
}

#[test]
fn omm_export_one_refresh_two_outputs_and_no_early_repeat() -> Result<()> {
    let (mut s, t) = server(vec![
        (200, "{}"),
        (
            200,
            "gp/decay_date/null-val/epoch/%3Enow-10/format/json|8000",
        ),
    ]);
    s.client = Client::with_timeout(Duration::from_secs(60));
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE objects(norad_id INTEGER);
        INSERT INTO objects VALUES(55),(NULL),(55),(2),(8001);",
    )?;
    let dir = tempfile::tempdir()?;
    let report = export::execute(&mut db, &s, Some(dir.path()))?;
    t.join().unwrap();
    assert_eq!(report["count"], 2);
    assert_eq!(report["targets"], 3);
    assert_eq!(report["missing"], 1);
    assert_eq!(report["gp_processed"], 8000);
    let raw = fs::read_to_string(dir.path().join("starlink-omm.json"))?;
    assert_eq!(
        raw,
        format!("[\n{},\n{}\n]\n", export_fixture(2), export_fixture(55))
    );
    let kvn = fs::read_to_string(dir.path().join("starlink-omm.kvn"))?;
    assert_eq!(kvn.matches("DATA_STOP").count(), 2);
    assert!(kvn.find("NORAD_CAT_ID = 2\n").unwrap() < kvn.find("NORAD_CAT_ID = 55\n").unwrap());
    for line in [
        "EPOCH = 2000-06-27T18:50:19.733568",
        "CREATION_DATE = 2026-01-01T12:00:00",
        "ORIGINATOR = TEST LAB",
        "PERIOD = 135.0",
        "MEAN_MOTION_DOT = 0.00000023",
    ] {
        assert_eq!(kvn.lines().filter(|s| *s == line).count(), 2);
    }
    assert!(!db.table_exists(Some("temp"), "omm_targets")?);
    assert_eq!(s.poll(&mut db, Feed::Gp)?["status"], "not_due");
    assert!(export::execute(&mut db, &s, Some(dir.path())).is_err());
    assert_eq!(
        fs::read_to_string(dir.path().join("starlink-omm.json"))?,
        raw
    );
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    assert_eq!(
        Connection::open(s.budget.dir.join("space-track-budget.sqlite"))?.query_row(
            "SELECT dayCount FROM budget",
            [],
            |r| r.get::<_, i32>(0)
        )?,
        2
    );
    fs::remove_dir_all(s.budget.dir)?;
    Ok(())
}

#[test]
fn omm_export_short_response_does_not_publish() -> Result<()> {
    let (s, t) = server(vec![
        (200, "{}"),
        (200, "gp/decay_date/null-val/epoch/%3Enow-10/format/json|2"),
    ]);
    let mut db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE objects(norad_id INTEGER);INSERT INTO objects VALUES(2)")?;
    let dir = tempfile::tempdir()?;
    for name in ["starlink-omm.json", "starlink-omm.kvn"] {
        fs::write(dir.path().join(name), "previous")?;
    }
    assert!(export::execute(&mut db, &s, Some(dir.path())).is_err());
    t.join().unwrap();
    for name in ["starlink-omm.json", "starlink-omm.kvn"] {
        assert_eq!(fs::read_to_string(dir.path().join(name))?, "previous");
    }
    assert!(!db.table_exists(None, "space_track_gp")?);
    assert!(!db.table_exists(Some("temp"), "omm_targets")?);
    assert_eq!(s.poll(&mut db, Feed::Gp)?["status"], "retry_later");
    fs::remove_dir_all(s.budget.dir)?;
    Ok(())
}

#[test]
fn decay_daily_backoff_and_incremental_empty_success() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(include_str!("../ledger.sql"))?;
    assert!(decay::incremental_path(&db)?.is_none());
    let now = store::now_ms()?;
    let attempt = store::utc(&db, now - 3_601_000)?;
    db.execute("INSERT INTO data_sources(id,label,kind,format,last_attempt_at,last_error,created_at,updated_at)
        VALUES('space-track-decay','decay','space-track','json',?1,'invalid_response',?1,?1)",[&attempt])?;
    let plan = Endpoint::Track(Feed::Decay).plan(&db, now)?.row(&db)?;
    assert_eq!(plan["state"], "retry_later");
    assert_eq!(
        plan["next_allowed_utc"],
        store::utc(&db, now - 3_601_000 + 86_400_000)?
    );
    db.execute_batch("UPDATE data_sources SET last_error=NULL,last_success_at='2025-01-01T10:00:01Z',last_attempt_at='2025-01-01T10:00:00Z';
        INSERT INTO source_fetches(id,source_id,started_at,status,seq) VALUES('a','space-track-decay','2025-01-01T10:00:00.500Z','ok',1)")?;
    assert!(decay::incremental_path(&db).is_err());
    import(&mut db, Feed::Decay, vec![event(Feed::Decay.path(), 1)])?;
    let (s, t) = server(vec![
        (200, "{}"),
        (
            200,
            "decay/MSG_EPOCH/%3E2025-01-01%2010:00:00/format/json|0",
        ),
    ]);
    let report = s.poll(&mut db, Feed::Decay)?;
    t.join().unwrap();
    assert_eq!(report["status"], "unchanged");
    assert_eq!(report["processed"], 0);
    assert_eq!(
        db.query_row("SELECT count(*) FROM space_track_decay", [], |r| r
            .get::<_, i32>(0))?,
        1
    );
    assert_eq!(s.poll(&mut db, Feed::Decay)?["status"], "not_due");
    fs::remove_dir_all(s.budget.dir)?;
    Ok(())
}

#[test]
fn omm_export_rejects_escaped_ocm_and_nested_fields_before_capture() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TEMP TABLE omm_targets(norad INTEGER PRIMARY KEY,raw TEXT);
                       INSERT INTO omm_targets(norad) VALUES(5)",
    )?;
    for extra in [
        r#""CCSDS_OC\u004d_VERS":"3.0""#,
        r#""COMMENT":"TRAJ_\u0053TART""#,
        r#""OTHER":{"child":1}"#,
    ] {
        let input = format!("[{{{extra},{}]", &export_fixture(5)[1..]);
        let error = catalogue::Snapshot::read_special(
            &mut db,
            Feed::Gp,
            &mut input.as_bytes(),
            true,
            false,
        )
        .err()
        .ok_or("unexpected success")?;
        assert!(error.to_string().contains("invalid OMM fields"), "{error}");
        assert_eq!(
            db.query_row("SELECT count(raw) FROM temp.omm_targets", [], |row| row
                .get::<_, i64>(0))?,
            0
        );
    }
    Ok(())
}

#[test]
fn seven_archives_share_a_session_and_verify_offline() -> Result<()> {
    let (mut s, t) = server(vec![
        (200, "{}"),
        (200, ROW),
        (200, "pairs"),
        (200, "tip/format/json|26184"),
        (200, "satcat"),
        (200, "decay/format/json|143546"),
        (200, "boxscore/format/json|122"),
        (200, "launch_site/format/json|45"),
    ]);
    s.client = Client::with_timeout(Duration::from_secs(90));
    let root = tempfile::tempdir()?;
    let mut db = Connection::open_in_memory()?;
    // This prior successful fetch would select the incremental endpoint for ordinary polling.
    db.execute_batch(include_str!("../ledger.sql"))?;
    db.execute_batch("INSERT INTO source_fetches(id,source_id,started_at,finished_at,status,seq) VALUES('prior','space-track-decay','2024-01-01T00:00:00Z','2024-01-01T00:01:00Z','ok',1)")?;
    let expected = Feed::ALL
        .into_iter()
        .zip([1, 8000, 26184, 72000, 143546, 122, 45]);
    for (feed, count) in expected.clone() {
        let report = s.poll_mode(&mut db, feed, false, Some(root.path()))?;
        assert_eq!(report["archive_rows"], count, "{feed:?} {report}");
        let file = std::path::Path::new(report["archive"].as_str().unwrap());
        let hash = crate::archive_dedupe::digest(file)?.1;
        assert_eq!(report["archive_sha256"], hash);
        assert_eq!(report["archive_created"], true);
        let stored:String=db.query_row("SELECT sha256 FROM source_fetches WHERE source_id=? AND status='ok' AND path IS NOT NULL",[feed.id()],|r|r.get(0))?;
        assert_eq!(hash, stored);
        if feed == Feed::Gp {
            assert_eq!(report["processed"], 8001);
            assert_eq!(report["archive_missing"], 1);
            assert_ne!(report["response_sha256"], hash);
        } else {
            assert_eq!(report["response_sha256"], hash);
        }
        assert_eq!(
            s.poll_mode(&mut db, feed, false, Some(root.path()))?["status"],
            "not_due"
        );
    }
    t.join().unwrap();
    let checked = archive::verify(root.path(), &Feed::ALL, None)?;
    for (feed, count) in expected {
        assert_eq!(checked["rows"][feed.id()]["rows"], count);
        let file = std::path::Path::new(checked["rows"][feed.id()]["path"].as_str().unwrap());
        match feed {
            Feed::Gp => ingest::test_archive(root.path())?,
            Feed::Satcat => {
                let (_, stats) = crate::sources_load::stage(
                    &Connection::open_in_memory()?,
                    crate::sources_load::Source::Satcat,
                    file,
                )?;
                assert_eq!(stats["imported"], count);
            }
            other => {
                let name = match other {
                    Feed::Tip => "tip",
                    Feed::Decay => "decay",
                    Feed::Boxscore => "boxscore",
                    Feed::LaunchSite => "site",
                    Feed::Cdm => "cdm",
                    _ => unreachable!(),
                };
                let report = crate::event_import::run(&[
                    "--db".into(),
                    root.path()
                        .join("absent.sqlite")
                        .to_string_lossy()
                        .into_owned(),
                    "--check".into(),
                    "--archive-root".into(),
                    root.path().to_string_lossy().into_owned(),
                    "--only".into(),
                    name.into(),
                ])?;
                assert_eq!(report["feeds"][name]["rows"], count);
            }
        }
    }
    fs::remove_dir_all(s.budget.dir)?;
    Ok(())
}

#[test]
fn archived_cdm_dedup_damage_and_rollback() -> Result<()> {
    let (s, t) = server(vec![
        (200, "{}"),
        (200, ROW),
        (200, ROW),
        (200, r#"[{"CDM_ID":14,"TCA":"2026-12-23T00:00:00Z"}]"#),
    ]);
    let root = tempfile::tempdir()?;
    let mut db = Connection::open_in_memory()?;
    let poll = |db: &mut Connection| s.poll_mode(db, Feed::Cdm, false, Some(root.path()));
    let first = poll(&mut db)?;
    let file = std::path::Path::new(first["archive"].as_str().unwrap());
    assert_eq!(fs::read(file)?, ROW.as_bytes());
    // The archived fetch is an independent clock even when registry history is missing.
    db.execute("UPDATE data_sources SET last_success_at=NULL", [])?;
    assert_eq!(poll(&mut db)?["status"], "not_due");
    db.execute(
        "UPDATE source_fetches SET finished_at='2025-01-01T00:00:00Z'",
        [],
    )?;
    let repeated = poll(&mut db)?;
    assert_eq!(repeated["archive_created"], false);
    assert_eq!(repeated["status"], "unchanged");
    assert_eq!(repeated["processed"], 1);
    fs::write(file, format!("{ROW} "))?;
    assert!(archive::verify(root.path(), &[Feed::Cdm], None).is_err());
    fs::write(file, ROW)?;
    db.execute_batch("UPDATE data_sources SET last_success_at=NULL; UPDATE source_fetches SET finished_at='2025-01-01T00:00:00Z'; CREATE TRIGGER fail_publish BEFORE UPDATE OF sha256 ON source_fetches BEGIN SELECT RAISE(ABORT,'rollback'); END;")?;
    let other = tempfile::tempdir()?;
    assert_eq!(
        s.poll_mode(&mut db, Feed::Cdm, false, Some(other.path()))?["status"],
        "failed"
    );
    assert!(
        crate::archive_capture::latest(&other.path().join(Feed::Cdm.id()), None, "json")?.is_none()
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM space_track_cdm_public", [], |r| r
            .get::<_, u32>(0))?,
        1
    );
    assert_eq!(fs::read(file)?, ROW.as_bytes());
    t.join().unwrap();
    fs::remove_dir_all(s.budget.dir)?;
    Ok(())
}

#[test]
fn archive_rejects_escaped_ocm_before_writing_and_backs_off() -> Result<()> {
    let (s, t) = server(vec![
        (200, "{}"),
        (
            200,
            r#"[{"CDM_ID":12,"TCA":"2026-12-22 11:22:33","x":"CCSDS_\u004fCM_VERS","x":0}]"#,
        ),
    ]);
    let root = tempfile::tempdir()?;
    let mut db = Connection::open_in_memory()?;
    for status in ["failed", "retry_later"] {
        assert_eq!(
            s.poll_mode(&mut db, Feed::Cdm, false, Some(root.path()))?["status"],
            status
        );
    }
    assert!(!db.table_exists(None, "space_track_cdm_public")?);
    assert!(
        fs::read_dir(root.path().join(Feed::Cdm.id()))?
            .next()
            .is_none()
    );
    t.join().unwrap();
    fs::remove_dir_all(s.budget.dir)?;
    Ok(())
}
