use crate::Result;
use flate2::read::{MultiGzDecoder, ZlibDecoder};
use std::{io::Read, time::Duration};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

const LIMIT: u64 = 4 * 1024 * 1024;

// Only fixed labels may reach the ledger. Never expose upstream text, URLs or cookies.
pub(crate) fn failure(error: &(dyn std::error::Error + 'static)) -> &'static str {
    if let Some(e) = error.downcast_ref::<ureq::Error>() {
        return match e {
            ureq::Error::StatusCode(401 | 403) => "authorization_failed",
            ureq::Error::StatusCode(429) => "rate_limited",
            ureq::Error::StatusCode(300..=399) => "redirect_rejected",
            ureq::Error::StatusCode(404) => "endpoint_not_found",
            ureq::Error::StatusCode(500..=599) => "upstream_error",
            ureq::Error::StatusCode(_) => "http_error",
            ureq::Error::Timeout(_) => "timeout",
            _ => "transport_failed",
        };
    }
    if let Some(e) = error.downcast_ref::<rusqlite::Error>() {
        return match e.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DiskFull) => "storage_full",
            _ => "storage_failed",
        };
    }
    if let Some(e) = error.downcast_ref::<std::io::Error>() {
        return match e.kind() {
            std::io::ErrorKind::TimedOut => "timeout",
            std::io::ErrorKind::InvalidData => "invalid_response",
            _ => "transport_failed",
        };
    }
    match error.to_string().as_str() {
        "budget exhausted" => "budget_exhausted",
        "rate limited" => "rate_limited",
        "login rejected" | "unauthorized" | "login cooldown" => "authorization_failed",
        "response exceeds limit" => "response_too_large",
        "snapshot rejected" => "snapshot_rejected",
        _ => "invalid_response",
    }
}

#[test]
fn reports_sqlite_capacity_without_leaking_diagnostics() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE sample(payload); PRAGMA max_page_count=2;")
        .unwrap();
    let e = db
        .execute("INSERT INTO sample VALUES(zeroblob(1000000))", [])
        .unwrap_err();
    assert_eq!(failure(&e), "storage_full");
    let e = db
        .execute("INSERT INTO private_table VALUES(1)", [])
        .unwrap_err();
    assert_eq!(failure(&e), "storage_failed");
}

#[derive(Default, Clone, Debug)]
pub struct Validators {
    pub etag: Option<String>,
    pub modified: Option<String>,
}

pub struct Response<T = String> {
    pub body: Option<T>,
    pub bytes: i64,
    pub validators: Validators,
}

