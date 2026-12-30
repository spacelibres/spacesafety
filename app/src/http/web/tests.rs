use super::*;
pub(super) fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../../public.sql")).unwrap();
    db
}
#[test]
fn target_route_rejects_invalid_ids() {
    for path in [
        "/catalogue/0/safety",
        "/catalogue/-2/safety",
        "/catalogue/1000000000/safety",
        "/catalogue/1/safety/",
        "/catalogue/1",
    ] {
        assert_eq!(safety::target_id(path), None);
    }
    assert_eq!(
        safety::target_id("/catalogue/999999999/safety"),
        Some(999999999)
    );
}
#[test]
fn catalogue_map_matches_all_pages_and_scopes() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE public_index(norad INTEGER PRIMARY KEY, name);
        WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<30)
        INSERT INTO public_index SELECT n,'FLEET '||n FROM seq;
        UPDATE public_index SET name='FLEET 23%' WHERE norad=1;
        CREATE TABLE ct_gp(norad INTEGER PRIMARY KEY,name);
        INSERT INTO ct_gp VALUES (8,'FLEET 8');
        CREATE VIEW ct_all_gp AS SELECT * FROM ct_gp UNION ALL SELECT 9,'FLEET 9';
        CREATE TABLE itc_origins(norad_id,trajectory_id);
        CREATE TABLE trajectories(id,end_at,uploaded_at,file_format,upload_type);
        INSERT INTO itc_origins VALUES(4,'a'),(4,'b'),(5,'c'),(6,'d');
        INSERT INTO trajectories VALUES('a',1,1,'itc','definitive'),('b',2,2,'itc','definitive'),('c',2,2,'ocm','definitive'),('d',2,2,'itc','predictive');").unwrap();
    let search = |q: &str, tracked: &str| {
        let args = Words::from([
            ("page".into(), "2".into()),
            ("q".into(), q.into()),
            ("tracked".into(), tracked.into()),
        ]);
        Page::parse("/catalogue", &args, "")
            .unwrap()
            .catalogue_ids(&db)
            .unwrap()
    };
    assert_eq!(search("fleet", ""), (1..=30).collect::<Vec<_>>());
    assert_eq!(search("23", ""), [23, 1]);
    assert_eq!(search("%", ""), [1]);
    assert!(search("' OR 1=1 --", "").is_empty());
    assert_eq!(search("fleet", "gp"), [8, 9]);
    assert_eq!(search("fleet", "1"), [4]);
    assert!(search("23", "1").is_empty());
}

