use super::*;

// Runs against the isolated operator-feed fixture, before bulk history is inserted.
pub(super) fn verify(db: &Connection, s: &Server, pki: &Path) {
    let page = |path: &str, code| request(s, pki, true, path, None, code).1;
    db.execute(
        "UPDATE cdms SET file_json=? WHERE id='b'",
        [r#"{"TCA":"2026-01-01T01:02:03.123456789Z"}"#],
    )
    .unwrap();
    assert!(page("/cdms/b", 200).contains("2026-01-01T01:02:03.123456789Z"));
    assert!(page("/reentry?lang=en", 200).contains("Space-Track TIP"));
    assert!(page("/environment?lang=en", 200).contains("Earth orientation"));
    assert!(page("/launches?lang=en", 200).contains("ESA DISCOS"));
    let list = page("/operators?lang=en&sort=name&dir=desc", 200);
    assert!(list.find("/operators/other").unwrap() < list.find("/operators/mine").unwrap());
    let mine = page("/operators/mine?lang=en&q=1", 200);
    assert!(
        mine.contains("LEO A")
            && mine.contains("Own trajectory uploads<strong>1002</strong>") // includes late insertion during cursor test
            && mine.contains("/trajectories?q=x")
            && !mine.contains("LEO B")
    );
    let other = page("/operators/other?lang=en", 200);
    assert!(
        other.contains("LEO B")
            && !other.contains("Own trajectory uploads")
            && !other.contains("/trajectories?q=")
    );
    page("/operators?sort=invalid", 400);
    page("/operators?dir=invalid", 400);
    page("/operators/no-such-owner", 404);
    page("/operators/mine%2Fx", 400);
    page("/operators?export=json", 404);
    for path in [
        "/objects?alive=0",
        "/objects?norad=-1",
        "/objects?norad=1234567890",
        "/objects?sort=bad",
        "/objects/x?section=other",
    ] {
        page(path, 400);
    }
    page("/objects/missing", 404);
    page("/objects/y?section=tracks", 404);
    page("/objects/y?section=compare", 404);
    page("/objects/x?section=compare&reference=private", 404);
    page("/objects/x?section=compare&reference=optical", 404);
    page("/objects/x?section=compare&minutes=2", 400);
    page("/objects/x?section=compare&exact=2", 400);
    page("/objects/x?section=compare&export=json", 404);
    assert!(
        page("/objects/x?section=compare&lang=en&reference=t0001", 200)
            .contains("earlier definitive upload")
    );
    let comparison = page("/objects/x?section=compare&lang=en", 200);
    assert!(
        comparison.contains("late")
            && comparison.contains("Reference · Unavailable")
            && !comparison.contains("RMS")
    );
    page("/objects/x?export=csv", 404);
    let filtered = page(
        "/objects?name=leo&norad=1&alive=true&sort=noradId&dir=desc",
        200,
    );
    assert!(
        filtered.contains("LEO A")
            && !filtered.contains("LEO B")
            && filtered.contains(
                "?export=json&amp;q=leo&amp;alive=true&amp;sort=noradId&amp;dir=desc&amp;norad=1"
            )
    );
    let body = page(
        "/objects?export=json&q=leo&norad=1&alive=true&sort=noradId&dir=desc",
        200,
    );
    let data = serde_json::from_str::<Value>(&body).unwrap();
    assert_eq!(data["matched"], 1);
    let row = &data["result"][0];
    assert_eq!(row["id"], "x");
    assert_eq!(row["hard_body_radius_m"], 1.0);
    assert_eq!(row["alive"], true);
    assert!(row["object_class"].is_null() && row.get("email").is_none());
    let csv = page("/objects?export=csv&norad=1", 200);
    assert!(csv.contains("hard_body_radius_m") && csv.contains("LEO A") && !csv.contains("LEO B"));
    for id in ["x", "y"] {
        let detail = page(&format!("/objects/{id}?lang=en"), 200);
        assert!(detail.contains("Visible active CDMs · 1") && detail.contains("href=\"/cdms/b\""));
        assert!(!detail.contains("href=\"/cdms/a\"") && !detail.contains("href=\"/cdms/c\""));
        assert_eq!(detail.contains("Own trajectory history · 1002"), id == "x");
        assert_eq!(detail.contains("?section=tracks"), id == "x");
    }
    let tracks = page("/objects/x?section=tracks", 200);
    assert!(tracks.contains("/trajectories/late") && tracks.contains("?page=2&amp;section=tracks"));
    assert!(!tracks.contains("/trajectories/private") && !tracks.contains("/trajectories/optical"));
    assert!(page("/objects/x?section=tracks&page=51", 200).contains("/trajectories/t0001"));
    if let Ok(dir) = std::env::var("SS_OBJECT_PREVIEW") {
        for (path, file) in [
            ("/objects", "objects"),
            ("/objects/x", "x"),
            ("/objects/x?lang=ar", "ar"),
        ] {
            std::fs::write(
                Path::new(&dir).join(format!("{file}.html")),
                page(path, 200),
            )
            .unwrap();
        }
    }
    for path in [
        "/objects",
        "/objects/x",
        "/objects/x?section=compare",
        "/objects?export=json",
        "/operators",
        "/operators/mine",
        "/launches",
        "/environment",
        "/reentry",
        "/published",
        "/published/3",
        "/screening",
        "/trajectories/t0001",
        "/conjunctions",
        "/conjunctions/e",
        "/cdms",
        "/cdms/a",
    ] {
        request(s, pki, false, path, None, 401);
    }
    for path in [
        "/globalS.css",
        "/conjunctions/hidden",
        "/trajectories/private",
        "/trajectories/optical",
        "/cdms/c",
    ] {
        page(path, 404);
    }
    page("/cdms/b%2Fa", 400);
    page("/published?sort=bad", 400);
    page("/published?risk=bad", 400);
    page("/published/b", 404);
    let published = page("/published?upcoming=1&sort=miss&dir=asc", 200);
    assert!(
        published.find("href=\"/published/3\"").unwrap()
            < published.find("href=\"/published/4\"").unwrap()
    );
    let group = page("/published/1", 200);
    assert!(
        group.contains("3 / 3") && !group.contains("/published/4") && group.contains("CDM × 3")
    );
    assert!(page("/conjunctions/e", 200).contains("2 / 2"));
    page("/screening?page=0", 400);
    page("/screening?status=bad", 400);
    page("/cdms?upload_type=definitive", 400);
    page("/conjunctions?export=other", 400);
    page("/cdms/b?export=json", 404);
    request(s, pki, false, "/screening?export=json", None, 401);
    let filtered = page(
        "/screening?upload_type=definitive&status=not_screened&q=LEO+A&page=2",
        200,
    );
    assert!(
        filtered
            .contains("?page=3&amp;q=LEO%20A&amp;upload_type=definitive&amp;status=not%5Fscreened")
    );
    assert!(filtered.contains(
        "?export=csv&amp;q=LEO%20A&amp;upload_type=definitive&amp;status=not%5Fscreened"
    ));
    for (target, id) in [
        (
            "/screening?upload_type=definitive&status=not_screened&q=t0001",
            "t0001",
        ),
        ("/conjunctions?q=X", "e"),
        ("/cdms?status=active&q=X", "b"),
        ("/cdms?status=history", "a"),
        ("/cdms?risk=high&status=active", "b"),
        ("/cdms?risk=unknown", "a"),
        ("/published?risk=unknown&q=A", "3"),
        ("/published?risk=low&upcoming=1", "4"),
    ] {
        let (h, body) = request(s, pki, true, &format!("{target}&export=json"), None, 200);
        assert!(h.contains("cache-control: no-store") && h.contains("x-matched-rows: 1"));
        let result: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(result["matched"], 1);
        assert_eq!(result["result"][0]["id"], id);
        assert!(!body.contains("file_json") && !body.contains("file_text"));
        let csv = page(&format!("{target}&export=csv"), 200);
        assert_eq!(csv.lines().count(), 2);
        assert!(csv.lines().nth(1).unwrap().starts_with(&format!("{id},")));
    }
    for target in [
        "/screening?q=private",
        "/conjunctions?q=hidden",
        "/cdms?q=c",
        "/published?risk=high",
    ] {
        let body = page(&format!("{target}&export=json"), 200);
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["matched"], 0);
    }
    db.execute("UPDATE objects SET object_name='=1+2' WHERE id='x'", [])
        .unwrap();
    assert!(page("/trajectories?q=t0001&export=csv", 200).contains("'=1+2"));
    assert!(page("/objects?export=csv", 200).contains("'=1+2"));
    db.execute("UPDATE objects SET object_name='LEO A' WHERE id='x'", [])
        .unwrap();
    request(s, pki, true, "/screening", Some(""), 405);
    let (headers, html) = request(
        s,
        pki,
        true,
        "/screening?lang=en&theme=light&color=04-solar-storm",
        None,
        200,
    );
    for h in [
        "__Host-ss_lang=en",
        "; Secure",
        "HttpOnly",
        "cache-control: no-store",
        "content-security-policy:",
        "referrer-policy: no-referrer",
    ] {
        assert!(headers.contains(h), "{h}")
    }
    assert!(html.contains("LEO A") && html.contains("No jobs") && html.contains("?page=2"));
    assert_eq!(html.matches("href=\"/trajectories/").count(), 20);
    assert!(!html.contains("LEO B"));
    for path in [
        "/sky.css",
        "/globals.css",
        "/vi-tokens.css",
        "/04-solar-storm.css",
    ] {
        let (headers, css) = request(s, pki, true, path, None, 200);
        assert!(headers.contains("text/css") && css.len() > 100)
    }
    let (code, _, html) = send(
        s,
        pki,
        true,
        "/conjunctions",
        "GET",
        "",
        "Cookie: ss_lang=fr; __Host-ss_lang=ar; __Host-ss_theme=light\r\n",
    );
    assert_eq!(code, 200);
    assert!(
        html.contains("dir=\"rtl\"")
            && html.contains("data-theme=\"light\"")
            && html.contains("/conjunctions/e")
            && !html.contains("/conjunctions/hidden")
    );
    // Optional local layout review of synthetic pages. No production database or files.
    if let Some(root) = std::env::var_os("SS_TEST_WORKSPACE_PREVIEW") {
        let dir = PathBuf::from(root);
        std::fs::create_dir(&dir).unwrap();
        for path in [
            "globals.css",
            "vi-tokens.css",
            "sky.css",
            "01-electric-orbit.css",
        ] {
            std::fs::write(dir.join(path), page(&format!("/{path}"), 200)).unwrap();
        }
        for (name, path) in [
            ("screening", "/screening"),
            ("cdm", "/cdms/b?lang=ar"),
            ("published", "/published"),
            ("cluster", "/published/3"),
            ("history", "/conjunctions/e"),
        ] {
            std::fs::write(
                dir.join(format!("{name}.html")),
                page(path, 200)
                    .replace("rel=\"stylesheet\" href=\"/", "rel=\"stylesheet\" href=\""),
            )
            .unwrap();
        }
    }
    let event = page("/conjunctions/e", 200);
    assert!(event.contains("/cdms/a") && event.contains("/cdms/b") && !event.contains("/cdms/c"));
    let messages = page("/cdms", 200);
    assert!(!messages.contains("/cdms/c") && messages.contains("/cdms/b"));
    let message = page("/cdms/a?lang=en", 200);
    for v in [
        "Collision probability<bdi>—",
        "1451234567890000000",
        "/conjunctions/e",
        "/api/v1/cdm/a?format=kvn",
    ] {
        assert!(message.contains(v), "{v}")
    }
    db.execute_batch("UPDATE cdms SET probability_of_collision=0,object1_name='<img>' WHERE id='a';
    INSERT INTO screening_jobs(id,trajectory_id,status,created_at,seq) VALUES('w','t0001','pending','t',1);").unwrap();
    let message = page("/cdms/a?lang=en", 200);
    assert!(
        message.contains("Collision probability<bdi>0")
            && message.contains("&lt;img&gt;")
            && !message.contains("<img>")
    );
    let progress = page("/trajectories/t0001?lang=en", 200);
    assert!(progress.contains("Queued") && !progress.contains("/cdms/a"));
    db.execute_batch(
        "UPDATE trajectories SET screened_status='screened' WHERE id='t0001';
    UPDATE screening_jobs SET status='completed' WHERE id='w';",
    )
    .unwrap();
    let complete = page("/trajectories/t0001?lang=en", 200);
    assert!(
        complete.contains("Completed")
            && complete.contains("/cdms/a")
            && !complete.contains("/cdms/c")
    );
    db.execute_batch("UPDATE credentials SET operator_id='other'")
        .unwrap();
    page("/trajectories/t0001", 404);
    assert!(page("/cdms/c?lang=en", 200).contains("Hypothetical"));
    assert!(!page("/conjunctions/e", 200).contains("/cdms/c"));
    db.execute_batch("UPDATE credentials SET revoked_at='t'")
        .unwrap();
    page("/cdms/c", 403);
    db.execute_batch(
        "UPDATE credentials SET operator_id='mine',revoked_at=NULL;
    UPDATE cdms SET file_json='{}' WHERE id='b';
    UPDATE cdms SET probability_of_collision=NULL,object1_name='X' WHERE id='a';
    DELETE FROM screening_jobs WHERE id='w';
    UPDATE trajectories SET screened_status='not_screened' WHERE id='t0001';",
    )
    .unwrap();
}