pub struct Client(Agent);
impl Client {
    pub fn new() -> Self {
        Self::with_timeout(Duration::from_secs(60))
    }
    pub fn with_timeout(timeout: Duration) -> Self {
        Self::bounded(timeout, None)
    }
    pub fn bounded(timeout: Duration, per_read: Option<Duration>) -> Self {
        Self::configured(timeout, per_read, None)
    }
    pub(crate) fn manifest_node(proxy: ureq::Proxy) -> Self {
        Self::configured(
            Duration::from_secs(75),
            Some(Duration::from_secs(20)),
            Some(proxy),
        )
    }
    fn configured(
        timeout: Duration,
        per_read: Option<Duration>,
        proxy: Option<ureq::Proxy>,
    ) -> Self {
        #[cfg(test)]
        assert!(
            std::env::var_os("SS_B1_OFFLINE").is_none(),
            "B1 attempted HTTP transport"
        );
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let mut config = Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(timeout))
            .timeout_per_read(per_read)
            .timeout_connect(per_read)
            .timeout_recv_response(per_read)
            .max_redirects(0)
            .user_agent(concat!("SpaceSafety/", env!("CARGO_PKG_VERSION")));
        if let Some(node) = proxy {
            config = config.proxy(Some(node));
        }
        Self(Agent::new_with_config(config.build()))
    }

    pub(crate) fn agent(&self) -> &Agent {
        &self.0
    }
    pub fn fetch(&self, url: &str, previous: &Validators) -> Result<Response> {
        self.stream(url, previous, LIMIT, |reader| {
            let mut body = String::new();
            reader.read_to_string(&mut body)?;
            Ok(body)
        })
    }
    pub fn stream<T>(
        &self,
        url: &str,
        previous: &Validators,
        limit: u64,
        consume: impl FnOnce(&mut dyn Read) -> Result<T>,
    ) -> Result<Response<T>> {
        let mut req = self.0.get(url).header("Accept-Encoding", "gzip, deflate");
        if let Some(tag) = &previous.etag {
            req = req.header("If-None-Match", tag)
        }
        if let Some(time) = &previous.modified {
            req = req.header("If-Modified-Since", time)
        }
        Self::consume(req.call()?, previous, limit, consume)
    }
    pub(crate) fn keeptrack(&self, path: &'static str, key: &str) -> Result<Response<Vec<u8>>> {
        let url = format!("https://api.keeptrack.space/v4/{path}");
        self.authorized_json(&url, key)
    }
    fn authorized_json(&self, url: &str, key: &str) -> Result<Response<Vec<u8>>> {
        self.authorized_stream(url, key, 8 * 1024 * 1024, |reader| {
            let mut bytes = vec![];
            reader.read_to_end(&mut bytes)?;
            Ok(bytes)
        })
    }
    pub(crate) fn keeptrack_object(&self, id: u32, key: &str) -> Result<Response<Vec<u8>>> {
        self.authorized_json(&format!("https://api.keeptrack.space/v4/sat/{id}"), key)
    }
    pub(crate) fn keeptrack_catalogue<T>(
        &self,
        key: &str,
        consume: impl FnOnce(&mut dyn Read) -> Result<T>,
    ) -> Result<Response<T>> {
        self.authorized_stream(
            "https://api.keeptrack.space/v4/sats",
            key,
            64 * 1024 * 1024,
            consume,
        )
    }
    fn authorized_stream<T>(
        &self,
        url: &str,
        key: &str,
        limit: u64,
        consume: impl FnOnce(&mut dyn Read) -> Result<T>,
    ) -> Result<Response<T>> {
        let mut token = ureq::http::HeaderValue::from_str(key)?;
        token.set_sensitive(true);
        let response = self
            .0
            .get(url)
            .header("X-API-Key", token)
            .header("Accept", "application/json")
            .header("Accept-Encoding", "gzip, deflate")
            .call()?;
        Self::consume(response, &Validators::default(), limit, consume)
    }
    pub(crate) fn discos(
        &self,
        resource: &'static str,
        page: u32,
        key: &str,
    ) -> Result<crate::discos::Reply> {
        let order = if resource == "objects" {
            "&sort=id"
        } else {
            ""
        };
        let url = format!(
            "https://discosweb.esoc.esa.int/api/{resource}?page%5Bsize%5D=100&page%5Bnumber%5D={page}{order}"
        );
        self.discos_request(&url, key)
    }
    fn discos_request(&self, url: &str, key: &str) -> Result<crate::discos::Reply> {
        use crate::discos::Reply;
        let mut auth = ureq::http::HeaderValue::from_str(&format!("Bearer {key}"))?;
        auth.set_sensitive(true);
        let response = self
            .0
            .get(url)
            .config()
            .http_status_as_error(false)
            .build()
            .header("Authorization", auth)
            .header("discosweb-api-version", "2")
            .header("Accept", "application/vnd.api+json")
            .header("Accept-Encoding", "gzip, deflate")
            .call()?;
        match response.status().as_u16() {
            401 | 403 => Ok(Reply::Denied),
            429 => {
                let after = response
                    .headers()
                    .get("retry-after")
                    .and_then(|h| h.to_str().ok());
                Ok(Reply::Limited(crate::discos::retry_ms(after)))
            }
            200 => {
                let page = Self::consume(response, &Validators::default(), LIMIT, |reader| {
                    let mut bytes = vec![];
                    reader.read_to_end(&mut bytes)?;
                    Ok(bytes)
                })?;
                Ok(Reply::Page(page.body.ok_or("missing page")?, page.bytes))
            }
            _ => Err("DISCOS request failed".into()),
        }
    }
    pub(crate) fn consume<T>(
        mut response: ureq::http::Response<ureq::Body>,
        previous: &Validators,
        limit: u64,
        consume: impl FnOnce(&mut dyn Read) -> Result<T>,
    ) -> Result<Response<T>> {
        let header = |key: &str| {
            response
                .headers()
                .get(key)
                .and_then(|s| s.to_str().ok())
                .map(String::from)
        };
        let mut validators = Validators {
            etag: header("etag"),
            modified: header("last-modified"),
        };
        match response.status().as_u16() {
            304 if previous.etag.is_some() || previous.modified.is_some() => {
                validators.etag = validators.etag.or_else(|| previous.etag.clone());
                validators.modified = validators.modified.or_else(|| previous.modified.clone());
                Ok(Response {
                    body: None,
                    bytes: 0,
                    validators,
                })
            }
            200 => {
                let encoding = header("content-encoding")
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let mut wire = response.body_mut().as_reader().take(limit + 1);
                let data = match encoding.trim() {
                    "" | "identity" => decode(&mut wire, limit, consume)?,
                    "gzip" => decode(MultiGzDecoder::new(&mut wire), limit, consume)?,
                    "deflate" => decode(ZlibDecoder::new(&mut wire), limit, consume)?,
                    _ => return Err("unsupported content encoding".into()),
                };
                if wire.limit() == 0 {
                    return Err("response exceeds limit".into());
                }
                if wire.read(&mut [0])? != 0 {
                    return Err("excess wire bytes".into());
                }
                let bytes = i64::try_from(limit + 1 - wire.limit())?;
                Ok(Response {
                    body: Some(data),
                    bytes,
                    validators,
                })
            }
            status => Err(ureq::Error::StatusCode(status).into()),
        }
    }
}

