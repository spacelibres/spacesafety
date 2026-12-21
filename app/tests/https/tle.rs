use super::*;

#[test]
#[ignore = "requires SS_TEST_PKI"]
fn gp_queries() {
    let pki = PathBuf::from(std::env::var_os("SS_TEST_PKI").unwrap());
    let path = std::env::temp_dir().join(format!(
        "ss-gp-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::File::create_new(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch(include_str!("../../src/public.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE credentials(fingerprint,operator_id,revoked_at);
 INSERT INTO operators(id,name,created_at,updated_at) VALUES('a','A','t','t');
 INSERT INTO objects VALUES('obj','a','CALSPHERE 1',900,1.0,0,1,'t','t');
 INSERT INTO ct_gp VALUES(900,'CALSPHERE 1','1964-063C','2026-12-21T02:30:36.745344Z',13.76801413,.0027837,90.2242,76.1280,89.6357,341.7122,0,'U',999,9714,.30174E-3,.307E-5,0);").unwrap();
    let fp = format!(
        "{:x}",
        Sha256::digest(
            CertificateDer::from_pem_file(pki.join("client.crt"))
                .unwrap()
                .as_ref()
        )
    );
    db.execute("INSERT INTO credentials VALUES(?1,'a',NULL)", [fp])
        .unwrap();
    drop(db);
    let s = start(&path, &pki, false, 600);
    request(&s, &pki, false, "tle?norad_id=900", None, 401);
    for (query, status) in [
        ("", 400),
        ("object_id=unknown", 404),
        ("object_id=obj&norad_id=901", 400),
        ("norad_id=1000", 404),
        ("norad_id=900&source=space-track", 503),
        ("norad_id=900&format=3le", 503),
        ("norad_id=900&source=celestrak&format=text", 400),
        ("norad_id=900&step_seconds=NaN", 400),
        ("norad_id=900&propagate=168&step_seconds=1", 400),
        ("norad_id=900&propagate=169", 400),
    ] {
        request(&s, &pki, true, &format!("tle?{query}"), None, status);
    }
    let (h, t) = request(
        &s,
        &pki,
        true,
        "tle?object_id=obj&norad_id=900&propagate=1&step_seconds=60",
        None,
        200,
    );
    assert!(h.contains("cache-control: no-store"));
    let v: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["source"], "celestrak");
    assert_eq!(v.get("tle"), Some(&Value::Null));
    assert!(v["age_hours"].is_number());
    let p = &v["propagation"];
    assert_eq!(p["has_covariance"], false);
    assert_eq!(p["failures"], 0);
    assert_eq!(p["frame"], "EME2000");
    assert_eq!(p["states"].as_array().unwrap().len(), 61);
    assert_eq!(p["states"][60]["epoch"], "2026-12-21T03:30:36.745Z");
    assert_eq!(p["states"][0]["epoch"], v["epoch"]);
    drop(s);
    std::fs::remove_file(path).unwrap();
}
