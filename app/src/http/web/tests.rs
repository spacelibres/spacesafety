use super::*;
fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../../public.sql")).unwrap();
    db
}
#[test]
fn complete_locales() {
    let db = fixture();
    assert_eq!(LANGS.len(), 22);
    for (lang, w) in LANGS.iter() {
        assert_eq!(
            w.keys().collect::<Vec<_>>(),
            LANGS["en"].keys().collect::<Vec<_>>()
        );
        assert!(w.values().all(|v| !v.is_empty()));
        for path in ["/", "/catalogue", "/screening/socrates"] {
            let args = Words::from([("lang".into(), lang.clone())]);
            let p = Page::parse(path, &args, "").unwrap();
            let html = p.shell(p.render(&db).unwrap());
            assert!(html.contains(&format!("lang=\"{lang}\"")));
            assert_eq!(
                html.contains("dir=\"rtl\""),
                matches!(lang.as_str(), "ar" | "he" | "fa")
            );
            assert!(!html.contains("<script"));
            assert!(html.contains("<span>Space</span><span>Safety</span>"));
        }
    }
}
#[test]
fn read_only_and_escaped() {
    let db = fixture();
    db.execute_batch("INSERT INTO sl_index VALUES(1,'<script>'); INSERT INTO observation_feed VALUES('radio',1,1,'[{\"at\":1000,\"name\":\"A&B\"}]'); INSERT INTO socrates_event(norad1,norad2,name1,name2,tca,min_range_km,rel_speed_kms,fetched_at) VALUES(1,2,'A','B','2099-01-01T00:00:00Z',0.123,2,'t');PRAGMA query_only=ON;").unwrap();
    let args = lists::Query::parse("q=%3Cscript%3E&lang=en").unwrap().0;
    let mut p = Page::parse(
        "/catalogue",
        &args,
        "ss_theme=light; ss_color=04-solar-storm",
    )
    .unwrap();
    let html = p.shell(p.render(&db).unwrap());
    assert!(!html.contains("<script>"));
    for expected in [
        "NORAD 1",
        "&lt;script&gt;",
        "04-solar-storm.css",
        "data-theme=\"light\"",
    ] {
        assert!(html.contains(expected))
    }
    p.path = "/";
    let home = p.render(&db).unwrap();
    for expected in ["A&amp;B", "0.123 km", &p.t("sky.older")] {
        assert!(home.contains(expected))
    }
    assert!(Page::parse("/", &lists::Query::parse("page=0").unwrap().0, "").is_err());
    assert_eq!(
        route(&Method::POST, &"/".parse().unwrap(), "")
            .unwrap()
            .status(),
        405
    );
    assert_eq!(
        route(&Method::GET, &"/api/v1/object".parse().unwrap(), "")
            .unwrap()
            .status(),
        404
    );
}
