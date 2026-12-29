//! On-demand status only. No upstream calls or diagnostic strings.
use super::safety::stamp;
use super::*;
use spacesafety_catalogue::assessment::{
    SyncState,
    feeds::{FeedCheck, FeedGroup, PublicationFailure},
};
use std::fmt::Write;

#[test]
fn scene_counts_all_sync_gaps_and_distinguishes_primary() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE ct_satcat(norad INTEGER PRIMARY KEY,name,kind,center,orbit_type,decay,perigee,apogee,intl);
    INSERT INTO ct_satcat VALUES(1,'A','PAY','EA','ORB',NULL,400,410,'2020-001A');
    CREATE TABLE source_fetches(source_id,finished_at,status,error);").unwrap();
    let now = store::now_ms().unwrap();
    for c in FeedCheck::read(&db, now)
        .unwrap()
        .iter()
        .filter(|c| c.primary() && c.id != "public-solar")
    {
        db.execute("INSERT INTO source_fetches VALUES (?1,strftime('%Y-%m-%dT%H:%M:%SZ','now','-1 minute'),'ok',NULL)",[c.id]).unwrap();
    }
    db.execute_batch("INSERT INTO source_fetches VALUES('public-radio',strftime('%Y-%m-%dT%H:%M:%SZ','now','-5 seconds'),'failed','hidden-message'),
      ('spacebook-omm-xml',strftime('%Y-%m-%dT%H:%M:%SZ','now','-5 seconds'),'failed','storage_full'),
      ('spacebook-omm-kvn',strftime('%Y-%m-%dT%H:%M:%SZ','now','-5 seconds'),'failed','storage_failed'),
      ('space-track-decay',strftime('%Y-%m-%dT%H:%M:%SZ','now','-5 seconds'),'failed','snapshot_rejected');").unwrap();
    let snapshot =
        spacesafety_catalogue::assessment::scene_preview(&db, store::now_ms().unwrap()).unwrap();
    for lang in LANGS.keys() {
        let args = Words::from([("lang".into(), lang.clone())]);
        let p = Page::parse("/observations/checks", &args, "").unwrap();
        let scene = p.scene(String::new(), Some(&snapshot));
        assert!(scene.contains(&format!(
            r#"data-panel="info" data-count="{}""#,
            snapshot.feed_summary.as_ref().unwrap().attention
        )));
        assert!(scene.contains("38/47"));
        assert!(scene.contains("2/11") && !scene.contains("hidden-message"));
        let html = p.render(&db).unwrap();
        for key in [
            "scene.storageFull",
            "scene.storageFailed",
            "scene.snapshotRejected",
        ] {
            assert!(html.contains(&p.t(key)));
        }
        assert!(html.contains("GOES XRS · SatNOGS") && !html.contains("hidden-message"));
    }
}

#[test]
fn checks_are_localized_and_lazy() {
    let db = Connection::open_in_memory().unwrap();
    for lang in LANGS.keys() {
        let args = Words::from([("lang".into(), lang.clone())]);
        let p = Page::parse("/observations/checks", &args, "").unwrap();
        let html = p.render(&db).unwrap();
        assert!(html.contains(&p.t("scene.checks")) && html.contains("47 / 47"));
        assert_eq!(html.matches("<details").count(), 6);
        let scene = p.scene(String::new(), None);
        assert!(scene.contains(&format!("/observations/checks?lang={lang}")));
        assert!(!scene.contains("feed-checks"));
        assert!(scene.contains(r#"data-panel="info" data-count="?""#));
        assert!(html.contains("11 / 11"));
    }
}
impl Page<'_> {
    pub(super) fn checks(&self, db: &Connection) -> Api<String> {
        let at = store::now_ms().map_err(|_| Failure::internal())?;
        let feeds = FeedCheck::read(db, at).map_err(|_| Failure::internal())?;
        let count = feeds.iter().filter(|c| c.attention()).count();
        let t = |k| self.t(k);
        let mut out = format!(
            r#"<section class="sky-wrap feed-checks"><h1>{}</h1><p>{}</p><strong>{} <bdi>{count} / {}</bdi></strong>"#,
            t("sky.sync"),
            t("scene.checks"),
            t("safety.review"),
            feeds.len()
        );
        let core: Vec<_> = feeds.iter().filter(|c| c.primary()).collect();
        let issues: Vec<_> = core
            .iter()
            .filter(|c| c.attention())
            .map(|c| c.label)
            .collect();
        let _ = write!(
            out,
            "<p>{} · {} <bdi>{} / {}</bdi></p>",
            t("safety.title"),
            t("safety.review"),
            issues.len(),
            core.len()
        );
        if !issues.is_empty() {
            let _ = write!(out, "<p><bdi>{}</bdi></p>", issues.join(" · "));
        }
        for (group, name) in [
            (FeedGroup::Safety, t("safety.title")),
            (FeedGroup::Orbit, t("cat.orbit")),
            (FeedGroup::SupGp, "SupGP".to_owned()),
            (FeedGroup::Catalogue, "SATCAT".to_owned()),
            (FeedGroup::Environment, t("env.title")),
            (FeedGroup::Population, t("launch.title")),
        ] {
            let mut list: Vec<_> = feeds.iter().filter(|c| c.group == group).collect();
            list.sort_by_key(|c| (!c.attention(), !c.primary()));
            let n = list.iter().filter(|c| c.attention()).count();
            let mark = if n > 0 { "△" } else { "✓" };
            write!(
                out,
                r#"<details class="sky-item"><summary>{name} <bdi>{mark} {n} / {}</bdi></summary>"#,
                list.len()
            )
            .unwrap();
            for c in list {
                let label = match c.state {
                    SyncState::Current if c.failure_after_confirmation.is_some() => {
                        t("safety.checked")
                    }
                    SyncState::Current => format!("✓ {}", t("safety.checked")),
                    SyncState::Stale => t("env.stale"),
                    SyncState::Unconfirmed => t("safety.unresolved"),
                };
                let time = c.confirmed.map(stamp).unwrap_or_default();
                write!(out,r#"<div class="sky-line"><strong><bdi>{}</bdi></strong><span>{label} {time} · <bdi>{} min</bdi></span>"#,c.label,c.limit_minutes).unwrap();
                if let Some(reference) = &c.orbit_reference {
                    write!(out,"<span>{} · <bdi>{} / {}</bdi><small>Spacebook OMM JSON · <bdi>{} · {}</bdi></small></span>",
                        t("scene.commonNorad"),reference.shared,reference.objects,reference.json_objects,stamp(reference.json_received)).unwrap();
                }
                if let Some(failed) = c.failure_after_confirmation {
                    let reason = match c.publication_failure {
                        Some(PublicationFailure::StorageFull) => "scene.storageFull",
                        Some(PublicationFailure::StorageFailed) => "scene.storageFailed",
                        Some(PublicationFailure::SnapshotRejected) => "scene.snapshotRejected",
                        None => "ops.failed",
                    };
                    write!(out, "<span>△ {} {}</span>", t(reason), stamp(failed)).unwrap();
                }
                out.push_str("</div>");
            }
            out.push_str("</details>");
        }
        out.push_str("</section>");
        Ok(out)
    }
}
