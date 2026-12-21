use super::*;
const URL: &str = "/api/internal/trajectory/batch";
const HEADER: &str = "x-worker-token: test-secret\r\n";
fn pin(pki: &Path) -> String {
    format!(
        "{:x}",
        Sha256::digest(
            CertificateDer::from_pem_file(pki.join("client.crt"))
                .unwrap()
                .as_ref()
        )
    )
}
#[test]
#[ignore = "requires SS_TEST_PKI"]
fn worker_snapshot() {
    let pki = PathBuf::from(std::env::var_os("SS_TEST_PKI").unwrap());
    let path = std::env::temp_dir().join(format!(
        "ss-worker-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::File::create_new(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch("CREATE TABLE credentials(fingerprint,operator_id,revoked_at);
 CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT);
 INSERT INTO objects VALUES('obj','owner','测试',NULL,2.5,0,1,'t','t');
 INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,uploaded_at,created_at,seq,has_covariance,companion_id) VALUES
 ('a','obj','owner','candidate','operator','ITC','t','t',1,1,'b'),
 ('b','obj','owner','candidate','operator','ITC','t','t',2,0,NULL),
 ('c','different','owner','candidate','operator','ITC','t','t',3,0,'b'),
 ('d','obj','other','candidate','operator','ITC','t','t',4,0,'b');
 INSERT INTO trajectory_files SELECT id,id||char(10) FROM trajectories;").unwrap();
    drop(db);
    let before = std::fs::read(&path).unwrap();
    let body = r#"{"ids":["a","a","absent","c","d"]}"#;
    for worker in [None, Some("wrong")] {
        let s = launch(&path, &pki, false, 600, None, worker);
        assert_eq!(send(&s, &pki, true, URL, "POST", body, HEADER).0, 403);
    }
    let s = launch(&path, &pki, false, 600, None, Some(&pin(&pki)));
    assert_eq!(send(&s, &pki, false, URL, "POST", body, HEADER).0, 401);
    for h in ["", "x-worker-token: wrong\r\n", &HEADER.repeat(2)] {
        assert_eq!(send(&s, &pki, true, URL, "POST", body, h).0, 403);
    }
    let query = |b: &str| send(&s, &pki, true, URL, "POST", b, HEADER);
    let (code, headers, t) = query(body);
    assert_eq!(code, 200, "{t}");
    assert!(headers.contains("cache-control: no-store"));
    let v: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["trajectories"].as_array().unwrap().len(), 3);
    let a = &v["trajectories"][0];
    assert_eq!(a["object_name"], "测试");
    assert_eq!(a["hard_body_radius_km"], 0.0025);
    assert_eq!(a["has_covariance"], true);
    assert_eq!(v["companions"]["a"]["file"], "b\n");
    assert_eq!(v["companions"].get("c"), Some(&Value::Null));
    assert_eq!(v["companions"].get("d"), Some(&Value::Null));
    assert_eq!(query(r#"{"ids":[]}"#).2, r#"{"trajectories":[]}"#);
    assert!(query(r#"{"ids":["a","b"]}"#).2.contains(r#""a":null"#));
    assert_eq!(query(&json!({"ids":vec!["a";65]}).to_string()).0, 400);
    assert_eq!(query(r#"{"ids":[42]}"#).0, 400);
    assert_eq!(query(&" ".repeat(16385)).0, 413);
    drop(s);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    std::fs::remove_file(path).unwrap();
}
