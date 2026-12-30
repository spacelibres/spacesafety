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
#[test]
fn operator_evidence() {
    let db = super::super::tests::fixture();
    db.execute_batch(
        "INSERT INTO ct_satcat(norad,name) VALUES(42,'Public');
        CREATE TABLE space_track_satcat(norad_id,sat_name,inclination_deg,updated_at);
        INSERT INTO space_track_satcat VALUES(42,'A<script>',0,'<stamp>');
        CREATE TABLE keeptrack_object(norad_id,name,purpose);
        INSERT INTO keeptrack_object VALUES(42,'B','<private>');
        ALTER TABLE keeptrack_object ADD COLUMN length_m;
        ALTER TABLE keeptrack_object ADD COLUMN diameter_m;
        UPDATE keeptrack_object SET length_m=2.8,diameter_m=0.2;
        CREATE TABLE object_launch_info(norad_id,length_m,diameter_m);
        INSERT INTO object_launch_info VALUES(42,0.2,2.8);
        CREATE TABLE discos_objects(norad_id,mass,mission);
        INSERT INTO discos_objects VALUES(42,80,'Research');
        ALTER TABLE discos_objects ADD COLUMN name;
        CREATE TABLE sb_reference(norad_id,comspoc_id,name);
        INSERT INTO sb_reference VALUES(42,'uid','C');
        ALTER TABLE space_track_satcat ADD COLUMN launch;
        UPDATE space_track_satcat SET launch='2020-02-29';
        ALTER TABLE sb_reference ADD COLUMN launch_date;
        ALTER TABLE sb_reference ADD COLUMN inclination_deg;
        UPDATE sb_reference SET launch_date='2/29/2020 12:00:00 AM',inclination_deg='0.00';
        CREATE TABLE object_physics(norad_id,adopted_mass_kg,hbr_mean_m);
        INSERT INTO object_physics VALUES(42,5,5);
        PRAGMA query_only=ON;",
    )
    .unwrap();
    let tx = db.unchecked_transaction().unwrap();
    for lang in LANGS.keys() {
        let args = Words::from([
            ("lang".into(), lang.clone()),
            ("evidence".into(), "1".into()),
        ]);
        let p = Page::parse("/catalogue/42", &args, "").unwrap();
        let public = p.render(&tx).unwrap();
        assert!(!public.contains("private") && !public.contains("evidence=1"));
        let html = p.workspace(&tx, "owner").unwrap();
        assert!(html.contains("Space-Track → ESA DISCOS"));
        assert!(!public.contains("Space-Track → ESA DISCOS"));
        assert!(html.contains(&p.t("safety.unresolved")));
        for needle in [
            "&lt;private&gt;",
            "A&lt;script&gt;",
            "&lt;stamp&gt;",
            "Space-Track",
            "Spacebook",
            "ESA DISCOS",
            "KeepTrack",
            "Research",
            "0 °",
            "placeholder",
            "space_track_satcat.sat_name",
            &p.t("cat.evidence"),
            &p.t("cat.priority"),
            &p.t("cat.paired"),
            &p.t("cat.orbitRow"),
            &p.t("cat.axes"),
            &p.t("cat.review"),
            &p.t("cat.native"),
            &p.t("cat.filled"),
            &p.t("cat.extended"),
            &p.t("cat.bySite"),
            &p.t("cat.viewHint"),
            &p.t("cat.missing"),
            r##"href="#claim-name-1""##,
            r##"href="#claim-inclination_deg-0""##,
            &p.t("cat.day"),
            &p.t("cat.number"),
        ] {
            assert!(html.contains(needle), "{lang} {needle}");
        }
        assert!(!html.contains("<script>"));
        assert!(html.find("≠ ").unwrap() < html.find("Research").unwrap());
        assert!(html.find("≠ ").unwrap() < html.find("≈ ").unwrap());
        assert!(
            !public.contains("≈ ")
                && !public.contains("catalogue-sites")
                && !public.contains("#claim-")
        );
    }
    assert!(!tx.is_autocommit());
}

