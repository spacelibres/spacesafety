use super::*;

#[test]
#[ignore = "requires SS_TEST_PKI"]
fn directory_writes_and_concurrent_cap() {
    let pki = PathBuf::from(std::env::var_os("SS_TEST_PKI").unwrap());
    let path = std::env::temp_dir().join(format!(
        "ss-directory-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::File::create_new(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL;
        CREATE TABLE credentials(id TEXT PRIMARY KEY,operator_id TEXT NOT NULL,fingerprint TEXT NOT NULL,revoked_at TEXT,last_seen_at TEXT);
        INSERT INTO operators(id,name,max_objects,created_at,updated_at) VALUES('a','A',2,'t','t'),('b','B',1,'t','t');
        INSERT INTO objects(id,operator_id,object_name,hard_body_radius,maneuverability,created_at,updated_at)
            VALUES('peer','b','X',2,0,'t','t');").unwrap();
    let fp = format!(
        "{:x}",
        Sha256::digest(
            CertificateDer::from_pem_file(pki.join("client.crt"))
                .unwrap()
                .as_ref()
        )
    );
    db.execute(
        "INSERT INTO credentials VALUES('key','a',?1,NULL,NULL)",
        [&fp],
    )
    .unwrap();

    let operator = json!({"name":"  Third  ","max_objects":3});
    let object = |name: &str| json!({"object_name":name,"hard_body_radius":512.0,"maneuverability":false,"norad_id":12345});
    let call = |s: &Server, method: &str, url: &str, v: Value, code: u16| -> Value {
        let (actual, h, t) = exchange(s, &pki, true, url, method, &v.to_string());
        assert_eq!(actual, code, "{h} {t}");
        let value: Value = serde_json::from_str(&t).unwrap();
        if code == 201 {
            let id = value.as_str().unwrap();
            assert_eq!(id.len(), 36);
            assert!(h.contains(&format!("location: /api/v1/{url}/{id}")));
        }
        value
    };

    let ro = configured(&path, &pki, false, 600, Some(&fp));
    db.execute_batch("ALTER TABLE credentials ADD COLUMN common_name TEXT DEFAULT 'this-client';
      ALTER TABLE credentials ADD COLUMN created_at TEXT DEFAULT 'created';
      ALTER TABLE credentials ADD COLUMN pem TEXT DEFAULT 'PEM-SENTINEL';
      INSERT INTO credentials(id,operator_id,common_name,fingerprint) VALUES('foreign','b','other-client',lower(hex(randomblob(32))));").unwrap();
    for path in ["/keys", "/users", "/feedback"] {
        request(&ro, &pki, false, path, None, 401);
        let (headers, html) = request(&ro, &pki, true, path, None, 200);
        assert!(headers.contains("no-store"));
        assert!(
            !html.contains("PEM-SENTINEL") && !html.contains(&fp) && !html.contains("other-client")
        );
        if path != "/feedback" {
            assert!(html.contains("this-client"));
        }
    }
    db.execute_batch("UPDATE credentials SET revoked_at='now' WHERE id='key'")
        .unwrap();
    request(&ro, &pki, true, "/keys", None, 403);
    db.execute_batch("UPDATE credentials SET revoked_at=NULL WHERE id='key'")
        .unwrap();
    call(&ro, "POST", "operator", operator.clone(), 405);
    call(&ro, "POST", "object", object("blocked"), 405);
    drop(ro);
    let admin = configured(&path, &pki, true, 600, Some(&fp));
    for path in ["/keys", "/users"] {
        let html = request(&admin, &pki, true, path, None, 200).1;
        assert!(
            html.contains("other-client")
                && html.contains("this-client")
                && !html.contains("PEM-SENTINEL")
                && !html.contains(&fp)
        );
    }
    call(
        &admin,
        "POST",
        "operator",
        json!({"name":" ","max_objects":-1}),
        400,
    );
    let created = call(&admin, "POST", "operator", operator.clone(), 201);
    let op = format!("operator/{}", created.as_str().unwrap());
    let changed = call(
        &admin,
        "PATCH",
        &op,
        json!({"max_objects":4,"email":"office@example.invalid"}),
        200,
    );
    assert_eq!(changed["max_objects"], 4);
    assert_eq!(changed["name"], "Third");
    assert_eq!(changed["phone"], "");
    call(&admin, "PATCH", "object/peer", json!({"alive":false}), 403);
    drop(admin);

    let s = configured(&path, &pki, true, 600, Some(&"0".repeat(64)));
    assert!(
        !request(&s, &pki, true, "/users", None, 200)
            .1
            .contains("other-client")
    );
    call(&s, "POST", "operator", operator, 403);
    call(&s, "PATCH", &op, json!({"name":"other"}), 403);
    call(
        &s,
        "PATCH",
        "operator/a",
        json!({"name":"bad","max_objects":99}),
        403,
    );
    call(&s, "PUT", "operator/a", json!({"name":"bad"}), 405);
    let me = call(&s, "PATCH", "operator/a", json!({"phone":"+123"}), 200);
    assert_eq!(me["name"], "A");
    assert_eq!(me["phone"], "+123");
    assert_eq!(me["max_objects"], 2);
    assert_eq!(exchange(&s, &pki, true, "object/peer", "PATCH", "{").0, 403);
    assert_eq!(exchange(&s, &pki, true, "operator/a", "PATCH", "{").0, 400);
    let mut foreign = object("X");
    foreign["operator_id"] = json!("b");
    call(&s, "POST", "object", foreign, 403);
    let errors = call(
        &s,
        "POST",
        "object",
        json!({"object_name":" ","hard_body_radius":512.01,"maneuverability":1}),
        400,
    );
    assert_eq!(errors["metadata"]["fields"].as_array().unwrap().len(), 3);
    call(&s, "POST", "object", object(&"🛰".repeat(129)), 400);
    let created = call(&s, "POST", "object", object("  Écho  "), 201);
    let url = format!("object/{}", created.as_str().unwrap());
    call(&s, "POST", "object", object("éCHO"), 400);
    call(&s, "PATCH", &url, json!({}), 400);
    call(
        &s,
        "PATCH",
        &url,
        json!({"operator_id":"b","alive":false}),
        403,
    );
    call(
        &s,
        "PATCH",
        &url,
        json!({"hard_body_radius":0,"norad_id":1.1}),
        400,
    );
    let updated = call(
        &s,
        "PUT",
        &url,
        json!({"maneuverability":true,"norad_id":null}),
        200,
    );
    assert_eq!(updated["object_name"], "Écho");
    assert_eq!(updated["hard_body_radius"], 512.);
    assert_eq!(updated["operator_id"], "a");
    assert_eq!(updated["alive"], true);
    assert!(updated["norad_id"].is_null());
    assert_eq!(updated["maneuverability"], true);

    // Revoke between the initial TLS authorization and the body arriving.
    let mut slow = connect(&s, &pki, Some("client"));
    let body = r#"{"alive":false}"#;
    write!(slow,"PATCH /api/v1/{url} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\nExpect: 100-continue\r\n\r\n",body.len()).unwrap();
    let mut ack = [0; 25];
    slow.read_exact(&mut ack).unwrap();
    assert_eq!(&ack, b"HTTP/1.1 100 Continue\r\n\r\n");
    db.execute_batch("UPDATE credentials SET revoked_at='now'")
        .unwrap();
    slow.write_all(body.as_bytes()).unwrap();
    let mut reply = String::new();
    slow.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 403"));
    db.execute_batch("UPDATE credentials SET revoked_at=NULL")
        .unwrap();
    assert_eq!(call(&s, "GET", &url, Value::Null, 200)["alive"], true);
    let race = |name: &str| exchange(&s, &pki, true, "object", "POST", &object(name).to_string());
    let pair = std::thread::scope(|scope| {
        let a = scope.spawn(|| race("second"));
        let b = scope.spawn(|| race("third"));
        [a.join().unwrap(), b.join().unwrap()]
    });
    let mut codes = pair.each_ref().map(|v| v.0);
    codes.sort();
    assert_eq!(codes, [201, 403]);
    let limit = &pair.iter().find(|v| v.0 == 403).unwrap().2;
    assert_eq!(
        serde_json::from_str::<Value>(limit).unwrap()["metadata"]["max_objects"],
        2
    );
    let name: String = db
        .query_row(
            "SELECT object_name FROM objects WHERE operator_id='a' AND id<>?1",
            [created.as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    call(&s, "PATCH", &url, json!({"object_name":name}), 400);
    assert_eq!(
        call(&s, "PATCH", &url, json!({"alive":false}), 200)["alive"],
        false
    );
    drop(s);
    drop(db);
    std::fs::remove_file(path).unwrap();
}