fn decode<T>(
    input: impl Read,
    limit: u64,
    consume: impl FnOnce(&mut dyn Read) -> Result<T>,
) -> Result<T> {
    let mut reader = input.take(limit + 1);
    let value = consume(&mut reader);
    if reader.limit() == 0 {
        return Err("response exceeds limit".into());
    }
    let value = value?;
    if reader.read(&mut [0])? != 0 {
        return Err("response truncated or over configured limit".into());
    }
    if reader.limit() == limit + 1 {
        return Err("empty response".into());
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };
    #[test]
    fn failure_labels_are_bounded_and_private() {
        for (status, expected) in [
            (301, "redirect_rejected"),
            (403, "authorization_failed"),
            (404, "endpoint_not_found"),
            (429, "rate_limited"),
            (503, "upstream_error"),
            (418, "http_error"),
        ] {
            assert_eq!(failure(&ureq::Error::StatusCode(status)), expected);
        }
        let error: Box<dyn std::error::Error> = "private body with token and rate limited".into();
        assert_eq!(failure(error.as_ref()), "invalid_response");
        let e = decode(&b"abc"[..], 2, |r| {
            r.read_to_end(&mut Vec::new())?;
            Err::<(), _>("bad JSON".into())
        })
        .unwrap_err();
        assert_eq!(failure(e.as_ref()), "response_too_large");
        assert_eq!(
            failure(&std::io::Error::from(std::io::ErrorKind::TimedOut)),
            "timeout"
        );
    }
    #[test]
    fn distinguish_progress_stall_and_deadline() -> Result<()> {
        for (total, idle, pause, expected) in [
            (4000, 500, 150, "abcdef"),
            (4000, 150, 600, "timeout: per read"),
            (250, 1500, 600, "timeout: global"),
        ] {
            let server = TcpListener::bind("127.0.0.1:0")?;
            let url = format!("http://{}/file", server.local_addr()?);
            // A global deadline can expire before connect on a busy host.
            // Fail the fixture instead of blocking forever in sender.join().
            server.set_nonblocking(true)?;
            let sender = std::thread::spawn(move || {
                let started = std::time::Instant::now();
                let mut socket = loop {
                    match server.accept() {
                        Ok((s, _)) => break s,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(started.elapsed() < Duration::from_secs(6), "no connection");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => panic!("fixture accept failed: {e}"),
                    }
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                for line in BufReader::new(&socket).lines() {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\na"
                )
                .unwrap();
                for byte in b"bcdef" {
                    std::thread::sleep(Duration::from_millis(pause));
                    if socket.write_all(&[*byte]).is_err() || pause == 600 {
                        break;
                    }
                }
            });
            let response = Client::bounded(
                Duration::from_millis(total),
                Some(Duration::from_millis(idle)),
            )
            .fetch(&url, &Validators::default());
            let actual = match response {
                Ok(r) => r.body.unwrap(),
                Err(e) => e.to_string(),
            };
            sender.join().unwrap();
            assert_eq!(actual, expected);
        }
        Ok(())
    }
    #[test]
    fn keeptrack_key_stays_in_header_and_redirect_is_rejected() -> Result<()> {
        let server = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/v4/reentries", server.local_addr()?);
        let target = url.clone();
        let thread = std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            let mut lines = BufReader::new(&socket).lines().map(|l| l.unwrap());
            assert_eq!(lines.next().unwrap(), "GET /v4/reentries HTTP/1.1");
            let headers = lines.take_while(|l| !l.is_empty()).collect::<Vec<_>>();
            assert!(
                headers
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case("x-api-key: test-token"))
            );
            write!(socket,"HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            server.set_nonblocking(true).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            assert!(server.accept().is_err());
        });
        assert!(
            Client::with_timeout(Duration::from_secs(3))
                .authorized_json(&url, "test-token")
                .is_err()
        );
        thread.join().unwrap();
        Ok(())
    }
    #[test]
    fn discos_version_bearer_and_retry_after() -> Result<()> {
        use crate::discos::Reply;
        let server = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/api/objects", server.local_addr()?);
        let handler = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let lines = BufReader::new(&stream)
                .lines()
                .map(|line| line.unwrap().to_ascii_lowercase())
                .take_while(|s| !s.is_empty())
                .collect::<Vec<_>>();
            assert_eq!(lines[0], "get /api/objects http/1.1");
            for header in [
                "discosweb-api-version: 2",
                "authorization: bearer fake-token",
                "accept: application/vnd.api+json",
            ] {
                assert!(lines.iter().any(|line| line == header))
            }
            stream.write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 135\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let result =
            Client::with_timeout(Duration::from_secs(5)).discos_request(&url, "fake-token")?;
        handler.join().unwrap();
        assert!(matches!(result, Reply::Limited(135000)));
        Ok(())
    }
    #[test]
    fn gzip_and_conditional_request() -> Result<()> {
        let server = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/sw", server.local_addr()?);
        let handle = std::thread::spawn(move || {
            let mut zipped =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            zipped.write_all(b"DATE,OBS").unwrap();
            let bytes = zipped.finish().unwrap();
            for i in 0..2 {
                let (mut stream, _) = server.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let headers = BufReader::new(&stream)
                    .lines()
                    .map(|line| line.unwrap().to_ascii_lowercase())
                    .take_while(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(headers.contains("accept-encoding: gzip, deflate"));
                if i == 0 {
                    write!(stream,"HTTP/1.1 200 OK\r\nConnection: close\r\nETag: \"a\"\r\nLast-Modified: Mon, 21 Dec 2026 00:00:00 GMT\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",bytes.len()).unwrap();
                    stream.write_all(&bytes).unwrap()
                } else {
                    assert!(headers.contains("if-none-match: \"a\""));
                    assert!(headers.contains("if-modified-since: mon, 21 dec 2026 00:00:00 gmt"));
                    stream
                        .write_all(b"HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n")
                        .unwrap()
                }
            }
            bytes.len()
        });
        let client = Client::new();
        let a = client.fetch(&url, &Validators::default())?;
        assert_eq!(a.body.as_deref(), Some("DATE,OBS"));
        let b = client.fetch(&url, &a.validators)?;
        assert!(b.body.is_none());
        assert_eq!(b.bytes, 0);
        assert_eq!(b.validators.etag, a.validators.etag);
        assert_eq!(a.bytes as usize, handle.join().unwrap());
        Ok(())
    }
    #[test]
    fn oversize_input_is_rejected() {
        assert!(
            decode(std::io::repeat(0), LIMIT, |r| Ok(std::io::copy(
                r,
                &mut std::io::sink()
            )?))
            .is_err()
        );
    }
}
