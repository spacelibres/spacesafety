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
fn server(replies: Vec<(u16, &'static str)>) -> (Session, thread::JoinHandle<()>) {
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
                assert_eq!(
                    line,
                    "GET /basicspacedata/query/class/cdm_public/format/json HTTP/1.1\r\n"
                );
                assert!(headers.contains(&"cookie: sid=fake; other=x".into()));
                ""
            };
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
            client: Client::with_timeout(Duration::from_secs(3)),
        },
        handle,
    )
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
    assert_eq!(s.poll(&mut db)?["processed"], 1);
    assert_eq!(s.poll(&mut db)?["status"], "not_due");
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
        assert_eq!(s.poll(&mut db)?["status"], status);
    }
    assert_eq!(s.poll(&mut db)?["status"], "retry_later");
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
fn refused_responses_stop_new_calls() -> Result<()> {
    for reply in [(429, "limit"), (200, r#"[{"error":"Query rate limit"}]"#)] {
        let (s, t) = server(vec![(200, "{}"), reply]);
        assert!(s.query().is_err());
        t.join().unwrap();
        assert!(s.budget.charge(false).is_err());
        fs::remove_dir_all(s.budget.dir)?;
    }
    Ok(())
}
#[test]
fn login_errors_are_private() -> Result<()> {
    for code in [200, 302] {
        let (s, t) = server(vec![(code, "Failed test@example.org")]);
        let mut db = Connection::open_in_memory()?;
        let r = s.poll(&mut db)?;
        assert_eq!(
            r,
            json!({"status":"failed","reason":"request_or_budget_failed"})
        );
        assert!(s.cookie.borrow().is_none());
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
