#![cfg(feature = "http")]
#[path = "https/catalogue.rs"]
mod catalogue;
#[cfg(feature = "worker")]
#[path = "https/contracts.rs"]
mod contracts;
#[path = "https/directory.rs"]
mod directory;
#[path = "https/export.rs"]
mod export;
#[path = "https/models.rs"]
mod models;
#[cfg(feature = "worker")]
#[path = "https/pipeline.rs"]
mod pipeline;
#[path = "../src/screening_schema.rs"]
mod schema;
#[path = "https/tle.rs"]
mod tle;
#[path = "https/worker_batch.rs"]
mod worker_batch;
#[path = "https/workspace.rs"]
mod workspace;

use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};
use tokio_rustls::rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};

struct Server(Child, SocketAddr);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn start(db: &Path, pki: &Path, write: bool, rate: u32) -> Server {
    configured(db, pki, write, rate, None)
}
fn configured(db: &Path, pki: &Path, write: bool, rate: u32, pin: Option<&str>) -> Server {
    launch(db, pki, write, rate, pin, None)
}
fn launch(
    db: &Path,
    pki: &Path,
    write: bool,
    rate: u32,
    pin: Option<&str>,
    worker: Option<&str>,
) -> Server {
    launch_with(db, pki, write, rate, pin, worker, |_| {})
}
fn launch_with(
    db: &Path,
    pki: &Path,
    write: bool,
    rate: u32,
    pin: Option<&str>,
    worker: Option<&str>,
    configure: impl FnOnce(&mut Command),
) -> Server {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_spacesafety"));
    cmd.env_remove("SPACE_SAFETY_WIDE_DB");
    configure(&mut cmd);
    cmd.env_remove("SPACE_SAFETY_SPACETRACK_USER")
        .env_remove("SPACE_SAFETY_SPACETRACK_PASS");
    cmd.env_remove("SPACE_SAFETY_WORKER_TOKEN")
        .env_remove("SPACE_SAFETY_WORKER_FINGERPRINT");
    if let Some(worker) = worker {
        cmd.env("SPACE_SAFETY_WORKER_TOKEN", "test-secret")
            .env("SPACE_SAFETY_WORKER_FINGERPRINT", worker);
    }
    cmd.arg("serve-api")
        .env("SPACE_SAFETY_DB", db)
        .env("SPACE_SAFETY_HTTP_BIND", "127.0.0.1:0")
        .env("SPACE_SAFETY_HTTP_CA", pki.join("ca.crt"))
        .env("SPACE_SAFETY_HTTP_CERT", pki.join("server.crt"))
        .env("SPACE_SAFETY_HTTP_KEY", pki.join("server.key"))
        .env("SPACE_SAFETY_RATE_LIMIT_PER_MINUTE", rate.to_string())
        .env("SPACE_SAFETY_DEMO", "1")
        .env("SPACE_SAFETY_ALLOW_X_OPERATOR", "1")
        .stderr(Stdio::piped());
    cmd.env_remove("SPACE_SAFETY_ADMIN")
        .env_remove("SPACE_SAFETY_ADMIN_FINGERPRINT");
    if let Some(fp) = pin {
        cmd.env("SPACE_SAFETY_ADMIN", "1")
            .env("SPACE_SAFETY_ADMIN_FINGERPRINT", fp);
    }
    if write {
        cmd.arg("--write");
    }
    let mut child = cmd.spawn().unwrap();
    let mut line = String::new();
    BufReader::new(child.stderr.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let addr = line
        .trim()
        .strip_prefix("SpaceSafety HTTPS listening on ")
        .unwrap_or_else(|| panic!("{line}"))
        .parse()
        .unwrap();
    Server(child, addr)
}
fn connect(
    server: &Server,
    pki: &Path,
    client: Option<&str>,
) -> StreamOwned<ClientConnection, TcpStream> {
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_file(pki.join("ca.crt")).unwrap())
        .unwrap();
    #[expect(
        deprecated,
        reason = "Use the same ring provider as the server in this interoperability test"
    )]
    let cfg = ClientConfig::builder_with_provider(Arc::new(
        tokio_rustls::rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots);
    let cfg = if let Some(name) = client {
        cfg.with_client_auth_cert(
            vec![CertificateDer::from_pem_file(pki.join(format!("{name}.crt"))).unwrap()],
            PrivateKeyDer::from_pem_file(pki.join(format!("{name}.key"))).unwrap(),
        )
        .unwrap()
    } else {
        cfg.with_no_client_auth()
    };
    let conn = ClientConnection::new(Arc::new(cfg), server.1.ip().into()).unwrap();
    let socket = TcpStream::connect_timeout(&server.1, Duration::from_secs(4)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    StreamOwned::new(conn, socket)
}

fn request(
    s: &Server,
    pki: &Path,
    cert: bool,
    path: &str,
    body: Option<&str>,
    code: u16,
) -> (String, String) {
    let method = if body.is_some() { "POST" } else { "GET" };
    let (actual, h, t) = exchange(s, pki, cert, path, method, body.unwrap_or_default());
    assert_eq!(actual, code, "{h} {t}");
    (h, t)
}
fn exchange(
    s: &Server,
    pki: &Path,
    cert: bool,
    path: &str,
    method: &str,
    body: &str,
) -> (u16, String, String) {
    send(s, pki, cert, path, method, body, "")
}
fn send(
    s: &Server,
    pki: &Path,
    cert: bool,
    path: &str,
    method: &str,
    body: &str,
    extra: &str,
) -> (u16, String, String) {
    let mut tls = connect(s, pki, cert.then_some("client"));
    let url = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/api/v1/{path}")
    };
    write!(tls,"{method} {url} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nX-Space-Safety-Operator: other\r\nX-Client-Cert: bogus\r\n{extra}Content-Length: {}\r\n\r\n{body}",body.len()).unwrap();
    tls.flush().unwrap();
    let mut response = String::new();
    tls.read_to_string(&mut response).unwrap();
    let (headers, text) = response.split_once("\r\n\r\n").unwrap();
    let code: u16 = headers
        .split_ascii_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let id = headers
        .lines()
        .find_map(|l| l.strip_prefix("x-correlation-id: "))
        .unwrap();
    assert_eq!(id.len(), 36);
    if code >= 400 {
        let err: Value = serde_json::from_str(text).unwrap();
        assert_eq!(err.as_object().unwrap().len(), 4);
        assert_eq!(err["correlation_id"], id);
        assert!(
            err["metadata"].is_object()
                && err["error_type"].is_string()
                && err["error"].is_string()
        );
    }
    (code, headers.to_owned(), text.to_owned())
}

