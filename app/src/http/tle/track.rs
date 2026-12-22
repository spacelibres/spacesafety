use super::*;
use crate::{
    diagnostics::{Settings, budget::Budget},
    transport::Client,
};

const URL: &str = "https://www.space-track.org";
fn credentials() -> Option<(String, String)> {
    let user = env::var("SPACE_SAFETY_SPACETRACK_USER")
        .ok()?
        .trim()
        .to_owned();
    let pass = env::var("SPACE_SAFETY_SPACETRACK_PASS").ok()?;
    (!user.is_empty() && !pass.is_empty()).then_some((user, pass))
}
pub(super) fn configured() -> bool {
    credentials().is_some()
}
fn gateway() -> Failure {
    Failure(
        502,
        "bad_gateway",
        "Space-Track lookup failed".into(),
        json!({}),
    )
}

#[derive(Default)]
struct Session {
    cookie: Option<ureq::http::HeaderValue>,
    login: Option<Instant>,
    query: Option<Instant>,
}
pub(super) fn get(id: u64) -> Api<Record> {
    static SESSION: std::sync::LazyLock<Mutex<Session>> = std::sync::LazyLock::new(Mutex::default);
    let (user, pass) =
        credentials().ok_or_else(|| unavailable("Space-Track credentials not configured"))?;
    let mut session = SESSION
        .try_lock()
        .map_err(|_| unavailable("Space-Track busy"))?;
    session.fetch(
        Client::with_timeout(Duration::from_secs(18)).agent(),
        URL,
        &Budget::new(&Settings::load().map_err(|_| gateway())?),
        id,
        &user,
        &pass,
    )
}
impl Session {
    fn fetch(
        &mut self,
        agent: &ureq::Agent,
        base: &str,
        budget: &Budget,
        id: u64,
        user: &str,
        pass: &str,
    ) -> Api<Record> {
        if self
            .query
            .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
        {
            return Err(unavailable("Space-Track query cooldown"));
        }
        if self.cookie.is_none() {
            if self
                .login
                .is_some_and(|t| t.elapsed() < Duration::from_secs(600))
            {
                return Err(unavailable("Space-Track login cooldown"));
            }
            budget
                .charge(false)
                .map_err(|_| unavailable("Space-Track budget unavailable"))?;
            self.login = Some(Instant::now());
            let mut res = agent
                .post(format!("{base}/ajaxauth/login"))
                .send_form([("identity", user), ("password", pass)])
                .map_err(|e| upstream(e, budget))?;
            if !res.status().is_success()
                || read(&mut res, budget)?
                    .to_ascii_lowercase()
                    .contains("failed")
            {
                return Err(gateway());
            }
            let cookie = res
                .headers()
                .get_all("set-cookie")
                .iter()
                .filter_map(|h| {
                    let pair = h.to_str().ok()?.split(';').next()?;
                    let (k, v) = pair.split_once('=')?;
                    (!k.is_empty() && !v.is_empty()).then_some(pair)
                })
                .collect::<Vec<_>>()
                .join("; ");
            if cookie.is_empty() {
                return Err(gateway());
            }
            let mut value = ureq::http::HeaderValue::from_str(&cookie).map_err(|_| gateway())?;
            value.set_sensitive(true);
            self.cookie = Some(value);
        }
        budget
            .charge(false)
            .map_err(|_| unavailable("Space-Track budget unavailable"))?;
        self.query = Some(Instant::now());
        let url = format!(
            "{base}/basicspacedata/query/class/gp/NORAD_CAT_ID/{id}/orderby/NORAD_CAT_ID/limit/1/format/3le"
        );
        let mut res = agent
            .get(url)
            .header("cookie", self.cookie.clone().ok_or_else(gateway)?)
            .call()
            .map_err(|err| {
                if matches!(err, ureq::Error::StatusCode(401 | 403)) {
                    self.cookie = None
                }
                upstream(err, budget)
            })?;
        if !res.status().is_success() {
            self.cookie = None;
            return Err(gateway());
        }
        let body = read(&mut res, budget)?;
        if body.trim_start().starts_with('<') {
            self.cookie = None;
            return Err(gateway());
        }
        parse(id, &body)
    }
}
fn upstream(e: ureq::Error, budget: &Budget) -> Failure {
    if matches!(e, ureq::Error::StatusCode(429)) {
        let _ = budget.charge(true);
    }
    gateway()
}
fn read(res: &mut ureq::http::Response<ureq::Body>, budget: &Budget) -> Api<String> {
    let body = res
        .body_mut()
        .with_config()
        .limit(16384)
        .read_to_string()
        .map_err(|_| gateway())?;
    if body.to_ascii_lowercase().contains("rate limit") {
        budget.charge(true).map_err(|_| gateway())?;
        return Err(gateway());
    }
    Ok(body)
}
pub(super) fn parse(id: u64, raw: &str) -> Api<Record> {
    let lines = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect::<Vec<_>>();
    let (name, a, b) = match lines.as_slice() {
        [] => return Err(missing(id)),
        [a, b] => ("", *a, *b),
        [title, a, b] => (title.strip_prefix("0 ").unwrap_or(title).trim(), *a, *b),
        _ => return Err(gateway()),
    };
    if !a.is_ascii()
        || !b.is_ascii()
        || a.len() != 69
        || b.len() != 69
        || name.chars().any(char::is_control)
    {
        return Err(gateway());
    }
    let mut elements =
        Elements::from_tle(Some(name.into()), a.as_bytes(), b.as_bytes()).map_err(|_| gateway())?;
    if elements.norad_id != id {
        return Err(gateway());
    }
    elements.international_designator = Some(a[9..17].trim().to_owned());
    Ok(Record {
        elements,
        lines: Some([a.into(), b.into()]),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    const SAMPLE: &str = "0 VANGUARD 1\r\n1 00005U 58002B   00179.78495062  .00000023  00000-0  28098-4 0  4753\r\n2 00005  34.2682 348.7242 1859667 331.7664  19.3264 10.82419157413667\r\n";
    #[test]
    fn check_identity_and_checksum() {
        assert!(matches!(parse(6, SAMPLE), Err(Failure(502, ..))));
        assert!(matches!(parse(5, ""), Err(Failure(404, ..))));
        assert!(matches!(
            parse(5, &SAMPLE.replace("4753", "4750")),
            Err(Failure(502, ..))
        ));
    }
    #[test]
    fn preferred_local_epoch_and_raw_lines() {
        let db = Connection::open_in_memory().unwrap();
        let mut sample = SAMPLE.lines();
        sample.next();
        db.execute_batch("CREATE TABLE space_track_gp(norad_id INTEGER PRIMARY KEY,name TEXT,line1 TEXT,line2 TEXT)").unwrap();
        db.execute(
            "INSERT INTO space_track_gp VALUES(5,'TEST',?,?)",
            [sample.next().unwrap(), sample.next().unwrap()],
        )
        .unwrap();
        let local = |args: &str| {
            let uri = format!("/api/v1/tle?norad_id=5{args}").parse().unwrap();
            Lookup::parse(&db, &uri)
                .unwrap()
                .local
                .unwrap()
                .lines
                .is_some()
        };
        assert!(local(""));
        db.execute_batch(include_str!("../../public.sql")).unwrap();
        db.execute_batch("INSERT INTO ct_gp VALUES(5,'CT','ABC','1999-01-01T00:00:00Z',15,0.001,52,45,30,1,0,'U',1,2,0,0,0)").unwrap();
        assert!(local(""));
        assert!(!local("&source=celestrak"));
        db.execute("UPDATE ct_gp SET epoch='2026-12-22T00:00:00Z'", [])
            .unwrap();
        assert!(!local(""));
        assert!(local("&source=space-track"));
        assert!(local("&format=3le"));
    }
    #[test]
    fn session_reuse_and_limits() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mock = std::thread::spawn(move || {
            for i in 0..3 {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut input = BufReader::new(&mut socket);
                let headers = input
                    .by_ref()
                    .lines()
                    .map(|l| l.unwrap().to_lowercase())
                    .take_while(|l| !l.is_empty())
                    .collect::<Vec<_>>();
                let (extra, body) = if i == 0 {
                    assert!(headers[0].starts_with("post /ajaxauth/login "));
                    let length = headers
                        .iter()
                        .find_map(|s| s.strip_prefix("content-length: "))
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    let mut bytes = vec![0; length];
                    input.read_exact(&mut bytes).unwrap();
                    assert_eq!(bytes, b"identity=test&password=a%26b");
                    ("Set-Cookie: session=example; Secure; HttpOnly\r\n", "{}")
                } else {
                    assert!(
                        headers[0]
                            .contains("/norad_cat_id/5/orderby/norad_cat_id/limit/1/format/3le")
                    );
                    assert!(headers.iter().any(|s| s == "cookie: session=example"));
                    ("", SAMPLE)
                };
                write!(socket,"HTTP/1.1 200 OK\r\nConnection: close\r\n{extra}Content-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .new_agent();
        let budget = Budget {
            dir: std::env::temp_dir()
                .join(store::uuid(&Connection::open_in_memory().unwrap()).unwrap()),
            hourly: 3,
            daily: 4,
        };
        let mut session = Session::default();
        for _ in 0..2 {
            let record = session
                .fetch(&agent, &url, &budget, 5, "test", "a&b")
                .unwrap();
            assert_eq!(
                record.elements.international_designator.as_deref(),
                Some("58002B")
            );
            assert_eq!(record.elements.object_name.as_deref(), Some("VANGUARD 1"));
            assert!(matches!(
                session.fetch(&agent, &url, &budget, 5, "test", "a&b"),
                Err(Failure(503, ..))
            ));
            session.query = None;
        }
        mock.join().unwrap();
        assert!(budget.charge(false).is_err());
        std::fs::remove_dir_all(budget.dir).unwrap();
    }
}