#[test]
fn safety_missing_data_and_html() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE sb_reference(norad_id INTEGER PRIMARY KEY, name);
        INSERT INTO sb_reference VALUES (1,'UNKNOWN'),(2,'2 - Analyst Sat'),(3,'3 - Analyst Sat');",
    )
    .unwrap();
    db.execute_batch("CREATE TABLE ct_satcat(norad INTEGER PRIMARY KEY,name,kind,center,orbit_type,decay,perigee,apogee,intl);
      INSERT INTO ct_satcat VALUES(1,'<test>','PAY','EA','ORB',NULL,400,410,'2020-001A');
      CREATE TABLE space_track_cdm_public(cdm_id,sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency);
      INSERT INTO space_track_cdm_public VALUES(1,1,2,strftime('%Y-%m-%dT%H:%M:%SZ','now','+1 hour'),0.5,strftime('%Y-%m-%dT%H:%M:%SZ','now','-25 hours'),0.00001,1);
      CREATE TABLE space_track_tip(norad_id,msg_epoch,decay_epoch,window_min);
      INSERT INTO space_track_tip VALUES(2,strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 hour'),strftime('%Y-%m-%dT%H:%M:%SZ','now','+30 minutes'),30);").unwrap();
    for lang in LANGS.keys() {
        let args = Words::from([("lang".into(), lang.clone())]);
        let page = Page::parse("/", &args, "").unwrap();
        assert!(page.all_gp);
        let single = Page::parse("/catalogue/2/safety", &args, "")
            .unwrap()
            .render(&db)
            .unwrap();
        assert!(single.contains("TCA &gt; TIP × 1"));
        assert!(
            single.contains(&page.t("safety.positionSpread"))
                && single.contains(&page.t("safety.positionNote"))
        );
        assert!(single.contains("SGP4 · TEME") && !single.contains("<details open>"));
        assert!(single.contains(&page.t("entry.window")));
        assert!(single.contains("Space-Track CDM · 1") && single.contains("500 m"));
        assert!(
            single.contains("href=\"/catalogue/1\"") && single.contains(&page.t("safety.overlap"))
        );
        assert!(single.contains(&page.t("sky.unavailable")) && single.contains("0.00100%"));
        assert!(page.target_shield(Some(2)).contains("/catalogue/2/safety"));
        let (badge, html) = page.safety(&db);
        assert!(
            badge.contains(&page.t("safety.checked"))
                && html.contains(&page.t("safety.latestMessage"))
        );
        let preview =
            spacesafety_catalogue::assessment::scene_preview(&db, store::now_ms().unwrap())
                .unwrap();
        let initial = page.scene("globe".into(), Some(&preview));
        assert!(initial.contains("data-analysts='[2]'"));
        assert!(initial.contains(r#"data-panel="entry" data-count="?""#));
        assert!(initial.contains("TIP ≤24 h · 1") && initial.contains("TCA "));
        assert!(initial.contains(&page.t("safety.emergency")));
        assert!(initial.contains("Kp —") && initial.contains("GOES —"));
        assert!(initial.contains(&page.t("scene.sole").replace("{source}", "Spacebook")));
        assert!(initial.contains(&page.t("scene.providerNote")));
        assert!(single.contains(&format!("Spacebook · {}", page.t("scene.analyst"))));
        assert!(initial.contains(r#"data-marker-label="Space-Track CDM""#));
        assert!(initial.contains(r#"id="missing-tool" type="button" hidden"#));
        assert!(initial.contains(&page.t("scene.unplaced")));
        assert!(initial.contains(r#"id="unplaced" data-view="missing" hidden"#));
        assert!(initial.contains("data-stale="));
        assert!(
            initial.contains("data-markers='[[1,2]]'") && initial.contains("<strong>1</strong>")
        );
        assert!(!initial.contains("data-topic=") && !initial.contains("id=\"tip-panel\""));
        let (snapshot, overview) = page.safety_sections(&db, true).unwrap();
        assert!(snapshot.contains("data-encounter=\"cdm\" data-ids='[1,2]'"));
        assert!(snapshot.contains(r#"data-position-set="tip-day" data-ids='[2]'"#));
        assert!(snapshot.contains(r#"data-tip-count="?""#));
        assert!(!badge.contains("data-ids="));
        // The CDM window and epoch controls share a disclosure style.
        assert!(!snapshot.contains("data-encounter=\"epoch-"));
        let head = overview.split("<template").next().unwrap();
        assert_eq!(head.matches("data-open=").count(), 7);
        assert!(
            head.contains("data-open=\"weather\"")
                && overview.contains("data-topic=\"weather\"")
                && overview.contains(&page.t("safety.weatherNote"))
        );
        assert!(!head.contains("leo-event") && !head.contains("data-locate"));
        assert!(head.contains("<bdi>—</bdi>") && head.contains(&page.t("safety.soon")));
        assert_eq!(overview.matches("<template data-topic=").count(), 5);
        assert_eq!(overview.matches("</template>").count(), 5);
        assert!(overview.contains("id=\"cdm-0\"") && overview.contains("id=\"leo-soc\""));
        assert!(!overview.contains("id=\"leo-tip\"") && !overview.contains("/globe?view=leo"));
        assert!(!html.contains("<template") && html.contains("id=\"leo-tip\""));
        assert!(badge.contains("data-tip=\"2\"") && badge.contains("data-tip-point"));
        assert!(badge.contains("<strong>1</strong>") && html.contains("leo-check"));
        assert!(badge.contains("data-point=\"1\"") && badge.contains("data-point=\"2\""));
        assert!(badge.contains("href=\"#cdm-0\"") && html.contains("id=\"cdm-0\""));
        assert!(badge.contains(&page.t("safety.mapNote")) && !badge.contains("<test>"));
        assert_eq!(html.matches("data-locate=").count(), 1);
        assert_eq!(html.matches("data-band=").count(), 20);
        assert!(html.contains("data-band=\"400\" data-total=\"1\""));
        assert!(
            badge.contains("data-encounter=\"cdm\"")
                && badge.contains(&format!("{} 2", page.t("entry.objects")))
        );
        assert!(!badge.contains("data-encounter=\"matched\""));
        assert!(badge.contains("data-gap-layer") && badge.contains("data-source=\"cdm\" data-gap"));
        assert!(
            html.contains("Spacebook · <bdi>#2</bdi>") && single.contains(&page.t("safety.noFit"))
        );
        assert!(
            html.contains("&lt;test&gt;")
                && html.contains("leo-age")
                && html.contains(&page.t("safety.verify"))
        );
        assert!(html.contains(&page.t("sky.unavailable")));
    }
}
#[test]
fn overview_preserves_confirmed_zero_and_unknown() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE ct_satcat(norad INTEGER PRIMARY KEY,name,kind,center,orbit_type,decay,perigee,apogee,intl);
    INSERT INTO ct_satcat VALUES(1,'A','PAY','EA','ORB',NULL,400,410,'2020-001A');
    CREATE TABLE space_track_cdm_public(cdm_id,sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency);
    CREATE TABLE socrates_event(norad1,norad2,tca,min_range_km,rel_speed_kms);
    CREATE TABLE source_fetches(source_id,finished_at,status);
    INSERT INTO source_fetches VALUES('public-socrates',strftime('%Y-%m-%dT%H:%M:%SZ','now','-5 minutes'),'ok');").unwrap();
    let args = Words::new();
    let page = Page::parse("/", &args, "").unwrap();
    let (_, html) = page.safety_view(&db, true);
    let tile = |id: &str| {
        html.split(&format!("data-open=\"{id}\""))
            .nth(1)
            .unwrap()
            .split("</button>")
            .next()
            .unwrap()
    };
    assert!(tile("soc").contains("<bdi>0</bdi>"));
    assert!(tile("cdm").contains("<bdi>—</bdi>"));
    assert!(!html.contains("class=\"leo-match\""));
    db.execute_batch("INSERT INTO source_fetches VALUES('space-track-cdm-public',strftime('%Y-%m-%dT%H:%M:%SZ','now','-5 minutes'),'ok');").unwrap();
    let (_, html) = page.safety_view(&db, true);
    assert!(html.contains("<bdi>0 / 0 CDM</bdi>"));
    assert!(html.contains("data-topic=\"compare\""));
    db.execute_batch("INSERT INTO space_track_cdm_public VALUES(1,1,2,strftime('%Y-%m-%dT%H:%M:%SZ','now','+1 hour'),0.1,NULL,NULL,0);
    INSERT INTO socrates_event VALUES(2,1,strftime('%Y-%m-%dT%H:%M:%SZ','now','+1 hour'),2.5,2);").unwrap();
    db.execute_batch("CREATE TABLE keeptrack_conjunction(sat1_norad,sat2_norad,tca,min_range_km,fetched_at);
    CREATE TABLE ct_iridium(norad,intl);
    INSERT INTO ct_iridium VALUES(3,'1997-051ABB');
    INSERT INTO ct_satcat VALUES(3,'IR','DEB','EA','ORB',NULL,705,720,'1997-051ABB');
    INSERT INTO keeptrack_conjunction SELECT norad2,norad1,tca,min_range_km,strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 hour') FROM socrates_event;
    CREATE TABLE ct_gp(norad,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar);
    INSERT INTO ct_gp VALUES(1,'2020-001A',strftime('%Y-%m-%dT%H:%M:%SZ','now','-36 hours'),15.1,0.0001,90.,0.,0.,90.,0,0.);").unwrap();
    for lang in LANGS.keys() {
        let args = Words::from([("lang".into(), lang.clone())]);
        let p = Page::parse("/", &args, "").unwrap();
        let (badge, html) = p.safety_sections(&db, true).unwrap();
        assert!(badge.contains(r#"data-encounter="epoch-delayed" data-ids='[1]'"#));
        assert!(!badge.contains("data-encounter=\"provider-"));
        assert!(badge.contains(r#"data-encounter="epoch-unknown" data-ids='[2]'"#));
        assert!(badge.contains(&p.t("safety.sharedGaps")));
        assert!(badge.contains(&p.t("safety.gapReview")));
        for key in ["cdm-6h", "cdm-24h", "cdm-gaps"] {
            assert!(badge.contains(&format!(r#"data-encounter="{key}" data-ids='[1,2]'"#)));
        }
        assert!(badge.contains(r#"href="/catalogue/2/safety""#));
        assert!(badge.contains(r#"data-name="IRIDIUM 33 · ≥2""#));
        assert!(badge.contains(r#"data-encounter="debris-1997-051-all" data-ids='[3]'"#));
        assert!(badge.contains(r#"data-encounter="debris-1997-051-review" data-ids='[]'"#));
        assert!(html.contains("<bdi>0 / 1 CDM</bdi>"));
        assert!(
            html.contains(&p.t("safety.digest"))
                && html.contains("KeepTrack · ")
                && html.contains("<bdi>1 / 1</bdi>")
        );
        assert!(html.contains("data-open=\"compare\"") && html.contains(&p.t("compare.note")));
        assert!(html.contains("href=\"#cdm-0\"") && html.contains(&p.t("compare.filtered")));
        assert!(
            p.target_safety(&db, 1)
                .unwrap()
                .contains(&p.t("compare.filtered"))
        );
    }
    db.execute_batch("UPDATE ct_gp SET epoch=strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 hour');
        CREATE TABLE sb_omm AS SELECT * FROM ct_gp;
        UPDATE sb_omm SET anomaly=91;
        INSERT INTO sb_omm SELECT 2,'2020-002A',epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar FROM ct_gp;").unwrap();
    for lang in LANGS.keys() {
        let args = Words::from([("lang".into(), lang.clone())]);
        let p = Page::parse("/", &args, "").unwrap();
        let (badge, _) = p.safety_sections(&db, true).unwrap();
        assert!(badge.contains(r#"data-encounter="provider-multiple" data-ids='[1]'"#));
        assert!(badge.contains(r#"data-encounter="position-compared" data-ids='[1]'"#));
        assert!(badge.contains(r#"data-encounter="position-none" data-ids='[2]'"#));
        assert!(badge.contains(r#"data-encounter="peak-1" data-ids='[1]'"#));
        assert!(badge.contains(&p.t("safety.positionNote")));
        let scan = spacesafety_catalogue::assessment::LeoPositions::read(
            &db,
            crate::store::now_ms().unwrap(),
        )
        .unwrap();
        let global = p.leo_positions(&scan);
        assert_eq!(global.matches(r#"data-position-set="peak-1""#).count(), 2);
        assert!(!global.contains("data-encounter"));
        assert!(global.contains("GP + SupGP ≤24 h") && global.contains("GP ≤7 d"));
        assert!(badge.contains(r#"data-encounter="provider-book" data-ids='[2]'"#));
        assert!(!badge.contains("data-encounter=\"provider-track\""));
        assert!(badge.contains(&p.t("scene.providerNote")));
    }
}
#[test]
fn local_map_all_languages_and_offsets() {
    use spacesafety_catalogue::assessment::sweep::{Approach, Batch, Coverage};
    use spacesafety_gp::chrono::{DateTime, Duration, Utc};
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE ct_satcat(norad INTEGER PRIMARY KEY,name,kind,center,orbit_type,decay,perigee,apogee,intl);
    INSERT INTO ct_satcat VALUES(1,'<one>','PAY','EA','ORB',NULL,400,410,'2020-001A'),(2,'two','PAY','EA','ORB',NULL,405,410,'2020-001B');").unwrap();
    let t = DateTime::<Utc>::from_timestamp_millis(store::now_ms().unwrap()).unwrap();
    let mut batch = Batch {
        updated: None,
        start: t,
        until: t + Duration::hours(1),
        coverage: Coverage {
            total: 2,
            screened: 2,
            celestrak: 1,
            spacebook: 1,
            ..Default::default()
        },
        cdm_available: false,
        socrates_available: true,
        events: (1..=11)
            .map(|i| Approach {
                ids: [1, 2],
                epochs: [t; 2],
                sources: ["ct_gp".into(), "sb_omm".into()],
                tca: t + Duration::minutes(i),
                miss_km: 0.9,
                speed_km_s: 3.,
                altitude_km: 402.,
                cdm: false,
                socrates: i == 1,
            })
            .collect(),
    };
    let mut second = batch.events[0].clone();
    second.sources[0] = "supgp".into();
    batch.updated = Some(spacesafety_catalogue::assessment::sweep::UpdatedPass {
        replaced: 1,
        chord_candidates: 1,
        events: vec![second],
    });
    batch.save(&mut db).unwrap();
    let preview =
        spacesafety_catalogue::assessment::scene_preview(&db, store::now_ms().unwrap()).unwrap();
    assert!(preview.cdm.is_none());
    assert_eq!(preview.marker_pairs.len(), 11);
    assert_eq!(
        preview.marker_source,
        Some(spacesafety_catalogue::assessment::MarkerSource::Local)
    );
    for lang in LANGS.keys() {
        let args = Words::from([("lang".into(), lang.clone())]);
        let page = Page::parse("/", &args, "").unwrap();
        let (badge, html) = page.safety(&db);
        assert_eq!(badge.matches("data-point=").count(), 22);
        let single = page.target_safety(&db, 2).unwrap();
        assert_eq!(single.matches("SGP4 ±120 s").count(), 10);
        assert!(single.contains("10 / 11") && single.contains(&page.t("globe.missing")));
        let pay = page.t("launch.payload");
        assert!(html.contains(&format!(r##"href="#gp-0">{pay} × {pay} <bdi>11</bdi>"##)));
        assert!(badge.contains(&format!("{pay} × {pay}")));
        assert!(
            html.contains(&page.t("safety.bothPasses"))
                && html.contains(&page.t("safety.updatedPass"))
        );
        assert_eq!(html.matches("class=\"gp-counts\"").count(), 1);
        assert!(html.contains(&page.t("safety.noFit")));
        assert!(badge.contains("href=\"#gp-10\"") && badge.contains("data-layer-start=\"0\""));
        assert!(html.contains("id=\"gp-10\"") && html.contains("data-locate=\"10\""));
        assert!(html.contains("&lt;one&gt;") && !badge.contains("<one>"));
        assert!(html.contains(&page.t("cat.epoch")) && html.contains(&page.t("safety.unmatched")));
    }
    db.execute_batch("CREATE TABLE space_track_cdm_public(cdm_id,sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency);
    INSERT INTO space_track_cdm_public VALUES(1,1,2,strftime('%Y-%m-%dT%H:%M:%SZ','now','+1 hour'),0.5,strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 hour'),0.00001,1);").unwrap();
    let (badge, html) = Page::parse("/", &Words::new(), "").unwrap().safety(&db);
    assert!(badge.contains("data-layer-start=\"1\"") && badge.contains("href=\"#cdm-0\""));
    assert!(
        badge.contains("data-encounter=\"shared\"")
            && badge.contains("data-encounter=\"distinct\"")
    );
    assert!(!badge.contains("data-encounter=\"triple\""));
    assert_eq!(html.matches("data-locate=").count(), 12);
    assert!(html.contains("data-locate=\"11\""));
    db.execute_batch(
        "CREATE TABLE socrates_event(norad1,norad2,tca,min_range_km,rel_speed_kms);
    INSERT INTO socrates_event VALUES(2,1,strftime('%Y-%m-%dT%H:%M:%SZ','now','+1 hour'),0.5,2);",
    )
    .unwrap();
    let args = Words::new();
    let page = Page::parse("/", &args, "").unwrap();
    let (badge, html) = page.safety_view(&db, true);
    assert!(badge.contains(r#"data-review="12" data-source="soc""#));
    assert!(badge.contains(r#"data-layer-start="12""#));
    assert!(badge.contains(r##"href="#soc-0""##) && html.contains(r#"id="soc-0""#));
    assert!(html.contains(r#"data-scene-pair="[1,2]""#));
    assert!(html.contains(r#"href="/screening/socrates""#));
    assert!(page.pair_control([1, 1]).is_empty() && page.pair_control([0, 2]).is_empty());
}
#[test]
fn encounter_routes() {
    use spacesafety_catalogue::assessment::ParticipantGroup;
    for (key, group) in [
        ("distinct", ParticipantGroup::Distinct),
        ("shared", ParticipantGroup::Shared),
        ("triple", ParticipantGroup::Triple),
    ] {
        let path = format!("/encounters/{key}");
        assert_eq!(scene::participants(&path), Some(group));
        assert_eq!(scene::participants(&format!("{path}/")), None);
        assert_eq!(scene::encounter(&path), None);
    }
    use spacesafety_catalogue::assessment::LayerSource::*;
    for (key, source) in [
        ("cdm", Cdm),
        ("socrates", Socrates),
        ("matched", Matched),
        ("local", Local),
    ] {
        assert_eq!(
            scene::encounter(&format!("/encounters/{key}")),
            Some(source)
        )
    }
    for path in [
        "/encounters/",
        "/encounters/cdm/",
        "/encounters/all",
        "/encounters/../local",
    ] {
        assert_eq!(scene::encounter(path), None)
    }
}
#[test]
fn valid_band_routes() {
    for n in (0..2000).step_by(100) {
        assert_eq!(scene::band(&format!("/bands/{n}")), Some((n, None)));
        for suffix in [
            "recent",
            "delayed",
            "old",
            "unavailable",
            "celestrak",
            "track",
            "book",
            "multiple",
        ] {
            assert!(
                matches!(scene::band(&format!("/bands/{n}/{suffix}")), Some((k,Some(_))) if k==n)
            );
        }
    }
    for p in [
        "/bands/800/old/",
        "/bands/300/missing",
        "/bands/400/multiple/track",
        "/bands/400/Book",
        "/bands/42",
        "/bands/2000",
        "/bands/-100",
        "/bands/0100",
        "/bands/100/",
        "/bands/+100",
    ] {
        assert_eq!(scene::band(p), None);
    }
}
#[test]
fn scene_tools_in_every_language() {
    for lang in LANGS.keys() {
        let args = Words::from([("lang".into(), lang.clone())]);
        let page = Page::parse("/", &args, "").unwrap();
        let html = page.scene("globe".into(), None);
        assert!(html.contains(&format!("/scene/safety?lang={lang}")));
        assert!(html.contains(&format!("/scene/positions?lang={lang}")));
        assert!(!html.contains("data-position-set="));
        assert!(
            html.contains("id=\"scene-refresh\"")
                && html.contains(&page.t("scene.clearRefresh"))
                && html.contains(&page.t("env.stale"))
        );
        assert!(html.contains(&format!("data-build=\"{}\"", env!("CARGO_PKG_VERSION"))));
        assert!(html.contains("data-markers='[]'") && html.contains(&page.t("scene.retry")));
        assert!(!html.contains("data-topic=") && !html.contains("id=\"review-map\""));
        let nav = html.split_once(r#"<nav class="scene-tools""#).unwrap().1;
        let tools = nav.split_once("</nav>").unwrap().0;
        assert_eq!(tools.matches("aria-haspopup=\"dialog\"").count(), 12);
        assert!(html.contains(&format!(
            r#"id="missing-tool" type="button" hidden aria-label="{}" aria-haspopup="dialog""#,
            page.t("scene.unplaced")
        )));
        assert!(html.contains("data-panel=\"bands\"") && html.contains(&page.t("safety.bands")));
        assert!(html.contains(&page.t("scene.close")));
        assert!(html.contains(&page.t("scene.back")) && html.contains("id=\"scene-back\" hidden"));
        assert!(html.contains(&page.t("safety.title")));
        assert!(html.contains("data-panel=\"/observations\""));
        assert!(html.contains("class=\"target-shield\" hidden"));
        assert!(!html.contains("sky-hero") && !html.contains("<iframe"));
    }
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
        for path in [
            "/",
            "/catalogue",
            "/observations",
            "/globe",
            "/statistics",
            "/browse",
            "/models",
            "/screening/socrates",
            "/reentry",
            "/environment",
            "/launches",
        ] {
            let args = Words::from([("lang".into(), lang.clone())]);
            let p = Page::parse(path, &args, "").unwrap();
            let html = p.shell(p.render(&db).unwrap());
            assert!(html.contains(concat!("/sky.css?v=", env!("CARGO_PKG_VERSION"))));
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
fn navigation_uses_selected_vi_in_every_locale() {
    assert_eq!(COLORS.len(), 6);
    for lang in LANGS.keys() {
        for (id, css) in COLORS {
            let path = format!("/{id}.css");
            assert!(stylesheet(&path).is_some());
            for theme in ["dark", "light"] {
                let args = Words::from([
                    ("lang".into(), lang.clone()),
                    ("color".into(), id.into()),
                    ("theme".into(), theme.into()),
                ]);
                let html = Page::parse("/", &args, "").unwrap().shell(String::new());
                assert!(html.contains(&format!(r#"data-theme="{theme}""#)));
                assert!(html.contains(&format!(r#"href="{path}""#)));
                assert!(css.contains(&format!(r#"[data-theme="{theme}"]"#)));
                let brand = html
                    .split_once(r#"class="sky-logo""#)
                    .unwrap()
                    .1
                    .split_once("</a>")
                    .unwrap()
                    .0;
                assert!(brand.contains(include_str!("icon.svg")));
                assert!(brand.contains(r#"<bdi class="sky-wordmark" dir="ltr"><span>Space</span><span>Safety</span></bdi>"#));
                assert!(!brand.to_ascii_lowercase().contains("spacelibre"));
            }
        }
    }
}
#[test]
fn read_only_and_escaped() {
    let db = fixture();
    db.execute_batch("INSERT INTO sl_index VALUES(1,'<script>'); INSERT INTO observation_feed VALUES('radio',1,1,'[{\"id\":11,\"station\":7,\"frames\":3,\"norad\":25544,\"at\":1000,\"name\":\"A&B\"}]'); INSERT INTO socrates_event(norad1,norad2,name1,name2,tca,min_range_km,rel_speed_kms,fetched_at) VALUES(1,2,'A','B','2099-01-01T00:00:00Z',0.123,2,'t');PRAGMA query_only=ON;").unwrap();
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
#[test]
fn observations_with_gaps_and_failures() {
    let db = fixture();
    let args = Words::new();
    let p = Page::parse("/", &args, "").unwrap();
    db.execute_batch(
        r#"INSERT INTO observation_feed VALUES('solar',90000001,90000000,'[
    {"at":90000000,"flux":1e-7,"satellite":19},
    {"at":89940000,"flux":1e-7,"satellite":19},
    {"at":89820000,"flux":1e-7,"satellite":19},
    {"at":89760000,"flux":1e-7,"satellite":18},
    {"at":90000001,"flux":9e-7,"satellite":18},
    {"at":3600000,"flux":9e-7,"satellite":18}]');
    INSERT INTO observation_feed VALUES('radio',200,200,'bad');"#,
    )
    .unwrap();
    let html = p.observations(&db, 90000001).unwrap();
    for expected in [
        &p.t("sky.failed"),
        &p.t("sky.missing"),
        "100.00 nW/m²",
        "GOES-19 · 0.1–0.8 nm",
        "SatNOGS · CC BY-SA",
        "M600.00,50.00l0,0L599.58,50.00M598.75,50.00l0,0M598.33,50.00",
    ] {
        assert!(html.contains(expected), "{expected}")
    }
    assert!(!html.contains(&p.t("sky.older")));
    assert!(!html.contains("NaN"));
    let old = p.observations(&db, 176400000).unwrap();
    assert!(old.contains(&p.t("sky.older")) && !old.contains("obs-plot"));
}
#[test]
fn radio_cap_and_fallback() {
    let db = fixture();
    let rows: Vec<_> = (1..=30)
        .map(|n| json!({"id":n,"at":1000,"norad":42,"name":"","frames":9,"station":2}))
        .collect();
    db.execute(
        "INSERT INTO observation_feed VALUES('radio',1,1,?)",
        [serde_json::to_string(&rows).unwrap()],
    )
    .unwrap();
    for lang in LANGS.keys() {
        let args = Words::from([("lang".into(), lang.clone())]);
        let p = Page::parse("/", &args, "").unwrap();
        let html = p.observations(&db, 1801000).unwrap();
        assert_eq!(html.matches("NORAD 42").count(), 26);
        assert!(!html.contains("{count}"));
        assert!(!html.contains(&p.t("sky.failed")));
        assert!(!html.contains(&p.t("sky.older")));
        assert!(html.contains(&p.counted("sky.records", 25)));
    }
}
#[test]
fn completed_pairs_are_unordered_and_missing_is_not_zero() {
    let db = fixture();
    let args = Words::new();
    let p = Page::parse("/", &args, "").unwrap();
    let missing = p.render(&db).unwrap();
    assert!(!missing.contains(&p.counted("sky.events", 0)));
    db.execute_batch("CREATE TABLE screening_jobs(trajectory_id,against_trajectory_id,status);
    INSERT INTO screening_jobs VALUES ('a','b','completed'),('b','a','completed'),('a','c','running'),('a',NULL,'completed'),('x','z','completed');
    CREATE TABLE events(id);").unwrap();
    let html = p.render(&db).unwrap();
    assert!(html.contains(&p.counted("sky.pairs", 2)));
    assert!(html.contains(&p.counted("sky.events", 0)));
}
#[test]
fn history_preserves_scope_and_time_filter() {
    let db = fixture();
    db.execute_batch(
        "INSERT INTO socrates_meta VALUES('scope','sample'),('source_last_modified','<time>');
    WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<21)
    INSERT INTO socrates_event(norad1,norad2,name1,name2,tca,min_range_km,rel_speed_kms,fetched_at)
    SELECT i,50,'A','B','2000-01-01T00:00:00.000Z',0.0002,1,'t' FROM ids;",
    )
    .unwrap();
    let args = Words::new();
    let p = Page::parse("/screening/socrates", &args, "").unwrap();
    assert!(!p.render(&db).unwrap().contains("0.2 m"));
    let args = Words::from([("upcoming".into(), "0".into())]);
    let p = Page::parse("/screening/socrates", &args, "").unwrap();
    let html = p.shell(p.render(&db).unwrap());
    assert_eq!(html.matches("0.2 m").count(), 20);
    assert_eq!(html.matches("data-scene-pair=").count(), 20);
    assert!(html.contains(r#"data-scene-pair="[20,50]""#));
    assert!(html.contains(r#"href="/catalogue/50""#));
    for expected in [
        &p.t("sky.sample"),
        "&lt;time&gt;",
        "upcoming=0&amp;page=2",
        "name=\"upcoming\" value=\"0\"",
    ] {
        assert!(html.contains(expected))
    }
}
#[test]
fn public_tracks_only_and_catalogue_filters() {
    let db = fixture();
    db.execute_batch("CREATE TABLE trajectories(id,start_at,end_at,uploaded_at,file_format,upload_type,point_count);
CREATE TABLE itc_origins(trajectory_id,norad_id,epoch,received_at);
INSERT INTO trajectories VALUES('old','t','1','t','itc','definitive',7),('new','t','2','t','itc','definitive',7),('private','t','4','t','itc','definitive',7),('blocked','t','3','t','ocm','definitive',7),('plan','t','5','t','itc','proposed',7);
INSERT INTO itc_origins VALUES('old',1,'t',1),('new',1,'t',2),('blocked',1,'t',3),('plan',1,'t',5);
INSERT INTO sl_index VALUES(1,'A&B'),(2,'OTHER');
INSERT INTO ct_gp(norad,name,epoch,motion) VALUES(3,'GP-X','t',15); PRAGMA query_only=ON;").unwrap();
    let args = lists::Query::parse("tracked=1&view=list&q=A%26B")
        .unwrap()
        .0;
    let p = Page::parse("/catalogue", &args, "").unwrap();
    let html = p.render(&db).unwrap();
    assert_eq!(html.matches("/trajectories/").count(), 1);
    assert!(
        html.contains("/trajectories/new")
            && html.contains("sky-cards compact")
            && html.contains("A&amp;B")
    );
    assert!(!html.contains("OTHER"));
    for id in ["private", "blocked", "plan", "absent", "../new", "new%2F"] {
        assert_eq!(p.trajectory(&db, id).unwrap_err().0, 404);
        let path = format!("/replay/{id}");
        if replay::id(&path).is_some() {
            assert_eq!(
                Page::parse(&path, &args, "")
                    .unwrap()
                    .render(&db)
                    .unwrap_err()
                    .0,
                404
            );
        }
    }
    let detail = p.trajectory(&db, "new").unwrap();
    assert!(detail.contains(&p.t("sky.unavailable")));
    let args = lists::Query::parse("tracked=gp").unwrap().0;
    let gp = Page::parse("/catalogue", &args, "")
        .unwrap()
        .render(&db)
        .unwrap();
    assert!(gp.contains("GP-X") && gp.contains("15 rev/d") && !gp.contains("A&amp;B"));
}
#[test]
fn workspace_is_separate_and_translated() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(crate::screening_schema::SCHEMA).unwrap();
    for path in [
        "/screening",
        "/conjunctions",
        "/cdms",
        "/cdms/c",
        "/conjunctions/e",
    ] {
        assert_eq!(
            route(&Method::GET, &path.parse().unwrap(), "")
                .unwrap()
                .status(),
            404
        );
    }
    for lang in LANGS.keys() {
        let args = Words::from([("lang".into(), lang.clone())]);
        for path in ["/screening", "/conjunctions", "/cdms"] {
            let p = Page::parse(path, &args, "").unwrap();
            let html = p.layout(p.workspace(&db, "a&b").unwrap(), true);
            assert!(html.contains(&p.t("ops.empty")) && html.contains("a&amp;b"));
            assert!(!html.contains("/catalogue"));
        }
    }
}
#[test]
#[ignore = "requires local ITC observations"]
fn observed_workspace() {
    let mut db = database(false).unwrap();
    let tx = db.transaction().unwrap();
    let mut query=tx.prepare("SELECT t.id,t.operator_id FROM trajectories t JOIN itc_origins i ON t.id=i.trajectory_id ORDER BY t.id LIMIT 8").unwrap();
    let args = Words::new();
    let mut n = 0;
    for row in query
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
    {
        let (id, owner) = row.unwrap();
        let path = format!("/trajectories/{id}");
        let p = Page::parse(&path, &args, "").unwrap();
        let snapshot = screening::snapshot(&tx, &id, &owner).unwrap();
        let html = p.workspace(&tx, &owner).unwrap();
        assert!(html.contains("viewBox=\"0 0 720 200\""));
        assert!(html.contains(&p.t(&format!("ops.{}", snapshot.state))));
        if snapshot.jobs.total == 0 {
            assert!(!html.contains("0 / 0"))
        } else {
            assert!(html.contains(&format!(
                "{} / {}",
                snapshot.jobs.completed, snapshot.jobs.total
            )));
        }
        assert_eq!(p.workspace(&tx, "not-the-owner").unwrap_err().0, 404);
        n += 1;
    }
    assert!(n > 0);
    println!("verified {n} observed screening pages");
}
#[test]
fn owned_trends_and_historical_read_only() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(crate::screening_schema::SCHEMA).unwrap();
    db.execute_batch(
        "CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT NOT NULL);",
    )
    .unwrap();
    for format in ["oem", "ocm", "utc", "nasa", "jspoc"] {
        db.execute("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,seq,companion_id)
        VALUES(?1,'x','mine','definitive','operator_ephemeris',?1,'2025-01-01T00:00:00Z','2025-01-01T00:05:00Z',6,'t','t',1,'missing')",[format]).unwrap();
        db.execute(
            "INSERT INTO trajectory_files VALUES(?,?)",
            [format, &crate::feeds::tests::fixture(format)],
        )
        .unwrap();
    }
    db.execute_batch(
        "UPDATE trajectories SET state_source='spacex_optical' WHERE id='utc';
    UPDATE trajectories SET point_count=7 WHERE id='nasa'; PRAGMA query_only=ON;",
    )
    .unwrap();
    let before = db.total_changes();
    for format in ["oem", "ocm", "utc", "nasa", "jspoc"] {
        let path = format!("/trajectories/{format}");
        let args = Words::from([("metric".into(), "Inc".into())]);
        let p = Page::parse(&path, &args, "").unwrap();
        let html = p.workspace(&db, "mine").unwrap();
        assert_eq!(
            html.contains("viewBox=\"0 0 720 200\""),
            matches!(format, "oem" | "ocm" | "jspoc"),
            "{format}"
        );
        assert!(!html.contains("CCSDS_"));
        assert_eq!(p.workspace(&db, "other").unwrap_err().0, 404);
        assert!(crate::feeds::owned_samples(&db, format, "other").is_err());
        if format == "utc" {
            assert!(!html.contains("reference_frame=original"))
        }
    }
    assert_eq!(db.total_changes(), before);
}
#[test]
fn oversized_workspace_export_is_not_truncated() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(crate::screening_schema::SCHEMA).unwrap();
    db.execute_batch("WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<5001)
      INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,uploaded_at,created_at,seq)
      SELECT 't'||i,'x','mine','definitive','operator_ephemeris','oem','t','t',i FROM n").unwrap();
    let args = Words::new();
    let p = Page::parse("/screening", &args, "").unwrap();
    assert_eq!(p.attachment(&db, "mine", "csv").unwrap_err().0, 413);
    assert!(p.attachment(&db, "other", "json").is_ok());
}
#[test]
fn published_boundaries_and_time_axis() {
    let db = Connection::open_in_memory().unwrap();
    let args = Words::new();
    let p = Page::parse("/published", &args, "").unwrap();
    assert!(
        p.workspace(&db, "mine")
            .unwrap()
            .contains(&p.t("sky.unavailable"))
    );
    assert!(matches!(
        p.attachment(&db, "mine", "csv"),
        Err(Failure(503, ..))
    ));
    db.execute_batch("CREATE TABLE space_track_cdm_public(cdm_id TEXT PRIMARY KEY,created TEXT,tca TEXT,pc REAL,min_range_km REAL,sat1_norad INTEGER,sat1_name TEXT,sat2_norad INTEGER,sat2_name TEXT);
INSERT INTO space_track_cdm_public VALUES
('m1','2025-01-01T00:00:00Z','2025-01-01T03:00:00Z',0,0,1,'A',2,'B'),
('m2','2025-01-01T01:00:00Z','2025-01-01T03:01:00Z',NULL,1,2,'B',1,'A'),
('m3','2025-01-01T02:00:00Z','2025-01-01T03:02:00Z',0.01,2,1,'A',2,'B'),
('m4','2025-01-01T02:10:00Z','2025-01-01T03:03:00.001Z',1.1,3,1,'A',2,'B')").unwrap();
    let detail = Page::parse("/published/m2", &args, "")
        .unwrap()
        .workspace(&db, "mine")
        .unwrap();
    assert!(
        detail.contains("3.00 → 1.03 h")
            && detail.contains("3 / 3")
            && !detail.contains("/published/m4")
    );
    assert_eq!(detail.matches("<circle ").count(), 5);
    db.execute_batch(
        "UPDATE space_track_cdm_public SET sat2_norad=NULL WHERE cdm_id IN ('m1','m2')",
    )
    .unwrap();
    let unpaired = Page::parse("/published/m2", &args, "")
        .unwrap()
        .workspace(&db, "mine")
        .unwrap();
    assert!(unpaired.contains("1 / 1") && !unpaired.contains("/published/m1"));
    db.execute_batch(
        "UPDATE space_track_cdm_public SET sat2_norad=3-sat1_norad WHERE sat2_norad IS NULL",
    )
    .unwrap();
    let list = p.workspace(&db, "mine").unwrap();
    assert!(
        list.contains("/published/m3")
            && list.contains("/published/m4")
            && !list.contains("/published/m2")
    );
    let future = Words::from([("upcoming".into(), "1".into())]);
    assert!(
        Page::parse("/published", &future, "")
            .unwrap()
            .workspace(&db, "mine")
            .unwrap()
            .contains(&p.t("ops.empty"))
    );
}

#[test]
fn directory_and_fleet() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE operators(id,name,email,phone,max_objects);
    INSERT INTO operators VALUES('own','Acme <Ops>','z<mail>',NULL,0),('z','Zenith','a@example.org','000',9);
    CREATE TABLE objects(id,object_name,operator_id,norad_id,hard_body_radius,alive,maneuverability);
    WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<21)
    INSERT INTO objects SELECT 'id&'||i,printf('LEO %02d',i),'own',nullif(i,1),0,1,0 FROM seq;
    CREATE TABLE trajectories(operator_id,state_source);
    CREATE TABLE master_object(norad_id PRIMARY KEY,cospar_id,object_class,country,mass_kg,cross_section_avg_m2,manufacturer);
    INSERT INTO master_object VALUES(2,'2026-001B','<payload>','EX',0,NULL,'test');
    INSERT INTO trajectories VALUES('own','operator_ephemeris'),('own','spacex_optical'); PRAGMA query_only=ON;").unwrap();
    let render = |path: &str, params: &[(&str, &str)]| {
        let a = params
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let p = Page::parse(path, &a, "").unwrap();
        p.layout(p.workspace(&db, "own").unwrap(), true)
    };
    let list = render("/operators", &[("q", "acme")]);
    assert!(
        list.contains("&lt;Ops&gt;") && list.contains("&lt;mail&gt;") && !list.contains("Zenith")
    );
    for (sort, dir) in [("maxObjects", "desc"), ("email", "asc")] {
        let html = render("/operators", &[("sort", sort), ("dir", dir)]);
        assert!(html.find("Zenith").unwrap() < html.find("Acme").unwrap());
    }
    let first = render("/operators/own", &[("q", "LEO")]);
    assert!(first.contains("0 m") && first.contains("—") && first.contains("?page=2&amp;q=LEO"));
    assert_eq!(first.matches("/trajectories?q=id%26").count(), 20);
    let second = render("/operators/own", &[("page", "2")]);
    assert!(second.contains("LEO 21") && !second.contains("LEO 01"));
    for sort in [
        "country",
        "objectClass",
        "operatorName",
        "objectName",
        "noradId",
        "maneuverability",
        "alive",
    ] {
        let html = render(
            "/objects",
            &[
                ("sort", sort),
                ("dir", "asc"),
                ("alive", "true"),
                ("name", "LEO"),
            ],
        );
        assert!(html.contains("&lt;payload&gt;") && html.contains("href=\"/objects/id%262\""));
        assert_eq!(html.matches("href=\"/objects/id%26").count(), 20);
        assert!(html.contains(&format!(
            "?page=2&amp;q=LEO&amp;alive=true&amp;sort={sort}&amp;dir=asc"
        )));
    }
    assert!(!render("/objects", &[("alive", "false")]).contains("LEO 01"));
    for lang in LANGS.keys() {
        for path in ["/operators", "/operators/own", "/objects"] {
            let html = render(path, &[("lang", lang)]);
            assert!(html.contains(&format!("lang=\"{lang}\"")) && !html.contains("<script"));
            if let Ok(dir) = std::env::var("SS_FLEET_PREVIEW")
                && path != "/objects"
            {
                let file = format!(
                    "{}-{}.html",
                    lang,
                    if path.ends_with("own") {
                        "fleet"
                    } else {
                        "list"
                    }
                );
                std::fs::write(std::path::Path::new(&dir).join(file), html).unwrap();
            }
        }
    }
}

#[test]
#[ignore = "requires local ITC observations"]
fn observed_fleet() {
    let mut db = database(false).unwrap();
    let tx = db.transaction().unwrap();
    let owner:String=tx.query_row("SELECT operator_id FROM trajectories WHERE id IN (SELECT trajectory_id FROM itc_origins) LIMIT 1",[],|r|r.get(0)).unwrap();
    let path = format!(
        "/operators/{}",
        percent_encoding::utf8_percent_encode(&owner, percent_encoding::NON_ALPHANUMERIC)
    );
    let args = Words::new();
    let page = Page::parse(&path, &args, "").unwrap();
    let html = page.workspace(&tx, &owner).unwrap();
    let count: i64 = tx
        .query_row(
            "SELECT count(*) FROM objects WHERE operator_id=?1",
            [&owner],
            |r| r.get(0),
        )
        .unwrap();
    assert!(count > 0);
    assert_eq!(
        html.matches("/trajectories?q=").count(),
        count.min(20) as usize
    );
    assert!(
        !page
            .workspace(&tx, "other-owner")
            .unwrap()
            .contains("/trajectories?q=")
    );
}

#[test]
#[ignore = "requires local ITC observations"]
fn observed_registered_objects() {
    let mut db = database(false).unwrap();
    let tx = db.transaction().unwrap();
    let (owner,id):(String,String)=tx.query_row("SELECT operator_id,object_id FROM trajectories WHERE id IN (SELECT trajectory_id FROM itc_origins) LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    let path = format!(
        "/objects/{}",
        percent_encoding::utf8_percent_encode(&id, percent_encoding::NON_ALPHANUMERIC)
    );
    let count: i64 = tx
        .query_row(
            "SELECT count(*) FROM trajectories WHERE operator_id=?1 AND object_id=?2",
            rusqlite::params![owner, id],
            |r| r.get(0),
        )
        .unwrap();
    for lang in LANGS.keys() {
        let args = Words::from([("lang".into(), lang.clone())]);
        let p = Page::parse(&path, &args, "").unwrap();
        assert!(
            p.workspace(&tx, &owner)
                .unwrap()
                .contains(&format!("{} · {count}", p.t("obj.tracks")))
        );
    }
    let comparison = Words::from([("section".into(), "compare".into())]);
    let cmp = Page::parse(&path, &comparison, "").unwrap();
    let html = cmp.workspace(&tx, &owner).unwrap();
    if count == 1 {
        assert!(html.contains(&cmp.t("cmp.need")) && !html.contains("RMS"));
    }
    assert_eq!(cmp.workspace(&tx, "other-owner").unwrap_err().0, 404);
    let args = Words::from([("section".into(), "tracks".into())]);
    let p = Page::parse(&path, &args, "").unwrap();
    assert_eq!(
        p.workspace(&tx, &owner)
            .unwrap()
            .matches("href=\"/trajectories/")
            .count(),
        count.min(20) as usize
    );
    assert_eq!(p.workspace(&tx, "other-owner").unwrap_err().0, 404);
}

#[test]
#[ignore = "requires local ITC observations"]
fn observed_comparison_grid() {
    use spacesafety::accuracy::Comparison;
    let mut db = database(false).unwrap();
    let tx = db.transaction().unwrap();
    let (owner,id):(String,String)=tx.query_row("SELECT operator_id,id FROM trajectories WHERE id IN (SELECT trajectory_id FROM itc_origins) LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    let points = crate::feeds::owned_samples(&tx, &id, &owner).unwrap();
    assert!(points.len() > 4);
    // One source, intentionally staggered grids. This checks interpolation, not forecast skill.
    let horizon_ms = points[2].epoch_ms - points[0].epoch_ms;
    let options = Comparison {
        horizon_ms,
        max_gap_ms: points[3].epoch_ms - points[1].epoch_ms,
    };
    let sparse = [points[0], points[1], points[3]];
    let result = options.evaluate(&points, [&points[..4], &sparse]).unwrap();
    let exact = result.evaluations[0].difference.unwrap();
    assert_eq!(exact.error_m, [0.; 3]);
    let interp = result.evaluations[1].difference.unwrap();
    assert!(interp.prediction_interpolated && !interp.reference_interpolated);
    let f = (points[2].epoch_ms - points[1].epoch_ms) as f64 / options.max_gap_ms as f64;
    let expected = spacesafety::propagation::norm(std::array::from_fn(|i| {
        points[1].state.r[i] * (1. - f) + points[3].state.r[i] * f - points[2].state.r[i]
    })) * 1000.;
    assert!((spacesafety::propagation::norm(interp.error_m) - expected).abs() < 1e-7);
}