#[test]
#[ignore = "requires SS_TEST_PKI"]
fn https_authorization_upload_and_visibility() {
    let pki = PathBuf::from(std::env::var_os("SS_TEST_PKI").unwrap());
    let path = std::env::temp_dir().join(format!(
        "ss-http-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::File::create_new(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch("CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT NOT NULL);
      CREATE TABLE credentials(id TEXT PRIMARY KEY,operator_id TEXT NOT NULL,fingerprint TEXT NOT NULL,revoked_at TEXT,last_seen_at TEXT);
      INSERT INTO operators(id,name,created_at,updated_at) VALUES('mine','Mine','t','t'),('other','Other','t','t');
      INSERT INTO objects(id,operator_id,object_name,hard_body_radius,maneuverability,created_at,updated_at)
      VALUES('x','mine','X',1,1,'t','t'),('y','other','Y',1,0,'t','t');
      INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,uploaded_at,created_at,seq)
      VALUES('peer','y','other','definitive','operator_ephemeris','utc','t','t',1),
      ('hidden','y','other','hypothetical','operator_ephemeris','utc','t','t',2),
      ('opt','y','other','definitive','spacex_optical','utc','t','t',3);
      INSERT INTO catalog VALUES('y','operator_ephemeris','peer','t');").unwrap();
    let fp = format!(
        "{:x}",
        Sha256::digest(
            CertificateDer::from_pem_file(pki.join("client.crt"))
                .unwrap()
                .as_ref()
        )
    );
    let s = start(&path, &pki, true, 600);
    let call =
        |path: &str, body: Option<&str>, code: u16| request(&s, &pki, true, path, body, code);
    request(&s, &pki, false, "operator/mine", None, 401);
    let mut invalid = connect(&s, &pki, Some("other"));
    let mut reply = String::new();
    let result = invalid
        .write_all(
            b"GET /api/v1/operator/mine HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        )
        .and_then(|_| invalid.read_to_string(&mut reply));
    assert!(result.is_err() && reply.is_empty());
    call("operator/mine", None, 403);
    db.execute(
        "INSERT INTO credentials VALUES('a','mine',?1,NULL,NULL)",
        [&fp],
    )
    .unwrap();
    db.execute(
        "INSERT INTO credentials VALUES('b','other',?1,NULL,NULL)",
        [&fp],
    )
    .unwrap();
    call("operator/mine", None, 403);
    db.execute_batch("DELETE FROM credentials WHERE id='b'; UPDATE credentials SET revoked_at='t'")
        .unwrap();
    call("object/x", None, 403);
    db.execute_batch("UPDATE credentials SET revoked_at=NULL")
        .unwrap();
    let operator: Value = serde_json::from_str(&call("operator/mine", None, 200).1).unwrap();
    assert_eq!(
        operator,
        json!({"id":"mine","name":"Mine","email":"","phone":"","max_objects":0})
    );
    let object: Value = serde_json::from_str(&call("object/x", None, 200).1).unwrap();
    assert_eq!(object["maneuverability"], true);
    assert_eq!(object["operator_id"], "mine");
    assert!(object["norad_id"].is_null());
    call("trajectory/hidden", None, 403);
    call("trajectory/hidden/metadata", None, 404);
    call("trajectory/opt", None, 403);
    call("trajectory/opt/metadata", None, 200);
    call("trajectory", Some("{"), 400);
    let payload = |obj: &str, raw: &str| {
        json!({"object_id":obj,"file":raw,"upload_type":"hypothetical"}).to_string()
    };
    let denied = call(
        "trajectory",
        Some(&payload("x", "CCSDS_OCM_VERS = 3.0")),
        400,
    );
    assert!(denied.1.contains("OCM storage disabled"));
    let date: String = db
        .query_row("SELECT strftime('%Y/%m/%d','now','+1 day')", [], |r| {
            r.get(0)
        })
        .unwrap();
    let raw: String = (0..6)
        .map(|n| format!("{date} 00:0{n}:00.000 6900 0 0 0 0 7\r\n"))
        .collect();
    call("trajectory", Some(&payload("y", &raw)), 403);
    let mut oversized = connect(&s, &pki, Some("client"));
    oversized.write_all(b"POST /api/v1/trajectory HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: 35651585\r\nExpect: 100-continue\r\n\r\n").unwrap();
    let mut response = String::new();
    oversized.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 413") && response.contains("payload_too_large"));
    let mut slow = connect(&s, &pki, Some("client"));
    let upload = payload("x", &raw);
    write!(slow,"POST /api/v1/trajectory HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\nExpect: 100-continue\r\n\r\n",upload.len()).unwrap();
    let mut ack = [0; 25];
    slow.read_exact(&mut ack).unwrap();
    assert_eq!(&ack, b"HTTP/1.1 100 Continue\r\n\r\n");
    db.execute_batch("UPDATE credentials SET revoked_at='during upload'")
        .unwrap();
    slow.write_all(upload.as_bytes()).unwrap();
    response.clear();
    slow.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 403"));
    db.execute_batch("UPDATE credentials SET revoked_at=NULL")
        .unwrap();
    db.execute_batch("INSERT INTO objects(id,operator_id,object_name,hard_body_radius,maneuverability,created_at,updated_at)
       VALUES('limited','other','Z',1,0,'t','t');
       INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,uploaded_at,created_at,seq,point_count)
       VALUES('gp','limited','other','catalog','tle','tle','t','t',0,1);
       INSERT INTO catalog VALUES('limited','tle','gp','t')").unwrap();
    let automatic=json!({"object_id":"x","file":raw,"upload_type":"candidate","auto_relinquish_pc_threshold":0.001}).to_string();
    assert!(
        call("trajectory", Some(&automatic), 400)
            .1
            .contains("preliminary-only")
    );
    let (headers, text) = call("trajectory", Some(&payload("x", &raw)), 201);
    assert!(headers.contains("x-screening-preliminary-only: 1"));
    db.execute_batch("DELETE FROM catalog WHERE object_id='limited';DELETE FROM trajectories WHERE id='gp';DELETE FROM objects WHERE id='limited'").unwrap();
    let receipt: Value = serde_json::from_str(&text).unwrap();
    let item = format!("trajectory/{}", receipt["id"].as_str().unwrap());
    assert!(
        headers.contains(&format!("location: /api/v1/{item}"))
            && headers.contains("x-screening-jobs-queued: 1")
            && headers.contains("x-validation-warnings: 1")
    );
    let meta: Value =
        serde_json::from_str(&call(&format!("{item}/metadata"), None, 200).1).unwrap();
    assert_eq!(meta["operator_id"], "mine");
    assert_eq!(meta["screened_status"], "not_screened");
    assert_eq!(meta["id"], receipt["id"]);
    assert_eq!(call(&item, None, 200).1, raw);
    assert_eq!(
        call(&format!("{item}?reference_frame=original"), None, 200).1,
        raw
    );
    call("trajectory/hidden?reference_frame=eme2000", None, 403);
    call("trajectory/opt?reference_frame=itrf", None, 403);
    call(&format!("{item}?reference_frame=moon"), None, 400);
    let (headers, eme) = call(&format!("{item}?reference_frame=eme2000"), None, 200);
    assert!(
        headers.contains("x-reference-frame: eme2000")
            && headers.contains("x-trajectory-format: oem")
            && headers.contains(".oem\"")
            && headers.contains("x-screened-status: not_screened")
    );
    assert!(eme.contains("REF_FRAME = EME2000\n") && !eme.contains("COVARIANCE_START"));
    call(&format!("{item}?reference_frame=itrf"), None, 400);
    db.execute_batch(include_str!("../src/environment.sql"))
        .unwrap();
    db.execute_batch("INSERT INTO environment_snapshot VALUES('CelesTrak EOP CSV','test',date('now','+2 days'),'t',2);
        INSERT INTO earth_orientation SELECT julianday(date('now','+1 day'))-2400000.5,0,0,0,0,0,0,0,0,37;
        INSERT INTO earth_orientation SELECT julianday(date('now','+2 days'))-2400000.5,0,0,0,0,0,0,0,0,37;").unwrap();
    let (headers, fixed) = call(&format!("{item}?reference_frame=itrf"), None, 200);
    assert!(headers.contains("x-eop-sha256: test") && headers.contains("x-reference-frame: itrf"));
    assert!(fixed.contains("REF_FRAME = ITRF\n") && fixed != eme);
    assert_eq!(call(&item, None, 200).1, raw);
    assert_eq!(
        db.query_row("SELECT count(*) FROM trajectory_files", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM screening_jobs", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    drop(s);
    db.execute_batch("UPDATE credentials SET last_seen_at=NULL")
        .unwrap();
    let ro = start(&path, &pki, false, 11);
    request(
        &ro,
        &pki,
        true,
        "trajectory",
        Some(&payload("x", &raw)),
        405,
    );
    assert_eq!(request(&ro, &pki, true, &item, None, 200).1, raw);
    assert!(
        request(&ro, &pki, true, &item, None, 503)
            .0
            .contains("retry-after: ")
    );
    assert!(
        db.query_row("SELECT last_seen_at IS NULL FROM credentials", [], |r| r
            .get::<_, bool>(
            0
        ))
        .unwrap()
    );
    drop(ro);
    drop(db);
    std::fs::remove_file(path).unwrap();
}

#[test]
#[ignore = "requires SS_TEST_PKI"]
fn https_lists_and_continuations() {
    let pki = PathBuf::from(std::env::var_os("SS_TEST_PKI").unwrap());
    let path = std::env::temp_dir().join(format!(
        "ss-pages-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::File::create_new(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch("CREATE TABLE credentials(id TEXT PRIMARY KEY,operator_id TEXT NOT NULL,fingerprint TEXT NOT NULL,revoked_at TEXT,last_seen_at TEXT);
        CREATE TABLE pagination_tokens(token TEXT PRIMARY KEY,stream TEXT NOT NULL,cursor INTEGER NOT NULL,page_boundary TEXT,
            filter_hash TEXT NOT NULL,created_at TEXT NOT NULL,last_used_at TEXT NOT NULL);
        INSERT INTO operators(id,name,created_at,updated_at) VALUES('mine','Mine','t','t'),('other','Other','t','t');
        INSERT INTO objects(id,operator_id,object_name,norad_id,hard_body_radius,maneuverability,created_at,updated_at)
            VALUES('y','other','LEO B',2,1,0,'t','t'),('x','mine','LEO A',1,1,1,'t','t');
        WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<1001)
        INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,uploaded_at,created_at,seq)
            SELECT printf('t%04d',i),'x','mine','definitive','operator_ephemeris','utc','2026-01-02','t',i FROM n;
        INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,uploaded_at,created_at,seq)
            VALUES('private','y','other','hypothetical','operator_ephemeris','utc','2026-01-01','t',1002),
            ('optical','y','other','definitive','spacex_optical','utc','2026-01-01','t',1003);
        INSERT INTO cdms(id,created_at,trajectory1_id,trajectory1_source,object1_id,object1_name,operator1_id,operator1_name,
            trajectory2_id,trajectory2_source,object2_id,object2_name,operator2_id,operator2_name,probability_of_collision,tca_gps_nanos,file_json,is_hypothetical,seq)
            VALUES ('a','2026-01-01','t0001','operator_ephemeris','x','X','mine','A','optical','spacex_optical','y','Y','other','B',NULL,'1451234567890000000','{}',0,1),
            ('b','2026-01-01','t0001','operator_ephemeris','x','X','mine','A','optical','spacex_optical','y','Y','other','B',0.001,'1451234567890000001','{}',0,2),
            ('c','2026-01-01','private','operator_ephemeris','y','Y','other','B','t0001','operator_ephemeris','x','X','mine','A',1,'1451234567890000002','{}',1,3);
        INSERT INTO pagination_tokens VALUES('legacy','trajectories',1000,NULL,'','t',strftime('%Y-%m-%dT%H:%M:%fZ','now'));").unwrap();
    let fp = format!(
        "{:x}",
        Sha256::digest(
            CertificateDer::from_pem_file(pki.join("client.crt"))
                .unwrap()
                .as_ref()
        )
    );
    db.execute(
        "INSERT INTO credentials VALUES('key','mine',?1,NULL,NULL)",
        [fp],
    )
    .unwrap();
    let get = |s: &Server, url: &str, code: u16| -> Value {
        serde_json::from_str(&request(s, &pki, true, url, None, code).1).unwrap()
    };
    let s = start(&path, &pki, true, 600);
    assert_eq!(get(&s, "operator", 200)[0]["name"], "Mine");
    assert_eq!(
        get(
            &s,
            "object?object_name=leo+A&norad_id=1&operator_id=mine",
            200
        )[0]["id"],
        "x"
    );
    assert_eq!(get(&s, "object?limit=1&offset=1", 200)[0]["id"], "y");
    get(&s, "object?limit=50001", 400);
    get(&s, "object?offset=-1", 400);
    assert_eq!(
        get(&s, "trajectory?token=legacy", 200)["result"][0]["id"],
        "t1001"
    );
    let page = get(&s, "trajectory", 200);
    assert_eq!(page["result"].as_array().unwrap().len(), 1000);
    assert_eq!(page["result"][0]["id"], "t0001");
    assert_eq!(page["result"][999]["id"], "t1000");
    let token = page["token"].as_str().unwrap();
    get(
        &s,
        &format!("trajectory?operator_id=mine&token={token}"),
        400,
    );
    get(&s, &format!("/api/v2/cdm?object1_id=x&token={token}"), 400);
    db.execute_batch("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,uploaded_at,created_at,seq)
        VALUES('late','x','mine','definitive','operator_ephemeris','utc','2025-12-31','t',1004)").unwrap();
    drop(s);
    let s = start(&path, &pki, true, 600);
    let second = get(&s, &format!("trajectory?token={token}"), 200);
    assert_eq!(second["result"].as_array().unwrap().len(), 1);
    assert_eq!(second["result"][0]["id"], "t1001");
    let next = get(
        &s,
        &format!("trajectory?token={}", second["token"].as_str().unwrap()),
        200,
    );
    assert_eq!(next["result"][0]["id"], "late");
    let empty = format!("trajectory?token={}", next["token"].as_str().unwrap());
    for _ in 0..2 {
        let poll = get(&s, &empty, 200);
        assert_eq!(poll["result"], json!([]));
        assert!(poll["token"].is_string());
    }
    assert_eq!(
        get(&s, "trajectory?state_source=spacex_optical", 200)["result"][0]["id"],
        "optical"
    );
    assert_eq!(
        get(&s, "trajectory?upload_type=hypothetical", 200)["result"],
        json!([])
    );
    get(&s, "/api/v2/cdm", 400);
    get(&s, "/api/v2/cdm?operator1_id=mine&pc_min=NaN", 400);
    get(&s, "/api/v2/cdm?operator1_id=mine&only_active=1", 400);
    let cdms = get(&s, "/api/v2/cdms?operator1_id=other&operator2_id=mine", 200);
    assert_eq!(cdms["result"].as_array().unwrap().len(), 2);
    assert!(cdms["result"][0]["probability_of_collision"].is_null());
    assert!(cdms["result"][0].get("file").is_none());
    assert_eq!(
        get(
            &s,
            &format!(
                "/api/v2/cdm?operator2_id=mine&operator1_id=other&token={}",
                cdms["token"].as_str().unwrap()
            ),
            200
        )["result"],
        json!([])
    );
    let exact = get(
        &s,
        "/api/v2/cdm?object1_id=y&object2_id=x&tca_min=1451234567890000001&include_cdm_file=true",
        200,
    );
    assert_eq!(exact["result"].as_array().unwrap().len(), 1);
    assert_eq!(exact["result"][0]["file"], "{}");
    assert_eq!(exact["result"][0]["tca_gps_nanos"], "1451234567890000001");
    assert_eq!(
        get(&s, "/api/v2/trajectory/t0001/cdms", 200)["result"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    get(&s, "/api/v2/trajectory/private/cdms", 404);
    db.execute_batch("UPDATE credentials SET operator_id='other'")
        .unwrap();
    get(&s, &empty, 400);
    assert_eq!(
        get(&s, "/api/v2/trajectory/private/cdms", 200)["result"][0]["id"],
        "c"
    );
    db.execute_batch("UPDATE credentials SET operator_id='mine'; UPDATE pagination_tokens SET last_used_at='2000-01-01T00:00:00Z'").unwrap();
    assert_eq!(get(&s, &empty, 400)["error_type"], "pagination_too_old");
    drop(s);
    let count = || {
        db.query_row("SELECT count(*) FROM pagination_tokens", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    let before = count();
    let ro = start(&path, &pki, false, 600);
    let p = get(&ro, "trajectory?state_source=spacex_optical", 200);
    let url = format!(
        "trajectory?state_source=spacex_optical&token={}",
        p["token"].as_str().unwrap()
    );
    assert_eq!(get(&ro, &url, 200)["result"], json!([]));
    drop(ro);
    let ro = start(&path, &pki, false, 600);
    assert_eq!(get(&ro, &url, 400)["error_type"], "pagination_too_old");
    assert_eq!(before, count());
    verify_conjunctions(&db, &ro, &pki);
    assert_eq!(before, count());
    drop(ro);
    drop(db);
    std::fs::remove_file(path).unwrap();
}

fn verify_conjunctions(db: &Connection, s: &Server, pki: &Path) {
    let get = |url: &str, code: u16| -> Value {
        serde_json::from_str(&request(s, pki, true, url, None, code).1).unwrap()
    };
    db.execute_batch("INSERT INTO events(id,object1_id,object1_name,object1_maneuverable,operator1_id,operator1_name,
        object2_id,object2_name,object2_maneuverable,operator2_id,operator2_name,creation_time,updated_time)
        VALUES('e','x','X',1,'mine','A','y','Y',0,'other','B','t','u'),
        ('hidden','z','Z',1,'other','B','y','Y',0,'other','B','t','u');
        UPDATE cdms SET event_id='e',is_active=(id!='a');
        CREATE TABLE space_track_cdm_public(cdm_id TEXT PRIMARY KEY,created TEXT,tca TEXT,pc REAL,min_range_km REAL,
        sat1_norad INTEGER,sat1_name TEXT,sat1_object_type TEXT,sat2_norad INTEGER,sat2_name TEXT,sat2_object_type TEXT);
        INSERT INTO space_track_cdm_public VALUES
        ('1','a','2099-01-01T00:00:00Z',0.01,2,1,'A','P',2,'B','D'),
        ('2','b','2099-01-01T00:00:50Z',0.02,2,1,'A','P',2,'B','D'),
        ('3','c','2099-01-01T00:01:40Z',NULL,1,2,'B','D',1,'A','P'),
        ('4','d','2099-01-01T00:03:00Z',0,3,1,'A','P',2,'B','D');").unwrap();
    workspace::verify(db, s, pki);
    let feed = get("cdm?source=public", 200);
    assert_eq!(feed["token"], Value::Null);
    let rows = feed["result"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["probability_of_collision"], 0.);
    assert_eq!(rows[1]["probability_of_collision"], Value::Null);
    assert_eq!(rows[1]["id"], "3");
    assert_eq!(
        rows[1]["object1"],
        json!({"name":"A","norad_id":1,"type":"P"})
    );
    assert_eq!(rows[1]["message_count"], 3);
    assert_eq!(rows[1]["is_active"], true);
    get("cdm?source=private", 400);
    let events = get("event", 200);
    assert_eq!(events["result"].as_array().unwrap().len(), 1);
    let token = events["token"].as_str().unwrap();
    assert_eq!(
        get(&format!("event?token={token}"), 200)["result"],
        json!([])
    );
    get(&format!("cdm?token={token}"), 400);
    get("event/unknown/cdms", 404);
    get("/api/v2/event/unknown", 404);
    get("cdm/c", 404);
    get("cdm/c/metadata", 404);
    get("cdm/a?format=", 400);
    get("cdm/a?format=kvn", 500);
    assert_eq!(get("cdm/b/metadata", 200)["tca"], "1451234567890000001");
    let first = get("cdm", 200);
    assert_eq!(first["result"], json!([]));
    let obj = json!({"OBJECT":"A","OBJECT_DESIGNATOR":"x","CATALOG_NAME":"C","MANEUVERABLE":true,"REF_FRAME":"J2000","HARD_BODY_RADIUS":null});
    let file=json!({"CCSDS_CDM_VERS":"1.0","CREATION_DATE":"t","ORIGINATOR":"S","MESSAGE_ID":"a",
      "COMMENT":["COMMENT_PC_FAILURE_REASON = unavailable"],"TCA":"t","MISS_DISTANCE":1.25,"RELATIVE_SPEED":0,
      "RELATIVE_POSITION_R":null,"RELATIVE_POSITION_T":0,"RELATIVE_POSITION_N":-1,"COLLISION_PROBABILITY":null,"OBJECT1":obj,"OBJECT2":obj}).to_string();
    db.execute("UPDATE cdms SET file_json=?1 WHERE id='a'", [&file])
        .unwrap();
    let (headers, raw) = request(s, pki, true, "cdm/a", None, 200);
    assert!(headers.contains("inline; filename=\"a.json\""));
    assert_eq!(raw, file);
    let (headers, kvn) = request(s, pki, true, "cdm/a?format=kvn", None, 200);
    assert!(headers.contains("attachment; filename=\"a.cdm\""));
    assert!(kvn.contains("MISS_DISTANCE = 1.25000000000\n"));
    assert!(kvn.contains("COLLISION_PROBABILITY = NULL\n"));
    assert_eq!(kvn.matches("MANEUVERABLE = true\n").count(), 2);
    db.execute_batch("WITH RECURSIVE n(i) AS (VALUES(4) UNION ALL SELECT i+1 FROM n WHERE i<1004)
        INSERT INTO cdms(id,event_id,created_at,trajectory1_id,trajectory1_source,object1_id,object1_name,operator1_id,operator1_name,
        trajectory2_id,trajectory2_source,object2_id,object2_name,operator2_id,operator2_name,tca_gps_nanos,file_json,seq,is_active)
        SELECT printf('d%d',i),'e','t','t0001','operator_ephemeris','x','X','mine','A','t0002','operator_ephemeris','y','Y','other','B','1','{}',i,i=1004 FROM n;").unwrap();
    let page = get(
        &format!("cdm?token={}", first["token"].as_str().unwrap()),
        200,
    );
    assert_eq!(page["result"].as_array().unwrap().len(), 1000);
    let last = get(
        &format!("cdm?token={}", page["token"].as_str().unwrap()),
        200,
    );
    assert_eq!(last["result"][0]["id"], "d1004");
    let links = get("event/e/cdms", 200);
    assert_eq!(links.as_array().unwrap().len(), 1000);
    assert_eq!(links[2]["id"], "d4");
    let event = get("/api/v2/event/e", 200);
    let history = event["cdms"].as_array().unwrap();
    assert_eq!(history.len(), 1003);
    assert_eq!(history[0]["file"], file);
    assert_eq!(history[0]["is_active"], false);
    assert_eq!(history.iter().filter(|x| x["is_active"] == true).count(), 2);
    db.execute_batch("UPDATE credentials SET operator_id='other'")
        .unwrap();
    get("cdm/c", 200);
    get("cdm/c/metadata", 200);
    get(&format!("event?token={token}"), 400);
}
