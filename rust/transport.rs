use crate::Result;
use flate2::read::{MultiGzDecoder, ZlibDecoder};
use std::{io::Read, time::Duration};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

const LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Default, Clone, Debug)]
pub struct Validators {
    pub etag: Option<String>,
    pub modified: Option<String>,
}

pub struct Response {
    pub body: Option<String>,
    pub bytes: i64,
    pub validators: Validators,
}

pub struct Client(Agent);
impl Client {
    pub fn new() -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let config = Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(Duration::from_secs(60)))
            .max_redirects(0)
            .user_agent(concat!("SpaceSafety/", env!("CARGO_PKG_VERSION")))
            .build();
        Self(Agent::new_with_config(config))
    }

    pub fn fetch(&self, url: &str, previous: &Validators) -> Result<Response> {
        let mut req = self.0.get(url).header("Accept-Encoding", "gzip, deflate");
        if let Some(tag) = &previous.etag {
            req = req.header("If-None-Match", tag)
        }
        if let Some(time) = &previous.modified {
            req = req.header("If-Modified-Since", time)
        }
        let mut response = req.call()?;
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
                let wire = limited(response.body_mut().as_reader())?;
                let bytes = i64::try_from(wire.len())?;
                let data = match encoding.trim() {
                    "" | "identity" => wire,
                    "gzip" => limited(MultiGzDecoder::new(&wire[..]))?,
                    "deflate" => limited(ZlibDecoder::new(&wire[..]))?,
                    _ => return Err("unsupported content encoding".into()),
                };
                if data.is_empty() {
                    return Err("empty response".into());
                }
                Ok(Response {
                    body: Some(String::from_utf8(data)?),
                    bytes,
                    validators,
                })
            }
            status => Err(format!("unexpected HTTP status {status}").into()),
        }
    }
}

fn limited(reader: impl Read) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    reader.take(LIMIT + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > LIMIT {
        return Err("environment response exceeds 4 MiB".into());
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };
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
        assert!(limited(std::io::repeat(0)).is_err());
    }
}
