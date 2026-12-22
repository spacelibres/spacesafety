use super::*;
fn render(path: &str, lang: &str) -> Api<String> {
    let args = Words::from([("lang".to_owned(), lang.to_owned())]);
    Page::parse(path, &args, "")?.documentation(false)
}
#[test]
fn all_topics() {
    for lang in LANGS.keys() {
        let html = render("/docs", lang).unwrap();
        assert_eq!(
            html.contains(&LANGS[lang]["docs.fallback"]),
            !matches!(lang.as_str(), "en" | "zh-CN")
        );
    }
    for zh in [true, false] {
        let lang = if zh { "zh-CN" } else { "en" };
        let mut count = 0;
        for s in &NAV.sections {
            let index = render(&format!("/docs/{}", s.id), lang).unwrap();
            for a in &s.pages {
                count += 1;
                let path = format!("/docs/{}/{}", s.id, a.slug);
                assert!(index.contains(&path));
                let html = render(&path, lang).unwrap();
                assert_eq!(html, render(&format!("/docs/{}", a.slug), lang).unwrap());
                assert!(html.contains("<h1>"));
                if matches!(a.slug.as_str(), "quick-start" | "trajectories") {
                    verify_upload_policy(&html, zh);
                }
                for event in Parser::new(article(&a.slug, zh).unwrap()) {
                    if let Event::Start(Tag::Link { dest_url, .. }) = event {
                        assert!(linked(&dest_url), "{dest_url}");
                    }
                }
            }
        }
        assert_eq!(count, 14);
        let index = render("/docs/api", lang).unwrap();
        assert_eq!(API.endpoints.len(), 27);
        let mut methods = std::collections::BTreeSet::new();
        for e in &API.endpoints {
            assert!(methods.insert((&e.method, &e.path)));
            assert_eq!(e.extension, e.section == "extension");
        }
        assert_eq!(
            index.matches("href=\"/docs/api/").count(),
            API.endpoints.len()
        );
        for e in &API.endpoints {
            let path = format!("/docs/api/{}", e.slug);
            assert!(index.contains(&path));
            let html = render(&path, lang).unwrap();
            assert!(html.contains(&esc(&e.path)));
            for f in e.params.iter().chain(&e.body) {
                assert!(html.contains(&f.desc.label(zh)))
            }
            for r in &e.responses {
                assert!(html.contains(&r.meaning.label(zh)))
            }
            if e.slug == "upload-a-trajectory" {
                verify_upload_policy(&html, zh);
            }
        }
    }
}
#[test]
fn boundaries() {
    for path in [
        "/docs/../README.md",
        "/docs/api/unknown",
        "/docs/start/events",
        "/docs/api/quick-start",
        "/docs//quick-start",
        "/docs/start/quick-start/x",
    ] {
        assert!(resolve(path).is_err(), "{path}");
    }
    let html = markdown(
        "<script>alert(1)</script>\n\n[unsafe](javascript:alert) ![image](https://invalid.example)",
    );
    for forbidden in ["<script", "javascript:", "<img", "invalid.example"] {
        assert!(!html.contains(forbidden))
    }
}
fn verify_upload_policy(html: &str, zh: bool) {
    assert!(html.contains("OCM") && html.contains("HTTP 400"));
    for term in if zh {
        ["拒绝", "仅供读取"]
    } else {
        ["reject", "read-only"]
    } {
        assert!(html.contains(term));
    }
}
