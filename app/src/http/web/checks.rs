//! On-demand status only. No upstream calls or diagnostic strings.
use super::safety::stamp;
use super::*;
use spacesafety_catalogue::assessment::{
    SyncState,
    feeds::{FeedCheck, FeedGroup},
};
use std::fmt::Write;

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
    }
}
fn attention(c: &FeedCheck) -> bool {
    c.state != SyncState::Current || c.failure_after_confirmation.is_some()
}

impl Page<'_> {
    pub(super) fn checks(&self, db: &Connection) -> Api<String> {
        let at = store::now_ms().map_err(|_| Failure::internal())?;
        let feeds = FeedCheck::read(db, at).map_err(|_| Failure::internal())?;
        let count = feeds.iter().filter(|c| attention(c)).count();
        let t = |k| self.t(k);
        let mut out = format!(
            r#"<section class="sky-wrap feed-checks"><h1>{}</h1><p>{}</p><strong>{} <bdi>{count} / {}</bdi></strong>"#,
            t("sky.sync"),
            t("scene.checks"),
            t("safety.review"),
            feeds.len()
        );
        for (group, name) in [
            (FeedGroup::Safety, t("safety.title")),
            (FeedGroup::Orbit, t("cat.orbit")),
            (FeedGroup::SupGp, "SupGP".to_owned()),
            (FeedGroup::Catalogue, "SATCAT".to_owned()),
            (FeedGroup::Environment, t("env.title")),
            (FeedGroup::Population, t("launch.title")),
        ] {
            let mut list: Vec<_> = feeds.iter().filter(|c| c.group == group).collect();
            list.sort_by_key(|c| !attention(c));
            let n = list.iter().filter(|c| attention(c)).count();
            let mark = if n > 0 { "△" } else { "✓" };
            write!(
                out,
                r#"<details class="sky-item"><summary>{name} <bdi>{mark} {n} / {}</bdi></summary>"#,
                list.len()
            )
            .unwrap();
            for c in list {
                let label = match c.state {
                    SyncState::Current => format!("✓ {}", t("safety.checked")),
                    SyncState::Stale => t("env.stale"),
                    SyncState::Unconfirmed => t("safety.unresolved"),
                };
                let time = c.confirmed.map(stamp).unwrap_or_default();
                write!(out,r#"<div class="sky-line"><strong><bdi>{}</bdi></strong><span>{label} {time} · <bdi>{} min</bdi></span>"#,c.label,c.limit_minutes).unwrap();
                if let Some(failed) = c.failure_after_confirmation {
                    write!(out, "<span>△ {} {}</span>", t("ops.failed"), stamp(failed)).unwrap();
                }
                out.push_str("</div>");
            }
            out.push_str("</details>");
        }
        out.push_str("</section>");
        Ok(out)
    }
}