#[test]
fn isolated_site() {
    let db = super::super::tests::fixture();
    db.execute_batch(
        "CREATE TABLE keeptrack_object(norad_id,name);
        INSERT INTO keeptrack_object VALUES(42,'A'),(42,'B');
        CREATE TABLE space_track_satcat(norad_id,sat_name);
        INSERT INTO space_track_satcat VALUES(42,'C');",
    )
    .unwrap();
    let args = Words::from([("evidence".into(), "1".into())]);
    let page = Page::parse("/catalogue/42", &args, "").unwrap();
    let html = page.workspace(&db, "owner").unwrap();
    assert!(html.contains(&page.t("cat.isolated")));
    assert_eq!(html.matches(&page.t("cat.absent")).count(), 2);
    assert_eq!(html.matches("href=\"#claim-").count(), 2);
}
#[test]
#[ignore = "requires local four-source projections"]
fn observed_evidence() {
    let db = database(false).unwrap();
    let args = Words::from([("evidence".into(), "1".into())]);
    for id in [25544, 20580, 44714, 1, 37367] {
        let path = format!("/catalogue/{id}");
        let page = Page::parse(&path, &args, "").unwrap();
        let html = page.workspace(&db, "owner").unwrap();
        let report = crate::catalogue_object::run(&[id.to_string()]).unwrap();
        assert_eq!(
            html.contains("CelesTrak SATCAT NEA"),
            report["public_orbit_reference"]["data_status"] == "NEA"
        );
        let fields = report["fields"].as_object().unwrap();
        assert_eq!(
            html.matches(r#"<details class="sky-item">"#).count(),
            fields.len()
        );
        let mut expected = std::collections::BTreeMap::new();
        for site in report["enrichment"]["providers"]
            .as_object()
            .unwrap()
            .values()
        {
            for group in ["native", "filled", "extended"] {
                for (key, index) in site[group].as_object().unwrap() {
                    let target = format!("claim-{key}-{index}");
                    assert_eq!(html.matches(&format!(r#"id="{target}""#)).count(), 1);
                    *expected.entry(target).or_insert(0usize) += 1;
                }
            }
        }
        assert_eq!(
            html.matches("href=\"#claim-").count(),
            expected.values().sum::<usize>()
        );
        for (target, n) in expected {
            assert_eq!(html.matches(&format!(r##"href="#{target}""##)).count(), n);
        }
        let sites = report["enrichment"]["providers"].as_object().unwrap();
        assert_eq!(sites.len(), 4);
        for provider in ["space-track", "spacebook", "discos", "keeptrack"] {
            let title = format!("<strong><bdi>{}</bdi></strong></div>", source(provider));
            let card = html
                .split_once("id=\"catalogue-sites\"")
                .unwrap()
                .1
                .split_once(&title)
                .unwrap()
                .1
                .split_once("</div>")
                .unwrap()
                .0;
            let state = sites[provider]["state"].as_str().unwrap();
            for (status, label) in [
                ("present", "cat.native"),
                ("absent", "cat.absent"),
                ("quarantined", "cat.isolated"),
            ] {
                assert_eq!(
                    card.contains(&page.t(label)),
                    state == status,
                    "{id} {provider} {status}"
                );
            }
        }
        assert!(html.contains(&format!(
            "{} / {}",
            report["selected_fields"],
            report["selected_fields"].as_u64().unwrap()
                + report["enrichment"]["missing"].as_array().unwrap().len() as u64
        )));
        let mut count = 0;
        for (key, f) in fields {
            assert!(html.contains(&format!("<bdi>{key}</bdi>")));
            for e in f["evidence"].as_array().unwrap() {
                count += 1;
                for k in ["value", "path", "feed", "observed_at", "excluded"] {
                    if let Some(s) = e[k].as_str() {
                        assert!(html.contains(&esc(s)), "{id} {key} {k}");
                    }
                }
            }
        }
        assert_eq!(html.matches("<article ").count(), count);
        eprintln!(
            "{id} {} fields {count} records {} bytes",
            fields.len(),
            html.len()
        );
    }
}
#[test]
fn confirmed_link_is_operator_only() {
    let db = super::super::tests::fixture();
    db.execute_batch(
        "INSERT INTO ct_satcat(norad,name,intl) VALUES(100001,'Example','2025-123A');
    CREATE TABLE keeptrack_object(norad_id,cospar_id,purpose);
    INSERT INTO keeptrack_object VALUES(0,'2025-123A','science');
    CREATE TABLE space_track_satcat(norad_id,intl_des);
    INSERT INTO space_track_satcat VALUES(100001,'2025-123A');
    CREATE TABLE sb_reference(norad_id,cospar_id);
    INSERT INTO sb_reference VALUES(100001,'2025-123A');
    PRAGMA query_only=ON;",
    )
    .unwrap();
    let args = Words::from([("evidence".into(), "1".into())]);
    let page = Page::parse("/catalogue/100001", &args, "").unwrap();
    let html = page.workspace(&db, "owner").unwrap();
    let public = page.render(&db).unwrap();
    for s in [
        "NORAD 0 → 100001",
        "provisional_id",
        "science",
        "Space-Track + Spacebook + CelesTrak SATCAT",
    ] {
        assert!(html.contains(s) && !public.contains(s), "{s}");
    }
}

#[test]
fn union_search() {
    let db = super::super::tests::fixture();
    db.execute_batch("CREATE TABLE sb_reference(norad_id,name,cospar_id);
CREATE TABLE keeptrack_object(norad_id,name,cospar_id);
WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<21)
INSERT INTO sb_reference SELECT i,'A&B<script>', '2025-123A' FROM n;
INSERT INTO keeptrack_object VALUES(1,'UNKNOWN','2025-123A'),(2,'disputed','2024-002A'),(0,'pending',NULL),(99,'Only KT',NULL);
PRAGMA query_only=ON;").unwrap();
    let show = |q: &str, p: &str, lang: &str| {
        let args = Words::from([
            ("q".into(), q.into()),
            ("page".into(), p.into()),
            ("evidence".into(), "1".into()),
            ("lang".into(), lang.into()),
        ]);
        let page = Page::parse("/browse", &args, "").unwrap();
        page.workspace(&db, "owner").unwrap()
    };
    let first = show("a&b", "1", "zh-CN");
    assert!(
        first.contains("四站联合编目 · 21")
            && first.contains("page=2&amp;q=a%26b")
            && first.contains("身份待核，未合并")
    );
    assert_eq!(first.matches("<article ").count(), 20);
    assert!(first.contains("A&amp;B&lt;script&gt;") && !first.contains("<script>"));
    assert_eq!(show("A&B", "2", "en").matches("<article ").count(), 1);
    assert_eq!(show("", "1", "en").matches("/catalogue/1?").count(), 1);
    assert!(show("2025-123a", "1", "en").contains("NORAD 1 ·"));
    assert!(show("99", "1", "en").contains("Only KT"));
    let literal = show("<script>", "1", "en");
    assert!(literal.contains("&lt;script&gt;") && !literal.contains("<script>"));
    for q in ["0", "pending", "%", "<missing>"] {
        assert!(!show(q, "1", "en").contains("<article "));
    }
    for lang in LANGS.keys() {
        let html = show("1", "1", lang);
        assert!(
            html.contains("/catalogue/1?evidence=1")
                && !html.contains("UNKNOWN")
                && !html.contains("cat.union")
        );
    }
}

#[test]
#[ignore = "requires local four-source projections"]
fn observed_union() {
    let db = database(false).unwrap();
    let args = Words::from([
        ("evidence".into(), "1".into()),
        ("q".into(), "81008".into()),
    ]);
    for path in ["/browse", "/catalogue/81008"] {
        let page = Page::parse(path, &args, "").unwrap();
        let html = page.workspace(&db, "owner").unwrap();
        assert!(html.contains("81008 - Analyst Sat"));
        if path == "/browse" {
            assert!(html.contains("/catalogue/81008?evidence=1"));
            assert!(!page.render(&db).unwrap().contains("81008 - Analyst Sat"));
        } else {
            assert_eq!(page.render(&db).unwrap_err().0, 404);
        }
    }
    let (total, items) = crate::catalogue_object::search::search(&db, None, "", 1).unwrap();
    assert_eq!(items.len(), 20);
    eprintln!("Union {total} objects");
}
