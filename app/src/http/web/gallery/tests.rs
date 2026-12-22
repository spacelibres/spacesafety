use super::*;

#[test]
fn filtered_gallery() {
    let db = super::super::tests::fixture();
    db.execute_batch("CREATE TABLE model_asset(id,source,name,filename,size_bytes,local_path,local_preview);
        WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<21)
        INSERT INTO model_asset SELECT 'nasa:'||n,'nasa-github','<ISS>','iss.glb',1024,NULL,NULL FROM ids;
        INSERT INTO model_asset VALUES('private','spacebook','PRIVATE','secret.glb',0,NULL,NULL);
        PRAGMA query_only=ON").unwrap();
    let args = lists::Query::parse("source=nasa-github&q=%3CISS%3E")
        .unwrap()
        .0;
    let p = Page::parse("/models", &args, "").unwrap();
    let html = p.shell(p.render(&db).unwrap());
    assert_eq!(html.matches("<article").count(), 20);
    assert!(
        html.contains("&lt;ISS&gt;")
            && html.contains("page=2&amp;source=nasa-github&amp;q=%3CISS%3E")
    );
    assert!(!html.contains("PRIVATE") && !html.contains("<ISS>") && !html.contains("<img"));
    let args = lists::Query::parse("page=2").unwrap().0;
    let p = Page::parse("/models", &args, "").unwrap();
    assert_eq!(p.render(&db).unwrap().matches("<article").count(), 1);
    let args = lists::Query::parse("source=spacebook").unwrap().0;
    let p = Page::parse("/models", &args, "").unwrap();
    assert_eq!(p.render(&db).unwrap_err().0, 400);
    assert!(p.gallery(&db, true).unwrap().contains("PRIVATE"));
    for path in [
        "match",
        "nasa/none.glb",
        "nasa/%2e%2e/a.glb",
        "spacebook/private.glb",
    ] {
        let uri = format!("/models/{path}").parse().unwrap();
        assert!(file(&db, path, &uri).is_err());
    }
}

#[test]
fn suggestions_are_local_unambiguous_payloads() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE model_asset(name,source,size_bytes,local_path);
    CREATE TABLE ct_satcat(norad INTEGER PRIMARY KEY, name,kind,decay);
    INSERT INTO ct_satcat VALUES(20580,'HST','PAY',NULL),(6,'HST','DEB',NULL),(7,'HST','PAY','2022-01-01');").unwrap();
    db.execute(
        "INSERT INTO model_asset VALUES('Hubble Space Telescope','nasa-github',1024,'nasa/a.glb')",
        [],
    )
    .unwrap();
    let args = Words::new();
    let p = Page::parse("/globe", &args, "").unwrap();
    assert!(
        p.suggest_with(&db, [20580].into_iter(), |s| Some(s.into()))
            .unwrap()
            .contains("data-object=\"20580\"")
    );
    assert!(
        p.suggest_with(&db, [6, 7].into_iter(), |s| Some(s.into()))
            .unwrap()
            .is_empty()
    );
    db.execute_batch("INSERT INTO ct_satcat VALUES(10,'HST','PAY',NULL)")
        .unwrap();
    assert!(
        p.suggest_with(&db, [20580].into_iter(), |s| Some(s.into()))
            .unwrap()
            .is_empty()
    );
    db.execute_batch(
        "DELETE FROM ct_satcat WHERE norad=10; UPDATE model_asset SET source='spacebook'",
    )
    .unwrap();
    assert!(
        p.suggest_with(&db, [20580].into_iter(), |s| Some(s.into()))
            .unwrap()
            .is_empty()
    );
}
