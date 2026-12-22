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
