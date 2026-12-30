//! Scene actions and accessible labels are rendered by Rust.
use super::*;
use spacesafety_catalogue::assessment::{EpochAge, RecentProvider};
use std::fmt::Write;
pub(super) fn participants(
    path: &str,
) -> Option<spacesafety_catalogue::assessment::ParticipantGroup> {
    use spacesafety_catalogue::assessment::ParticipantGroup::*;
    Some(match path {
        "/encounters/distinct" => Distinct,
        "/encounters/shared" => Shared,
        "/encounters/triple" => Triple,
        _ => return None,
    })
}
pub(super) fn encounter(path: &str) -> Option<spacesafety_catalogue::assessment::LayerSource> {
    use spacesafety_catalogue::assessment::LayerSource::*;
    Some(match path {
        "/encounters/cdm" => Cdm,
        "/encounters/socrates" => Socrates,
        "/encounters/matched" => Matched,
        "/encounters/local" => Local,
        _ => return None,
    })
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum BandFilter {
    Age(EpochAge),
    Provider(RecentProvider),
}
pub(super) fn band(path: &str) -> Option<(u32, Option<BandFilter>)> {
    let suffix = path.strip_prefix("/bands/")?;
    let (s, age) = match suffix.split_once('/') {
        None => (suffix, None),
        Some((s, k)) => (
            s,
            Some(match k {
                "recent" => BandFilter::Age(EpochAge::Recent),
                "delayed" => BandFilter::Age(EpochAge::Delayed),
                "old" => BandFilter::Age(EpochAge::Old),
                "unavailable" => BandFilter::Age(EpochAge::Unavailable),
                "celestrak" => BandFilter::Provider(RecentProvider::CelesTrakOnly),
                "track" => BandFilter::Provider(RecentProvider::SpaceTrackOnly),
                "book" => BandFilter::Provider(RecentProvider::SpacebookOnly),
                "multiple" => BandFilter::Provider(RecentProvider::Multiple),
                _ => return None,
            }),
        ),
    };
    let n = s.parse::<u32>().ok()?;
    (n < 2000 && n.is_multiple_of(100) && s == n.to_string()).then_some((n, age))
}
impl Page<'_> {
    pub(super) fn scene(
        &self,
        globe: String,
        preview: Option<&spacesafety_catalogue::assessment::ScenePreview>,
    ) -> String {
        let badge = preview
            .and_then(|p| p.cdm.as_ref().map(|c| self.alert_badge(c, &p.cdm_clock)))
            .unwrap_or_default();
        let markers =
            serde_json::to_string(preview.map_or(&[][..], |p| p.marker_pairs.as_slice())).unwrap();
        let lang = self.lang;
        let retry = self.t("scene.retry");
        let refresh = self.t("globe.refresh");
        let stale = self.t("env.stale");
        let clear = self.t("scene.clearRefresh");
        let build = env!("CARGO_PKG_VERSION");
        let health = preview.and_then(|p| p.feed_summary.as_ref());
        let (indicator, warnings) = match health {
            Some(h) if h.attention == 0 => (String::new(), String::new()),
            Some(h) => (
                format!(r#" data-count="{}""#, h.attention),
                format!(
                    " · {} {}/{} · {} {}/{}",
                    self.t("safety.review"),
                    h.attention,
                    h.total,
                    self.t("safety.title"),
                    h.primary_attention,
                    h.primary_total
                ),
            ),
            None => (
                r#" data-count="?""#.to_owned(),
                format!(" · {}", self.t("safety.unresolved")),
            ),
        };
        let (tip_count, tip_label) = self.tip_indicator(
            preview.and_then(|p| p.tip.as_ref()),
            preview.and_then(|p| p.tip_clock.as_ref()),
        );
        let tip_data = format!(
            r#" data-count="{tip_count}" data-heading="{}""#,
            self.t("entry.title")
        );
        let env_data = format!(r#" data-heading="{}""#, self.t("env.title"));
        let mut tools = String::new();
        for (name, key, path) in [
            (
                "/catalogue",
                "sky.satellites",
                "M17 17l5 5M18 10a8 8 0 1 1-16 0 8 8 0 1 1 16 0",
            ),
            (
                "safety",
                "safety.title",
                "M12 2l9 4v6q-1 6-9 10-8-4-9-10V6zM8 12l3 3 5-6",
            ),
            (
                "review",
                "safety.map",
                "M3 5q9 0 18 14M3 19q9 0 18-14M3 2v6M21 16v6M3 16v6M21 2v6",
            ),
            (
                "bands",
                "safety.bands",
                "M2 7l10-5 10 5-10 5zM2 12l10 5 10-5M2 17l10 5 10-5",
            ),
            ("/environment", "env.title", "M2 12h5l3-9 4 18 3-9h5"),
            (
                "/launches",
                "launch.title",
                "M8 14Q10 4 21 3q-1 11-11 13zM8 10l-5 1-1 4 5-1M14 16l-1 5-4 1 1-5M6 18l-3 3M15 9h.1",
            ),
            ("entry", "entry.title", "M20 3L9 14m0-7v7h7M2 21q10-6 20 0"),
            (
                "/observations",
                "sky.observed",
                "M8 12a4 4 0 1 0 8 0 4 4 0 1 0-8 0M6 6q-5 6 0 12M18 6q5 6 0 12M3 3q-6 9 0 18M21 3q6 9 0 18",
            ),
            (
                "/docs",
                "docs.title",
                "M12 6Q7 3 2 4v15q5-1 10 2 5-3 10-2V4q-5-1-10 2v15",
            ),
            (
                "prefs",
                "palette.global",
                "M3 6h4m4 0h10M3 12h10m4 0h4M3 18h4m4 0h10M7 4h4v4H7zM13 10h4v4h-4zM7 16h4v4H7z",
            ),
            (
                "target",
                "globe.title",
                "M12 2v5m0 10v5M2 12h5m10 0h5M4 12a8 8 0 1 0 16 0 8 8 0 1 0-16 0M12 12h.1",
            ),
            (
                "info",
                "sky.sync",
                "M12 11v6m0-10h.01M2 12a10 10 0 1 0 20 0 10 10 0 1 0-20 0",
            ),
        ] {
            let count = match name {
                "info" => indicator.as_str(),
                "entry" => tip_data.as_str(),
                "/environment" => env_data.as_str(),
                _ => "",
            };
            let label = if name == "entry" {
                tip_label.clone()
            } else if name == "/environment" {
                let mut label = self.t(key);
                if let Some(w) = preview.and_then(|p| p.last_observed.as_ref()) {
                    let _ = write!(
                        label,
                        " · Kp max {:.1} · {} UTC{}",
                        w.max_kp,
                        w.day,
                        if w.stale { " ⚠" } else { "" }
                    );
                } else {
                    label.push_str(" · Kp —");
                }
                if let Some(s) = preview.and_then(|p| p.solar_xray.as_ref()) {
                    let _ = write!(
                        label,
                        " · GOES-{} · {:.2} nW/m² · {} UTC{}",
                        s.latest.satellite,
                        s.latest.flux_w_m2 * 1e9,
                        s.latest.at.format("%Y-%m-%d %H:%M"),
                        if s.cached || s.stale { " ⚠" } else { "" }
                    );
                } else {
                    label.push_str(" · GOES —");
                }
                label
            } else if name == "info" {
                format!("{}{warnings}", self.t(key))
            } else if name == "prefs" {
                format!("{} · {}", self.t("nav.language"), self.t(key))
            } else {
                self.t(key)
            };
            let _ = write!(
                tools,
                r#"<button type="button" data-panel="{name}"{count} aria-haspopup="dialog" aria-label="{label}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="{path}"/></svg></button>"#
            );
        }
        let t = |k| self.t(k);
        let shield = self.target_shield(None);
        let unplaced = t("scene.unplaced");
        let analyst_ids =
            serde_json::to_string(&preview.and_then(|p| p.spacebook_analyst_ids.as_ref())).unwrap();
        let analyst = t("scene.analyst");
        use spacesafety_catalogue::assessment::MarkerSource;
        let marker_label = match preview.and_then(|p| p.marker_source.as_ref()) {
            Some(MarkerSource::Cdm) => "Space-Track CDM".to_owned(),
            Some(MarkerSource::Local) => t("safety.sweep"),
            None => t("safety.map"),
        };
        let missing_panel = format!(
            r#"<section id="unplaced" data-view="missing" hidden data-analysts='{analyst_ids}' data-analyst="Spacebook · {analyst}" data-future="{}" data-stale="|Δt| &gt; 7 d" data-missing="{}" data-failed="SGP4 · {}" data-unknown="{}">
<output role="status"></output><div class="map-layers"><button type="button" aria-label="{}" hidden>‹</button><select aria-label="NORAD"></select><button type="button" aria-label="{}" hidden>›</button>
<a class="target-shield" title="{safety_label}" aria-label="{safety_label}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 2 3 6v5q0 7 9 11 9-4 9-11V6zM8 12l3 3 5-6"/></svg></a></div></section>"#,
            t("globe.future"),
            t("globe.missing"),
            t("ops.failed"),
            t("safety.unresolved"),
            t("catalogue.prev"),
            t("catalogue.next"),
            safety_label = t("safety.title")
        );
        let spread = t("safety.positionSpread");
        let shown = t("globe.shown");
        let checks = format!("{}{warnings}", t("safety.checked"));
        format!(
            r#"<div id="scene" class="world-frame" data-build="{build}" data-markers='{markers}' data-marker-label="{marker_label}" data-safety="/scene/safety?lang={lang}">{globe}<nav class="scene-tools" aria-label="{}">{tools}</nav>
<button id="scene-refresh" type="button" hidden aria-label="{refresh}" data-stale="{stale}" data-clear="{clear}"><svg aria-hidden="true" viewBox="0 0 24 24"><path d="M20 11a8 8 0 1 0-2 7M20 4v7h-7"/></svg></button>
<button id="missing-tool" type="button" hidden aria-label="{unplaced}" aria-haspopup="dialog"><svg aria-hidden="true" viewBox="0 0 24 24"><path d="M3 3l18 18M9 5a7 7 0 0 1 10 9M5 7a7 7 0 0 0 0 7l7 8 4-5M10 10a3 3 0 0 0 4 4"/></svg></button>
<button id="band-reset" hidden title="{}" aria-label="{}"><bdi></bdi> ×</button>
<dialog id="scene-dialog" aria-labelledby="scene-title" data-error="{}"><header><button id="scene-back" hidden aria-label="{}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20 12H4m7-7-7 7 7 7"/></svg></button><h2 id="scene-title" tabindex="-1"></h2><form method="dialog"><button aria-label="{}">×</button></form></header>
<div id="scene-body">{missing_panel}<section data-view="pending"><output role="status">…</output><button hidden id="scene-retry" aria-label="{retry}" title="{retry}" type="button" class="target-shield"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20 11a8 8 0 1 0-2 7M20 4v7h-7"/></svg></button></section><section data-view="topic" class="leo"></section><section data-view="safety"></section><section data-view="review">{badge}<a href="/screening/socrates">SOCRATES ↗</a></section>
<section data-view="bands" class="leo"><details id="leo-positions" data-url="/scene/positions?lang={lang}" data-shown="{shown}"><summary title="LEO · {spread}"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="6" cy="12" r="4"/><circle cx="18" cy="12" r="4"/><path d="M5 5h14M8 2 5 5l3 3m8-6 3 3-3 3"/></svg> LEO · {spread}</summary><div role="status"></div></details><label class="epoch-filter">{} <select id="band-age" disabled><option value="">{}</option><option value="recent">≤ 24 h</option><option value="delayed">24 &lt; Δt ≤ 72 h</option><option value="old">&gt; 72 h</option><option value="unavailable">{}</option><optgroup label="{}"><option value="celestrak">{}</option><option value="track">{}</option><option value="book">{}</option><option value="multiple">{}</option></optgroup></select></label><output id="band-status" role="status"></output><small id="provider-note" hidden>{}</small></section><section data-view="entry"><a href="/reentry">{} ↗</a></section><section data-view="prefs"></section><section data-view="target">{shield}</section><section data-view="info"><a class="target-shield" href="/observations/checks?lang={lang}" aria-label="{checks}" title="{checks}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 5h12M4 11h8M4 17h5m3 0 3 3 6-8"/></svg></a></section><section data-view="remote"></section></div></dialog></div>"#,
            t("sky.overview"),
            t("pop.any"),
            t("pop.any"),
            t("sky.unavailable"),
            t("scene.back"),
            t("scene.close"),
            t("cat.epoch"),
            t("pop.any"),
            t("safety.unresolved"),
            t("safety.recent"),
            t("scene.sole").replace("{source}", "CelesTrak"),
            t("scene.sole").replace("{source}", "Space-Track"),
            t("scene.sole").replace("{source}", "Spacebook"),
            t("scene.multiple"),
            t("scene.providerNote"),
            t("entry.title")
        )
    }
}
