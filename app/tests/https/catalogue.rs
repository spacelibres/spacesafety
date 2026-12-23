use super::*;

#[test]
#[ignore = "requires SS_TEST_PKI"]
fn catalogue_modes() {
    let pki = PathBuf::from(std::env::var_os("SS_TEST_PKI").unwrap())
        .canonicalize()
        .unwrap();
    let dir = std::env::temp_dir().join(format!(
        "ss-choice-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("main.sqlite");
    let wide = dir.join("wide.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch(include_str!("../../src/public.sql"))
        .unwrap();
    db.execute_batch(
        "CREATE TABLE credentials(fingerprint,operator_id,revoked_at,last_seen_at);
    INSERT INTO operators(id,name,created_at,updated_at) VALUES('a','A','t','t');
    INSERT INTO ct_satcat(norad,name,inclination) VALUES(42,'A',12);
    INSERT INTO ct_gp(norad,name,inclination,epoch) VALUES(42,'B',0,'2026-01-01T00:00:00Z');
    INSERT INTO sl_index VALUES(42,'C');",
    )
    .unwrap();
    let fp = format!(
        "{:x}",
        Sha256::digest(
            CertificateDer::from_pem_file(pki.join("client.crt"))
                .unwrap()
                .as_ref()
        )
    );
    db.execute("INSERT INTO credentials VALUES(?1,'a',NULL,NULL)", [fp])
        .unwrap();
    let service = |write, legacy| {
        launch_with(&path, &pki, write, 600, None, None, |cmd| {
            cmd.current_dir(&dir);
            if legacy {
                cmd.env("SPACE_SAFETY_WIDE_DB", &wide);
            }
        })
    };
    let patch = |s: &Server, b: Value, status| {
        let (code, _, text) = exchange(s, &pki, true, "catalogue/choice", "PATCH", &b.to_string());
        assert_eq!(code, status, "{text}");
        serde_json::from_str::<Value>(&text).unwrap()
    };
    let get = |s: &Server| {
        serde_json::from_str::<Value>(&request(s, &pki, true, "catalogue/42", None, 200).1).unwrap()
    };
    let choice = json!({"norad_id":42,"field":"name","source":"gp"});
    let clear = json!({"norad_id":42,"field":"name","source":null});
    let ro = service(false, false);
    request(&ro, &pki, false, "/models", None, 401);
    request(&ro, &pki, false, "/docs", None, 401);
    let reference = request(
        &ro,
        &pki,
        true,
        "/docs/api/upload-a-trajectory?lang=en",
        None,
        200,
    )
    .1;
    assert!(reference.contains("OCM uploads are rejected"));
    db.execute_batch(
        "CREATE TABLE model_asset(id,source,name,filename,size_bytes,local_path,local_preview);
    INSERT INTO model_asset VALUES('s','spacebook','restricted','s.glb',0,NULL,NULL);",
    )
    .unwrap();
    let models = request(&ro, &pki, true, "/models?source=spacebook", None, 200).1;
    assert!(models.contains("restricted"));
    request(&ro, &pki, false, "/statistics", None, 401);
    request(&ro, &pki, false, "/browse", None, 401);
    assert!(
        request(&ro, &pki, true, "/browse?q=42", None, 200)
            .1
            .contains("/catalogue/42")
    );
    let page = |s: &Server, code| request(s, &pki, true, "/catalogue/42?lang=en", None, code).1;
    request(&ro, &pki, false, "/catalogue/42", None, 401);
    let api = "catalogue/42/evidence";
    request(&ro, &pki, false, api, None, 401);
    request(&ro, &pki, true, api, None, 404);
    for bad in [
        "catalogue/0/evidence",
        "catalogue/+42/evidence",
        "catalogue/1000000000/evidence",
        "catalogue/42/evidence?fields=name,name",
        "catalogue/42/evidence?unknown=private",
    ] {
        let (_, text) = request(&ro, &pki, true, bad, None, 400);
        assert!(!text.contains("private"));
    }
    request(&ro, &pki, true, "catalogue/42/evidence/more", None, 404);
    assert_eq!(exchange(&ro, &pki, true, api, "POST", "{}").0, 405);
    let evidence = "/catalogue/42?evidence=1&lang=en";
    request(&ro, &pki, false, evidence, None, 401);
    assert!(page(&ro, 200).contains("/catalogue/42?evidence=1"));
    assert!(
        request(&ro, &pki, true, evidence, None, 200)
            .1
            .contains("All fields and sources")
    );
    db.execute_batch(
        "CREATE TABLE sb_details(norad_id,spacebook_id,gcat_parent);
        INSERT INTO sb_details VALUES(42,'s','<private>'),(43,'t','only-here');",
    )
    .unwrap();
    let (headers, text) = request(&ro, &pki, true, api, None, 200);
    assert!(
        headers.contains("cache-control: no-store")
            && headers.contains("content-type: application/json")
    );
    let full: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(full["fields"]["gcat_parent"]["value"], "<private>");
    assert_eq!(
        full["enrichment"]["providers"]["spacebook"]["native"]["gcat_parent"],
        0
    );
    let (_, partial) = request(
        &ro,
        &pki,
        true,
        "catalogue/42/evidence?fields=norad_id%2Cmass_kg",
        None,
        200,
    );
    assert!(!partial.contains("<private>"));
    let v: Value = serde_json::from_str(&partial).unwrap();
    assert_eq!(v["selected_fields"], 1);
    assert_eq!(v["fields"]["norad_id"], full["fields"]["norad_id"]);
    assert_eq!(v["enrichment"]["missing"], json!(["mass_kg"]));
    let content = request(&ro, &pki, true, evidence, None, 200).1;
    assert!(content.contains("&lt;private&gt;") && !content.contains("<private>"));
    assert!(content.contains(r##"href="#claim-gcat_parent-0""##));
    assert!(content.contains(r#"id="claim-gcat_parent-0""#));
    assert!(content.contains("How sources complement each other"));
    assert_eq!(content.matches("No record</p>").count(), 3);
    request(&ro, &pki, false, evidence, None, 401);
    assert!(
        request(&ro, &pki, true, "/catalogue/43", None, 200)
            .1
            .contains("only-here")
    );
    request(&ro, &pki, true, "/catalogue/1?evidence=1", None, 404);
    db.execute_batch("DROP TABLE sb_details").unwrap();
    request(&ro, &pki, true, "/catalogue/1", None, 404);
    request(&ro, &pki, true, "/catalogue/42?export=json", None, 404);
    assert!(page(&ro, 200).contains("Fields with differences · 2"));
    request(&ro, &pki, false, "catalogue/42", None, 401);
    request(&ro, &pki, true, "catalogue/1", None, 404);
    assert_eq!(get(&ro)["fields"]["inclination_deg"]["value"], 0.0);
    patch(&ro, choice.clone(), 405);
    assert!(!db.table_exists(None, "catalogue_choice").unwrap());
    let s = service(true, false);
    for (v, status) in [
        (json!({"norad_id":42,"field":"name"}), 400),
        (
            json!({"norad_id":42,"field":"name;DROP TABLE ct_gp","source":"gp"}),
            400,
        ),
        (json!({"norad_id":42,"field":"country","source":"gp"}), 400),
        (json!({"norad_id":42,"field":"name","source":"other"}), 400),
        (json!({"norad_id":1,"field":"name","source":"gp"}), 404),
    ] {
        patch(&s, v, status);
    }
    assert_eq!(patch(&s, choice.clone(), 200)["source"], "gp");
    let detail = get(&ro);
    let name = &detail["fields"]["name"];
    assert_eq!(name["disagrees"], true);
    assert_eq!(name["value"], "B");
    assert_eq!(name["values"]["manifest"], "C");
    let exported = |s: &Server, q: &str| {
        let (_, body) = request(
            s,
            &pki,
            false,
            &format!("/api/export?what=catalogue&format=json&q={q}"),
            None,
            200,
        );
        serde_json::from_str::<Value>(&body).unwrap()
    };
    assert_eq!(exported(&ro, "B")["result"][0]["name"], "B");
    assert_eq!(exported(&ro, "A")["matched"], 0);
    db.execute("UPDATE ct_gp SET name=''", []).unwrap();
    let unavailable = get(&ro);
    let name = &unavailable["fields"]["name"];
    assert_eq!(name["effective_source"], "satcat");
    assert_eq!(name["chosen"], "gp");
    let html = page(&ro, 200);
    assert!(
        html.contains("Preferred source<bdi>CelesTrak GP")
            && html.contains("Displayed · <bdi>CelesTrak SATCAT</bdi><br><bdi>A</bdi>")
    );
    db.execute("UPDATE ct_gp SET name='B2'", []).unwrap();
    assert_eq!(get(&ro)["fields"]["name"]["value"], "B2");
    patch(&s, clear.clone(), 200);
    assert_eq!(get(&ro)["fields"]["name"]["value"], "A");
    db.execute_batch(include_str!("../../src/space_track/satcat.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../src/space_track/launch_site.sql"))
        .unwrap();
    db.execute_batch(include_str!("../merged.sql")).unwrap();
    for path in [
        "/globe",
        "/viewer/bridge.js",
        "catalogue/export?format=json",
    ] {
        request(&ro, &pki, false, path, None, 401);
    }
    let (headers, globe) = request(&ro, &pki, true, "/globe", None, 200);
    assert!(headers.contains("no-store") && headers.contains("wasm-unsafe-eval"));
    assert!(globe.contains("data-fleet='[[5,") && globe.contains("Space-Track GP 1"));
    assert!(
        request(&ro, &pki, true, "/viewer/bridge.js", None, 200)
            .1
            .contains("WebAssembly")
    );
    assert!(
        request(&ro, &pki, true, "/catalogue/5", None, 200)
            .1
            .contains("AUTH-SITE")
    );
    assert!(
        request(&ro, &pki, true, "/browse?q=AUTH-ONLY", None, 200)
            .1
            .contains("/catalogue/5")
    );
    assert_eq!(exported(&ro, "AUTH")["matched"], 0);
    let merged = |q: &str| {
        serde_json::from_str::<Value>(
            &request(
                &ro,
                &pki,
                true,
                &format!("catalogue/export?format=json&q={q}"),
                None,
                200,
            )
            .1,
        )
        .unwrap()
    };
    assert_eq!(merged("")["matched"], 2);
    assert_eq!(merged("AUTH")["result"][0]["noradId"], 5);
    patch(
        &s,
        json!({"norad_id":42,"field":"name","source":"spacetrack"}),
        200,
    );
    assert_eq!(get(&ro)["fields"]["name"]["value"], "AUTH-ALT");
    assert_eq!(merged("AUTH")["matched"], 2);
    assert_eq!(exported(&ro, "AUTH")["matched"], 0);
    patch(&s, clear.clone(), 200);
    drop(s);
    let s = service(true, true);
    let legacy = json!({"norad_id":"42","field":"name","source":"discos"});
    patch(&s, legacy.clone(), 503);
    page(&s, 503);
    request(&s, &pki, true, api, None, 503);
    request(&s, &pki, true, "/statistics", None, 503);
    assert!(!wide.exists());
    let other = Connection::open(&wide).unwrap();
    other.execute_batch("CREATE TABLE catalogue_wide(norad_id INTEGER PRIMARY KEY,name__spacetrack TEXT,name__discos TEXT,name__chosen TEXT,name__spacebook TEXT,name__keeptrack TEXT,name__sbsup TEXT);
        INSERT INTO catalogue_wide VALUES(42,'one','two',NULL,'three','four','five');").unwrap();
    patch(&s, legacy.clone(), 200);
    assert_eq!(get(&s)["fields"]["name"]["value"], "two");
    let html = page(&s, 200);
    for label in [
        "Space-Track",
        "Spacebook",
        "ESA DISCOS",
        "KeepTrack",
        "SB SUP",
        "Displayed · <bdi>ESA DISCOS</bdi><br><bdi>two",
    ] {
        assert!(html.contains(label))
    }
    assert!(!html.contains("CelesTrak GP"));
    assert_eq!(exported(&s, "two")["result"][0]["name"], "two");
    other
        .execute_batch(
            "ALTER TABLE catalogue_wide ADD COLUMN launch_date__spacetrack TEXT;
    ALTER TABLE catalogue_wide ADD COLUMN decay_date__spacetrack TEXT;
    ALTER TABLE catalogue_wide ADD COLUMN mass_kg__discos REAL;
    ALTER TABLE catalogue_wide ADD COLUMN mass_kg__spacebook REAL;
    UPDATE catalogue_wide SET mass_kg__discos=21;",
        )
        .unwrap();
    db.execute_batch("CREATE TABLE object_classification(norad_id INTEGER PRIMARY KEY,regime,object_class,constellation,country,class_detail,purpose_group);
    INSERT INTO object_classification VALUES(10,'GEO','UNKNOWN',NULL,NULL,NULL,NULL),(42,'LEO','PAYLOAD','<secret>','US','sat','science');").unwrap();
    let stats = request(&s, &pki, true, "/statistics?regime=LEO", None, 200).1;
    assert!(stats.contains("21.00") && stats.contains("&lt;secret&gt;"));
    assert!(
        request(&s, &pki, true, "/browse?purpose=science", None, 200)
            .1
            .contains("NORAD 42")
    );
    patch(&s, clear, 200);
    assert_eq!(get(&s)["fields"]["name"]["value"], "one");
    // Exercise the actual wide-build schema and preference triggers through HTTPS.
    {
        let generated = dir.join("generated.sqlite");
        let snapshot = dir.join("snapshot.sqlite");
        let db = Connection::open(&snapshot).unwrap();
        db.execute_batch(include_str!("../../src/space_track/satcat.sql"))
            .unwrap();
        db.execute_batch(include_str!("../../src/discos.sql"))
            .unwrap();
        db.execute_batch("INSERT INTO space_track_satcat(norad_id,sat_name,updated_at) VALUES(42,'reference','');
            INSERT INTO discos_objects(discos_id,norad_id,name,updated_at) VALUES('a',42,'alternative','')").unwrap();
        let rebuild = || {
            let r = Command::new(env!("CARGO_BIN_EXE_spacesafety"))
                .current_dir(&dir)
                .env_remove("SPACE_SAFETY_DATA_DIR")
                .env("SPACE_SAFETY_BASE_DB", &snapshot)
                .env("SPACE_SAFETY_WIDE_DB", &generated)
                .args(["wide-build", "--local"])
                .output()
                .unwrap();
            assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        };
        rebuild();
        let active = launch_with(&path, &pki, true, 600, None, None, |cmd| {
            cmd.current_dir(&dir)
                .env("SPACE_SAFETY_WIDE_DB", &generated);
        });
        assert_eq!(get(&active)["fields"]["name"]["value"], "reference");
        patch(
            &active,
            json!({"norad_id":42,"field":"name","source":"discos"}),
            200,
        );
        rebuild();
        assert_eq!(get(&active)["fields"]["name"]["value"], "alternative");
        assert_eq!(
            exported(&active, "alternative")["result"][0]["name"],
            "alternative"
        );
        drop((active, db));
        std::fs::remove_file(snapshot).unwrap();
        std::fs::remove_file(generated).unwrap();
        std::fs::remove_file(dir.join("generated-stats.json")).unwrap();
    }
    db.execute("UPDATE credentials SET revoked_at='now'", [])
        .unwrap();
    patch(&s, legacy, 403);
    page(&s, 403);
    request(&s, &pki, true, api, None, 403);
    request(&s, &pki, true, "/globe", None, 403);
    request(&s, &pki, true, "catalogue/export", None, 403);
    request(&s, &pki, true, "/browse", None, 403);
    assert!(
        other
            .query_row("SELECT name__chosen IS NULL FROM catalogue_wide", [], |r| r
                .get::<_, bool>(0))
            .unwrap()
    );
    drop((s, ro, db, other));
    for file in [path, wide] {
        std::fs::remove_file(file).unwrap()
    }
    std::fs::remove_dir(dir).unwrap();
}
