use super::*;

#[test]
fn anonymous_catalogue() {
    for bad in [
        "",
        "0",
        "-1",
        "+1",
        "1/2",
        "1.0",
        " 1",
        "9223372036854775808",
        "%31",
    ] {
        assert_eq!(id(&format!("/catalogue/{bad}")), None);
    }
    let db = super::super::tests::fixture();
    db.execute_batch("INSERT INTO ct_satcat(norad,name,inclination,owner,period) VALUES(42,'A<script>',21,'<script>',0);
    INSERT INTO ct_gp(norad,name,inclination,epoch) VALUES(42,'B',0,'<epoch>');
    INSERT INTO sl_index VALUES(42,' ');
    INSERT INTO public_sync(feed,checked,received) VALUES('gp',2000,1000);
    CREATE TABLE catalogue_choice(broken);
    PRAGMA query_only=ON;").unwrap();
    let args = Words::from([("lang".into(), "en".into())]);
    let page = |path| Page::parse(path, &args, "").unwrap().render(&db);
    assert_eq!(page("/catalogue/999").unwrap_err().0, 404);
    assert!(
        page("/catalogue")
            .unwrap()
            .contains("href=\"/catalogue/42\"")
    );
    let html = page("/catalogue/42").unwrap();
    for label in [
        "A&lt;script&gt;",
        "&lt;epoch&gt;",
        "1970-01-01T00:00:01.000Z",
        "Fields with differences · 2 <bdi>Name / ",
        "Displayed · <bdi>CelesTrak GP</bdi><br><bdi>0.0</bdi>",
        "Compare sources · 4 / 26",
    ] {
        assert!(html.contains(label), "{label}")
    }
    assert!(!html.contains("<script") && !html.contains("Preferred source"));
    assert!(!html.contains("Starlink"));
    let d = catalogue::anonymous(&db, 42).unwrap();
    assert_eq!(
        SECTIONS
            .iter()
            .flat_map(|(_, v)| v.iter().map(|x| x.0))
            .collect::<std::collections::BTreeSet<_>>(),
        d.fields.keys().copied().collect()
    );
    for lang in LANGS.keys() {
        let a = Words::from([("lang".into(), lang.clone())]);
        let p = Page::parse("/catalogue/42", &a, "").unwrap();
        assert_eq!(p.render(&db).unwrap().matches("<article").count(), 26)
    }
}
#[test]
#[ignore = "requires local SATCAT, GP and Starlink"]
fn observed_sources() {
    let mut db = database(false).unwrap();
    let tx = db.transaction().unwrap();
    for filter in [
        "m.norad IS NOT NULL",
        "m.norad IS NULL AND upper(s.name) NOT LIKE '%STARLINK%'",
    ] {
        let n:i64=tx.query_row(&format!("SELECT g.norad FROM ct_gp g JOIN ct_satcat s USING(norad) LEFT JOIN sl_index m USING(norad) WHERE {filter} ORDER BY g.norad LIMIT 1"),[],|r|r.get(0)).unwrap();
        let path = format!("/catalogue/{n}");
        let args = Words::new();
        let p = Page::parse(&path, &args, "").unwrap();
        let html = p.render(&tx).unwrap();
        let data = catalogue::anonymous(&tx, n).unwrap();
        assert_eq!(
            present(&data.fields["name"].values["manifest"]),
            filter.contains("IS NOT NULL")
        );
        assert!(present(&data.gp_epoch) && html.contains(&display(&data.gp_epoch)));
        assert!(html.contains(&display(&data.fields["name"].value)));
        eprintln!("NORAD {n} {}", data.fields["name"].value);
    }
}
