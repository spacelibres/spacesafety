use super::*;

fn binary(s: &Server, pki: &Path, method: &str, url: &str) -> (String, Vec<u8>) {
    let mut stream = connect(s, pki, None);
    write!(
        stream,
        "{method} {url} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    stream.flush().unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let headers = String::from_utf8(raw[..end].to_vec()).unwrap();
    assert!(headers.starts_with("HTTP/1.1 200"), "{headers}");
    assert!(headers.contains("x-correlation-id: "));
    assert!(headers.contains("cache-control: public, max-age=86400"));
    (headers, raw[end + 4..].to_vec())
}

#[test]
#[ignore = "requires SS_TEST_PKI"]
fn model_files() {
    let pki = PathBuf::from(std::env::var_os("SS_TEST_PKI").unwrap())
        .canonicalize()
        .unwrap();
    let dir = std::env::temp_dir().join(format!(
        "ss-model-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let root = dir.join("data/models");
    let nasa = root.join("nasa");
    std::fs::create_dir_all(&nasa).unwrap();
    let path = dir.join("test.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE credentials(fingerprint,operator_id,revoked_at);")
        .unwrap();
    let s = launch_with(&path, &pki, false, 600, None, None, |c| {
        c.current_dir(&dir);
    });
    let lookup = |q: &str| {
        let (headers, body) = request(
            &s,
            &pki,
            false,
            &format!("/api/models/match?name={q}"),
            None,
            200,
        );
        assert!(headers.contains("cache-control: no-store"));
        serde_json::from_str::<Value>(&body).unwrap()
    };
    assert!(lookup("ISS")["match"].is_null());
    db.execute_batch("CREATE TABLE model_asset(name TEXT NOT NULL,local_path TEXT);
        INSERT INTO model_asset VALUES('International Space Station (ISS)','data\\models\\nasa\\站 #1.GLB'),
        ('Hubble Space Telescope',NULL),('Aqua','../outside.glb');").unwrap();
    for name in ["ISS", "Hubble", "Aqua", "STARLINK-123"] {
        assert_eq!(lookup(name).get("match"), Some(&Value::Null));
    }
    let mesh = nasa.join("站 #1.GLB");
    let data: Vec<u8> = (0..(3 * 65536 + 17)).map(|i| (i % 256) as u8).collect();
    std::fs::write(&mesh, &data).unwrap();
    let v = lookup("ISS%20%28ZARYA%29");
    let url = v["match"]["url"].as_str().unwrap();
    assert_eq!(url, "/api/models/nasa/%E7%AB%99%20%231.GLB");
    for u in [url, &url[4..]] {
        let (h, b) = binary(&s, &pki, "GET", u);
        assert!(h.contains("content-type: model/gltf-binary"));
        assert!(h.contains(&format!("content-length: {}", data.len())));
        assert!(b == data);
        let (h, b) = binary(&s, &pki, "HEAD", u);
        assert!(b.is_empty() && h.contains(&format!("content-length: {}", data.len())));
    }
    for (ext, mime) in [
        ("gltf", "model/gltf+json"),
        ("png", "image/png"),
        ("jpg", "image/jpeg"),
        ("jpeg", "image/jpeg"),
        ("webp", "image/webp"),
    ] {
        let file = root.join(format!("sample.{ext}"));
        std::fs::write(&file, b"sample").unwrap();
        let (h, b) = binary(&s, &pki, "GET", &format!("/api/models/sample.{ext}"));
        assert!(h.contains(&format!("content-type: {mime}")));
        assert_eq!(b, b"sample");
        std::fs::remove_file(file).unwrap();
    }
    for (part, status) in [
        ("match", 400),
        ("missing.glb", 404),
        ("private.txt", 400),
        ("%2e%2e/outside.glb", 400),
        ("foo%5cbar.glb", 400),
        ("foo%2fbar.jpg", 400),
        ("nasa/", 400),
    ] {
        let (h, _) = request(
            &s,
            &pki,
            false,
            &format!("/api/models/{part}"),
            None,
            status,
        );
        assert!(h.contains("cache-control: no-store"));
    }
    request(&s, &pki, false, url, Some("{}"), 401);
    request(&s, &pki, false, "/api/v1/object", None, 401);
    std::fs::remove_file(mesh).unwrap();
    assert!(lookup("ISS")["match"].is_null());
    drop((s, db));
    std::fs::remove_file(path).unwrap();
    for d in [nasa, root, dir.join("data"), dir] {
        std::fs::remove_dir(d).unwrap()
    }
}
