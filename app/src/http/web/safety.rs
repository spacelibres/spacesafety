use super::*;
use spacesafety_catalogue::assessment::sweep::{FitStatus, Match, PairReview};
fn orbit_origin(key: &str) -> &'static str {
    match key {
        "ct_gp" => "CelesTrak",
        "sb_omm" => "Spacebook",
        "supgp" => "SupGP",
        _ => "—",
    }
}
use spacesafety_catalogue::assessment::{
    self, AlertClock, Assessment, CrossCheck, EncounterGroup, Gap, ObjectKind, Review, SyncState,
};
use spacesafety_gp::chrono::{DateTime, Utc};
use std::fmt::Write;
pub(super) fn stamp(t: DateTime<Utc>) -> String {
    format!("<bdi>{} UTC</bdi>", t.format("%Y-%m-%d %H:%M"))
}
fn fit_key(status: FitStatus) -> &'static str {
    match status {
        FitStatus::Outside => "safety.outside",
        FitStatus::MultipleWithin => "safety.multipleWithin",
        FitStatus::SingleWithin => "safety.singleWithin",
        FitStatus::Unavailable => "safety.noFit",
    }
}
fn issued_stamp(t: DateTime<Utc>) -> String {
    format!("<bdi>{} UTC</bdi>", t.format("%Y-%m-%d %H:%M:%S%.f"))
}
#[test]
fn revisions_in_one_minute_are_distinct() {
    let t = "2026-12-28T13:02:10.150Z".parse::<DateTime<Utc>>().unwrap();
    assert!(issued_stamp(t).contains("13:02:10.150 UTC"));
    assert_ne!(
        issued_stamp(t),
        issued_stamp(t + spacesafety_gp::chrono::Duration::milliseconds(1))
    );
}
fn age(t: Option<DateTime<Utc>>, now: DateTime<Utc>, stale: &str) -> String {
    timestamp_age(t, now, stale, stamp)
}
fn issue_age(t: Option<DateTime<Utc>>, now: DateTime<Utc>, stale: &str) -> String {
    timestamp_age(t, now, stale, issued_stamp)
}
fn timestamp_age(
    t: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    stale: &str,
    render: fn(DateTime<Utc>) -> String,
) -> String {
    match t {
        Some(t) if (now - t).num_hours() >= 24 => {
            format!("{} <strong class=\"leo-age\">{stale}</strong>", render(t))
        }
        Some(t) => render(t),
        None => "—".into(),
    }
}
fn probability(pc: Option<f64>) -> String {
    pc.map_or("—".into(), |p| {
        if p > 0. && p < 1e-7 {
            "&lt;0.00001%".into()
        } else {
            format!("{:.5}%", 100. * p)
        }
    })
}
fn count(n: Option<usize>) -> String {
    n.map_or_else(|| "—".into(), |v| v.to_string())
}
fn group(key: &str) -> String {
    esc(&key.trim_start_matches("supgp-").to_ascii_uppercase())
}
fn relative_speed(km_s: f64) -> String {
    if km_s >= 1. {
        format!("{km_s:.2} km/s")
    } else if km_s > 0. && km_s < 0.00001 {
        "&lt; 0.01 m/s".to_owned()
    } else {
        format!("{:.2} m/s", 1000. * km_s)
    }
}
#[test]
fn slow_relative_speed_is_visible() {
    assert_eq!(relative_speed(0.0000919), "0.09 m/s");
    assert_eq!(relative_speed(0.000001), "&lt; 0.01 m/s");
    assert_eq!(relative_speed(1.), "1.00 km/s");
}
fn distance(km: Option<f64>) -> String {
    km.map_or_else(
        || "—".into(),
        |d| {
            if d < 1. {
                format!("{:.0} m", 1000. * d)
            } else {
                format!("{d:.2} km")
            }
        },
    )
}
pub(super) fn target_id(path: &str) -> Option<u32> {
    let id = sources::id(path.strip_suffix("/safety")?)?;
    (id <= 999999999).then_some(id as u32)
}

fn counterpart(ids: [u32; 2], target: u32) -> String {
    let n = if ids[0] == target { ids[1] } else { ids[0] };
    format!(r#"<a href="/catalogue/{n}"><bdi>NORAD {n}</bdi></a>"#)
}

impl Page<'_> {
    pub(super) fn target_shield(&self, id: Option<i64>) -> String {
        let link = match id {
            Some(n @ 1..=999999999) => format!(r#"href="/catalogue/{n}/safety""#),
            Some(_) => return String::new(),
            None => "hidden".to_owned(),
        };
        let label = self.t("safety.title");
        format!(
            r#"<a class="target-shield" {link} aria-label="{label}" title="{label}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 2l9 4v6q-1 6-9 10-8-4-9-10V6zM8 12l3 3 5-6"/></svg></a>"#
        )
    }
    fn gap_reason(&self, gap: Gap) -> String {
        let t = |k| self.t(k);
        match gap {
            Gap::Missing => t("globe.missing"),
            Gap::Identity => format!("COSPAR · {}", t("safety.unresolved")),
            Gap::Limit => "Δt &gt; 7 d".into(),
            Gap::StaleOperator => "Δt &gt; 24 h".into(),
            Gap::Invalid => t("ops.failed"),
            Gap::Future => t("globe.future"),
            Gap::Boundary => t("safety.edge"),
        }
    }
    fn position_distance(km: Option<f64>) -> String {
        match km {
            Some(km) if km > 0. && km < 0.0005 => "&lt;1 m".into(),
            km => distance(km),
        }
    }
    fn position_detail(&self, out: &mut String, r: &assessment::OrbitComparison) {
        let name = self.t("safety.positionSpread");
        let note = self.t("safety.positionNote");
        let separation = Self::position_distance;
        let value = separation(r.max_separation_km);
        let _ = write!(
            out,
            r#"<details class="orbit-spread"><summary title="{note}"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="7" cy="12" r="4"/><circle cx="17" cy="12" r="4"/><path d="M7 5h10m-7-3L7 5l3 3m4-6 3 3-3 3"/></svg>{name} · <bdi>{value}</bdi></summary><small>{note}</small><small>SGP4 · TEME · {}</small>"#,
            stamp(r.as_of)
        );
        for (i, g) in r.groups.iter().enumerate() {
            let _ = write!(
                out,
                "<article><bdi>#{} · {}</bdi><small>{} · {}</small></article>",
                i + 1,
                g.sources.join(" + "),
                self.t("cat.epoch"),
                stamp(g.epoch)
            );
        }
        for pair in &r.differences {
            let [a, b] = pair.groups;
            let _ = write!(
                out,
                "<div><bdi>#{} ↔ #{} · {}</bdi></div>",
                a + 1,
                b + 1,
                separation(Some(pair.separation_km))
            );
        }
        for (site, gap) in &r.gaps {
            let _ = write!(
                out,
                "<small>{site} · {} {}</small>",
                self.gap_reason(gap.reason),
                gap.epoch.map(stamp).unwrap_or_default()
            );
        }
        out.push_str("</details>");
    }
    pub(super) fn target_safety(&self, db: &Connection, n: u32) -> Api<String> {
        let t = |k| self.t(k);
        let now = store::now_ms().map_err(|_| Failure::internal())?;
        let r = assessment::target_review(db, now, n).map_err(|_| Failure::internal())?;
        let mut out = format!(
            r#"<section class="sky-wrap target-report"><h2><a href="/catalogue/{n}">NORAD {n}</a> · {}</h2><p>{} {}</p><small>{} → {}</small>"#,
            t("safety.title"),
            t("safety.overlap"),
            t("safety.distanceNote"),
            stamp(r.as_of),
            stamp(r.until)
        );
        if r.spacebook_analyst_id == Some(true) {
            let _ = write!(
                out,
                "<p><strong>Spacebook · {}</strong></p>",
                t("scene.analyst")
            );
        }
        self.position_detail(&mut out, &r.orbit_comparison);
        let _ = write!(out, "<details><summary>{}</summary>", t("env.title"));
        self.weather_detail(&mut out, r.last_observed.as_ref(), r.solar_xray.as_ref());
        out.push_str("</details>");
        let _ = write!(
            out,
            "<details><summary>{} · {}</summary>",
            t("entry.title"),
            count(r.tip.as_ref().map(Vec::len))
        );
        self.tip_context(&mut out, r.tip.as_deref(), &r.alert_clocks.tip, None, false);
        out.push_str("</details>");
        for (cdm, label, source, clock) in [
            (true, "Space-Track CDM", r.cdm.as_ref(), &r.alert_clocks.cdm),
            (
                false,
                "SOCRATES · ≤ 1 km · ≥ 1 km/s",
                r.socrates_within_1km.as_ref(),
                &r.alert_clocks.socrates,
            ),
        ] {
            let Some(v) = source else {
                let _ = write!(
                    out,
                    "<p>{label} · {}<small>{}</small></p>",
                    t("sky.unavailable"),
                    self.alert_time(clock, cdm)
                );
                continue;
            };
            let _ = write!(
                out,
                r#"<details><summary><strong>{label} · {}</strong><small>{} · {} · {}</small></summary>"#,
                v.events,
                t("safety.soon"),
                v.within_24h,
                self.alert_time(clock, cdm)
            );
            self.coverage_summary(&mut out, v);
            for e in &v.shortlist {
                let _ = write!(
                    out,
                    "<article>{} · {} · <b>{}</b>",
                    counterpart(e.ids, n),
                    stamp(e.tca),
                    distance(e.miss_km)
                );
                if cdm {
                    if e.emergency {
                        let _ = write!(
                            out,
                            r#"<strong class="leo-age"> ⚠ {}</strong>"#,
                            t("safety.review")
                        );
                    }
                    let _ = write!(
                        out,
                        "<small>{} {} · {} {}</small>",
                        t("ops.pc"),
                        probability(e.pc),
                        t("safety.issued"),
                        issue_age(e.issued, r.as_of, &t("env.stale"))
                    );
                    if let Some(prev) = &e.previous {
                        let _ = write!(
                            out,
                            "<small>{} {} · {} · {} {}</small>",
                            t("safety.prior"),
                            issued_stamp(prev.issued),
                            distance(prev.miss_km),
                            t("ops.pc"),
                            probability(prev.pc)
                        );
                    }
                    self.screen_note(&mut out, e);
                } else if let Some(speed) = e.speed_km_s {
                    let _ = write!(
                        out,
                        "<small>{} {}</small>",
                        t("ops.speed"),
                        relative_speed(speed)
                    );
                }
                self.orbit_check(&mut out, &e.cross_check, None);
                out += "</article>";
            }
            out += "</details>";
        }
        let label = t("safety.sweep");
        if let Some(local) = r.local {
            let _ = write!(
                out,
                "<details><summary><strong>{label} · {}</strong><small>{} → {}</small></summary>",
                local.events.len(),
                stamp(local.start),
                stamp(local.until)
            );
            if local.checks.len() < local.events.len() {
                let _ = write!(
                    out,
                    "<small>{} · {} / {} · {}</small>",
                    t("safety.recheck"),
                    local.checks.len(),
                    local.events.len(),
                    t("safety.smaller")
                );
            }
            for (index, e) in local.events.iter().enumerate() {
                let _ = write!(
                    out,
                    "<article>{} · {} · <b>{}</b><small>{} · {} / {}</small>",
                    counterpart(e.ids, n),
                    stamp(e.tca),
                    distance(Some(e.miss_km)),
                    relative_speed(e.speed_km_s),
                    orbit_origin(&e.sources[0]),
                    orbit_origin(&e.sources[1])
                );
                if let Some(v) = local
                    .checks
                    .get(index)
                    .filter(|v| v.ids == e.ids && v.tca == e.tca)
                {
                    self.orbit_check(&mut out, &v.check, Some(v));
                }
                out += "</article>";
            }
            out += "</details>";
        } else {
            let _ = write!(out, "<p>{label} · {}</p>", t("sky.unavailable"));
        }
        let _ = write!(out, "<small>{}</small></section>", t("safety.caution"));
        Ok(out)
    }
    fn sync_warning(&self, clock: &AlertClock) -> String {
        let label = match clock.state {
            SyncState::Current => return String::new(),
            SyncState::Stale => self.t("env.stale"),
            SyncState::Unconfirmed => format!(
                "{} · {}",
                self.t("safety.checked"),
                self.t("sky.unavailable")
            ),
        };
        format!(r#" <b class="leo-age">{label}</b>"#)
    }
    fn alert_time(&self, clock: &AlertClock, with_message: bool) -> String {
        let mut s = format!(
            "{} {}{}",
            self.t("safety.checked"),
            clock.confirmed.map_or("—".into(), stamp),
            self.sync_warning(clock)
        );
        if with_message {
            let _ = write!(
                s,
                "<br>{} {}",
                self.t("safety.latestMessage"),
                clock.latest_issued.map_or("—".into(), stamp)
            );
        }
        s
    }
    pub(super) fn safety(&self, db: &Connection) -> (String, String) {
        self.safety_view(db, false)
    }
    pub(super) fn safety_view(&self, db: &Connection, scene: bool) -> (String, String) {
        self.safety_sections(db, scene).unwrap_or_else(|_| {
            (
                String::new(),
                format!(
                    "<p class=\"sky-note\">{} · {}</p>",
                    self.t("safety.title"),
                    self.t("sky.unavailable")
                ),
            )
        })
    }
    pub(super) fn alert_badge(&self, c: &assessment::PreviewCounts, clock: &AlertClock) -> String {
        let next = c
            .next_tca
            .map(|at| format!(" · TCA {}", stamp(at)))
            .unwrap_or_default();
        let urgent = if c.emergency_events > 0 {
            format!(" · ⚠ {} {}", self.t("safety.emergency"), c.emergency_events)
        } else {
            String::new()
        };
        format!(
            r##"<a class="world-alert" href="#leo-cdm"><span>LEO · {}</span><strong>{}</strong><small>{} · {} CDM{urgent}{next}{} ↘</small></a>"##,
            self.t("safety.soon"),
            c.within_24h,
            self.t("safety.horizon"),
            c.events,
            self.sync_warning(clock)
        )
    }
    pub(super) fn safety_sections(&self, db: &Connection, scene: bool) -> Api<(String, String)> {
        let now = store::now_ms().map_err(|_| Failure::internal())?;
        let r = assessment::read(db, now).map_err(|_| Failure::internal())?;
        let mut badge = r
            .cdm
            .as_ref()
            .map(|c| self.alert_badge(&c.into(), &r.alert_clocks.cdm))
            .unwrap_or_default();
        self.tip_context(
            &mut badge,
            r.tip.as_deref(),
            &r.alert_clocks.tip,
            Some(r.as_of),
            scene,
        );
        self.participants(&mut badge, &r, db, scene);
        self.review_map(&mut badge, &r);
        Ok((badge, self.safety_report(&r, scene)))
    }
    fn kind_label(&self, kind: ObjectKind) -> String {
        self.t(match kind {
            ObjectKind::Payload => "launch.payload",
            ObjectKind::Debris => "launch.debris",
            ObjectKind::RocketBody => "launch.rocket",
            ObjectKind::Unknown => "risk.unknown",
        })
    }
    fn coverage_summary(&self, html: &mut String, v: &Review) {
        if v.shortlist.is_empty() {
            return;
        }
        let c = &v.fit_coverage;
        let _ = write!(
            html,
            r#"<details class="leo-check"><summary>{} · {} / {} · {} {}</summary><small>{}</small><small>{} {} · {} {}</small></details>"#,
            self.t("safety.review"),
            v.shortlist.len(),
            v.events,
            self.t("safety.noFit"),
            c.unavailable,
            self.t("safety.merged"),
            self.t("safety.oneFit"),
            c.single,
            self.t("safety.manyFits"),
            c.multiple
        );
    }
    fn encounter_groups(
        &self,
        html: &mut String,
        groups: &[EncounterGroup],
        prefix: &str,
        rows: impl Iterator<Item = [ObjectKind; 2]>,
    ) {
        if groups.is_empty() {
            return;
        }
        let mut first = std::collections::BTreeMap::new();
        for (i, mut pair) in rows.enumerate() {
            pair.sort_unstable();
            first.entry(pair).or_insert(i);
        }
        html.push_str(r#"<span class="encounter-groups">"#);
        for g in groups {
            let [a, b] = g.kinds.map(|k| self.kind_label(k));
            let label = format!("{a} × {b} <bdi>{}</bdi>", g.events);
            if let Some(i) = first.get(&g.kinds) {
                let _ = write!(html, r##"<a href="#{prefix}-{i}">{label} ↘</a>"##);
            } else {
                let _ = write!(html, "<span>{label}</span>");
            }
        }
        html.push_str("</span>");
    }
    pub(super) fn tip_indicator(
        &self,
        tip: Option<&assessment::TipPreview>,
        clock: Option<&AlertClock>,
    ) -> (String, String) {
        let mut label = self.t("entry.title");
        let Some(v) = tip else {
            return (
                "?".into(),
                format!("{label} · TIP · {}", self.t("sky.unavailable")),
            );
        };
        let _ = write!(
            label,
            " · TIP ≤24 h · {} · {} · {}",
            v.within_24h,
            self.t("safety.horizon"),
            v.events
        );
        if let Some(t) = v.next_prediction {
            let _ = write!(
                label,
                " · {} {} UTC",
                self.t("entry.forecasts"),
                t.format("%Y-%m-%d %H:%M")
            );
        }
        let badge = match clock.map(|c| c.state) {
            Some(SyncState::Current) => v.within_24h.to_string(),
            state => {
                let msg = if state == Some(SyncState::Stale) {
                    "env.stale"
                } else {
                    "safety.unresolved"
                };
                let _ = write!(label, " · ⚠ {}", self.t(msg));
                "?".into()
            }
        };
        if v.conflicting > 0 {
            let _ = write!(label, " · ⚠ TIP ≠ TIP · {}", v.conflicting);
            return ("!".into(), label);
        }
        (badge, label)
    }
    fn tip_context(
        &self,
        out: &mut String,
        rows: Option<&[assessment::Reentry]>,
        clock: &AlertClock,
        scene_at: Option<DateTime<Utc>>,
        filters: bool,
    ) {
        let scene = scene_at.is_some();
        let t = |k| self.t(k);
        let unavailable = t("sky.unavailable");
        let count = rows.map_or_else(|| unavailable.clone(), |v| v.len().to_string());
        let preview =
            scene_at.and_then(|at| rows.map(|v| assessment::TipPreview::from_rows(v, at)));
        let rows = rows.unwrap_or_default();
        let selected = rows.iter().position(|e| e.related()).unwrap_or(0);
        if scene {
            let (badge, label) = self.tip_indicator(preview.as_ref(), Some(clock));
            let _ = write!(
                out,
                r#"<section id="tip-panel" hidden data-tip-label="{label}" data-tip-count="{badge}">"#
            );
        }
        let _ = write!(
            out,
            "<h3>Space-Track TIP · {} · {count}</h3><small>{}</small>",
            t("safety.horizon"),
            self.alert_time(clock, true)
        );
        if filters
            && let Some(at) = scene_at
            && !rows.is_empty()
        {
            out.push_str(r#"<div class="map-layers">"#);
            let mut group = |key: &str, label: &str, ids: Vec<u32>| {
                if ids.is_empty() {
                    return;
                }
                let title = format!("{} · TIP · {label} · {}", t("safety.locate"), ids.len());
                let _ = write!(
                    out,
                    r#"<button data-position-set="tip-{key}" data-ids='{}' data-name="TIP · {label}" aria-label="{title}" title="{title}"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3q-8 9 0 18 8-9 0-18"/></svg> <bdi>{label} · {}</bdi></button>"#,
                    serde_json::to_string(&ids).unwrap(),
                    ids.len()
                );
            };
            group(
                "day",
                "≤24 h",
                rows.iter()
                    .filter(|e| e.within_day(at))
                    .map(|e| e.norad)
                    .collect(),
            );
            group(
                "later",
                "24 &lt; Δt ≤ 72 h",
                rows.iter()
                    .filter(|e| !e.conflicting && !e.within_day(at))
                    .map(|e| e.norad)
                    .collect(),
            );
            group(
                "conflict",
                "TIP ≠ TIP",
                rows.iter()
                    .filter(|e| e.conflicting)
                    .map(|e| e.norad)
                    .collect(),
            );
            out.push_str("</div>");
        }
        if scene && !rows.is_empty() {
            let _ = write!(
                out,
                r#"<select id="tip-choice" aria-label="{}">"#,
                t("entry.title")
            );
            for (i, e) in rows.iter().enumerate() {
                let _ = write!(
                    out,
                    r#"<option value="{}"{}>{}NORAD {} · {}</option>"#,
                    e.norad,
                    if i == selected { " selected" } else { "" },
                    if e.related() || e.conflicting {
                        "⚠ "
                    } else {
                        ""
                    },
                    e.norad,
                    if e.conflicting {
                        "TIP ≠ TIP".into()
                    } else {
                        stamp(e.predicted)
                    }
                );
            }
            out.push_str("</select>");
        }
        for (i, e) in rows.iter().enumerate() {
            let _ = write!(
                out,
                r#"<article data-tip="{}"{}>"#,
                e.norad,
                if i != selected { " hidden" } else { "" }
            );
            if scene {
                let label = t("safety.locate");
                let _ = write!(
                    out,
                    r#"<div class="map-layers">{}<button data-tip-point disabled aria-label="{label}" title="{label}" data-missing="{unavailable}"><svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" aria-hidden="true"><circle cx="12" cy="12" r="7"/><path d="M12 1v7m0 8v7M1 12h7m8 0h7"/></svg></button></div>"#,
                    self.target_shield(Some(e.norad.into()))
                );
            }
            if e.conflicting {
                let _ = write!(
                    out,
                    "<strong>⚠ TIP ≠ TIP · {}</strong><small>{} · {}</small>",
                    t("safety.verify"),
                    t("safety.latestMessage"),
                    stamp(e.issued)
                );
            } else {
                let _ = write!(
                    out,
                    "<p>{} · <bdi>{}</bdi> · {} {} min</p><small>{} · {}</small>",
                    t("safety.entry"),
                    stamp(e.predicted),
                    t("entry.window"),
                    e.window_min.map_or("—".into(), |n| n.to_string()),
                    t("safety.latestMessage"),
                    stamp(e.issued)
                );
            }
            if let Some(p) = &e.previous {
                let _ = write!(
                    out,
                    "<p>{} · <bdi>{} → Δ {:+.1} min</bdi></p>",
                    t("safety.prior"),
                    stamp(p.predicted),
                    p.delta_seconds as f64 / 60.
                );
            }
            for (name, source) in [
                ("CDM", &e.cdm),
                ("SOCRATES ≤ 1 km · ≥ 1 km/s", &e.socrates),
                ("SpaceSafety", &e.local),
            ] {
                let _ = write!(out, "<p>{name} · ");
                if let Some(s) = source {
                    let _ = write!(out, "{}", s.events);
                    if let Some(next) = s.next_tca {
                        let _ = write!(
                            out,
                            " · {} TCA <bdi>{}</bdi>",
                            t("safety.next"),
                            stamp(next)
                        );
                        if let Some(n) = s.after_prediction {
                            let _ = write!(out, " · <bdi>TCA &gt; TIP × {n}</bdi>");
                        }
                    }
                } else {
                    out.push_str(&unavailable)
                }
                out.push_str("</p>");
            }
            let _ = write!(out, "<small>{}</small></article>", t("safety.overlap"));
        }
        if scene {
            let _ = write!(out, "<small>{}</small></section>", t("safety.mapNote"));
        }
    }
    fn participants(&self, html: &mut String, report: &Assessment, db: &Connection, scene: bool) {
        use spacesafety_catalogue::assessment::ParticipantGroup;
        // One read snapshot for the count and the clickable membership, even
        // when an encounter expires while the dialog remains open.
        let members = |ids: &[u32]| {
            if scene {
                format!(" data-ids='{}'", serde_json::to_string(ids).unwrap())
            } else {
                String::new()
            }
        };
        let layers = &report.encounter_layers;
        // Only label already public participants with a known designator gap.
        let mut unchecked = std::collections::BTreeSet::new();
        if let Ok(mut q) = db.prepare("SELECT norad FROM sb_omm WHERE intl='' OR intl='UNKNOWN'")
            && let Ok(ids) = q.query_map([], |row| row.get::<_, u32>(0))
        {
            let participants: std::collections::BTreeSet<_> =
                [&layers.cdm, &layers.socrates, &layers.local]
                    .into_iter()
                    .flatten()
                    .flat_map(|v| v.ids.iter().copied())
                    .collect();
            unchecked.extend(ids.flatten().filter(|id| participants.contains(id)));
        }
        let unchecked = serde_json::to_string(&unchecked).unwrap();
        let t = |key| self.t(key);
        let _ = write!(
            html,
            r#"<section id="participants" hidden data-unchecked='{unchecked}'><strong>{}</strong><div class="map-layers">"#,
            t("safety.locate")
        );
        let coverage = &report.participant_coverage;
        if coverage.sources >= 2 {
            let note = t("safety.sharedObjects");
            for (key, minimum, group, icon) in [
                (
                    "distinct",
                    1,
                    ParticipantGroup::Distinct,
                    "M12 4a8 8 0 1 0 0 16 8 8 0 1 0 0-16",
                ),
                (
                    "shared",
                    2,
                    ParticipantGroup::Shared,
                    "M8 6a6 6 0 1 0 0 12 6 6 0 1 0 0-12M16 6a6 6 0 1 0 0 12 6 6 0 1 0 0-12",
                ),
                (
                    "triple",
                    3,
                    ParticipantGroup::Triple,
                    "M12 2a6 6 0 1 0 0 12 6 6 0 1 0 0-12M8 9a6 6 0 1 0 0 12 6 6 0 1 0 0-12M16 9a6 6 0 1 0 0 12 6 6 0 1 0 0-12",
                ),
            ] {
                let Some(ids) = coverage.ids(group) else {
                    continue;
                };
                let n = ids.len();
                let snapshot = members(&ids);
                let label = format!("NORAD · ≥{minimum}/{}", coverage.sources);
                let title = format!("{label} · {} {n} · {note}", t("entry.objects"));
                let disabled = if n == 0 { " disabled" } else { "" };
                let _ = write!(
                    html,
                    r#"<button data-encounter="{key}"{snapshot} data-name="{label}" title="{title}" aria-label="{title}" aria-pressed="false"{disabled}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="{icon}"/></svg> ≥{minimum} · <bdi>{n}</bdi></button>"#
                );
            }
            let _ = write!(
                html,
                r#"</div><small>{note}</small><div class="map-layers">"#
            );
        }
        for (key, label, layer) in [
            ("cdm", "CDM".to_owned(), &layers.cdm),
            ("socrates", "SOCRATES".to_owned(), &layers.socrates),
            ("matched", "CDM ∩ SOCRATES".to_owned(), &layers.matched),
            ("local", t("safety.sweep"), &layers.local),
        ] {
            let Some(v) = layer else { continue };
            let note = match key {
                "local" => report
                    .local_sweep
                    .as_ref()
                    .map(|s| {
                        format!(
                            "{} – {} UTC",
                            s.start.format("%Y-%m-%d %H:%M"),
                            s.until.format("%Y-%m-%d %H:%M")
                        )
                    })
                    .unwrap_or_default(),
                "matched" => format!("{} · ±10 min", t("safety.horizon")),
                "socrates" => format!("{} · ≤1 km · ≥1 km/s", t("safety.horizon")),
                _ => t("safety.horizon"),
            };
            let title = format!(
                "{label} · {note} · {} {} · {} {}",
                t("ops.events"),
                v.events,
                t("entry.objects"),
                v.objects
            );
            let snapshot = members(&v.ids);
            let disabled = if v.objects == 0 { " disabled" } else { "" };
            let _ = write!(
                html,
                r#"<button data-encounter="{key}"{snapshot} data-name="{label}" title="{title}" aria-label="{title}" aria-pressed="false"{disabled}><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="8"/><ellipse cx="12" cy="12" rx="4" ry="8"/><path d="M4 12h16"/></svg>{label} · {}</button>"#,
                v.objects
            );
        }
        html.push_str("</div>");
        if scene && let Some(w) = &report.cdm_windows {
            let gap = t("safety.gapReview");
            let label = t("ops.events");
            let _ = write!(
                html,
                r#"<details class="participant-epochs"><summary><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 6v6h5"/></svg> CDM · 24 h · {gap} <bdi>{} / {}</bdi></summary><div class="map-layers">"#,
                w.gaps_24h.events, w.within_24h.events
            );
            for (key, caption, layer) in [
                ("cdm-6h", "≤6 h", &w.within_6h),
                ("cdm-24h", "≤24 h", &w.within_24h),
                ("cdm-gaps", gap.as_str(), &w.gaps_24h),
            ] {
                let snapshot = members(&layer.ids);
                let title = format!(
                    "CDM · {caption} · {label} {} · {} {}",
                    layer.events,
                    t("entry.objects"),
                    layer.objects
                );
                let disabled = if layer.ids.is_empty() {
                    " disabled"
                } else {
                    ""
                };
                let _ = write!(
                    html,
                    r#"<button data-encounter="{key}"{snapshot} data-name="CDM · {caption}" title="{title}" aria-label="{title}" aria-pressed="false"{disabled}><bdi>{caption} · {}</bdi></button>"#,
                    layer.events
                );
            }
            html.push_str("</div>");
            if let Some(e) = &w.next_gap {
                let _ = write!(
                    html,
                    r#"<small>{label} · {} ? {} · {} ≥24 h / ? {} · {} &gt;24 h / ? {}</small><p>{gap} · {} · {}<br>"#,
                    t("ops.pc"),
                    w.without_pc_24h,
                    t("safety.issued"),
                    w.unconfirmed_or_old_message_24h,
                    t("cat.epoch"),
                    w.missing_recent_epoch_24h,
                    t("safety.next"),
                    issued_stamp(e.tca)
                );
                for (index, id) in e.ids.iter().enumerate() {
                    if index == 1 {
                        html.push_str(" × ");
                    }
                    let _ = write!(
                        html,
                        r#"<a href="/catalogue/{id}/safety"><bdi>#{id}</bdi></a>"#
                    );
                    if !e.recent_epochs[index] {
                        let _ = write!(html, " <small>({} &gt;24 h / ?)</small>", t("cat.epoch"));
                    }
                }
                let pc =
                    e.pc.map_or_else(|| t("safety.unresolved"), |p| probability(Some(p)));
                let _ = write!(
                    html,
                    "<br><small>{} {} · {} <bdi>{pc}</bdi><br>{} {}</small></p>",
                    t("sky.distance"),
                    distance(e.miss_km),
                    t("ops.pc"),
                    t("safety.issued"),
                    issue_age(e.issued, report.as_of, &t("env.stale"))
                );
            }
            html.push_str("</details>");
        }
        if scene && let Some(epochs) = &report.participant_epochs {
            use assessment::EpochAge::*;
            let total = coverage.distinct.unwrap_or_default();
            let _ = write!(
                html,
                r#"<details class="participant-epochs"><summary><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 6v6l4 3"/></svg> {} · <bdi>{} / {total}</bdi></summary><div class="map-layers">"#,
                t("safety.recent"),
                epochs.recent
            );
            let mut button = |key: &str, caption: &str, label: String, ids: &[u32]| {
                let n = ids.len();
                let snapshot = members(ids);
                let title = format!("{} · {label} · {} {n}", t("cat.epoch"), t("entry.objects"));
                let disabled = if n == 0 { " disabled" } else { "" };
                let _ = write!(
                    html,
                    r#"<button data-encounter="{key}"{snapshot} data-name="{label}" title="{title}" aria-label="{title}" aria-pressed="false"{disabled}><bdi>{caption} · {n}</bdi></button>"#
                );
            };
            for (key, age, caption) in [
                ("epoch-recent", Recent, "≤24 h"),
                ("epoch-delayed", Delayed, "24–72 h"),
                ("epoch-old", Old, "&gt;72 h"),
            ] {
                button(
                    key,
                    caption,
                    format!("GP + SupGP · {caption}"),
                    epochs.ids(age),
                );
            }
            button(
                "epoch-unknown",
                "—",
                t("sky.unavailable"),
                epochs.ids(Unavailable),
            );
            if let Some(ids) = epochs.shared_gaps() {
                button("epoch-shared-gap", "≥2 · ⚠", t("safety.sharedGaps"), ids);
            }
            html.push_str("</div>");
            if epochs.recent > 0 {
                use assessment::RecentProvider::*;
                let _ = write!(
                    html,
                    r#"<div class="map-layers" role="group" aria-label="{} · ≤24 h">"#,
                    t("safety.recent")
                );
                for (key, source, site) in [
                    ("celestrak", CelesTrakOnly, "CelesTrak"),
                    ("track", SpaceTrackOnly, "Space-Track"),
                    ("book", SpacebookOnly, "Spacebook"),
                    ("multiple", Multiple, ""),
                ] {
                    let ids = epochs.provider_ids(source);
                    if ids.is_empty() {
                        continue;
                    }
                    let caption = if source == Multiple {
                        t("scene.multiple")
                    } else {
                        t("scene.sole").replace("{source}", site)
                    };
                    let name = format!("≤24 h · {caption}");
                    let title = format!("{name} · {} {}", t("entry.objects"), ids.len());
                    let _ = write!(
                        html,
                        r#"<button data-encounter="provider-{key}"{} data-name="{name}" title="{title}" aria-label="{title}" aria-pressed="false"><bdi>{caption} · {}</bdi></button>"#,
                        members(ids),
                        ids.len()
                    );
                }
                let _ = write!(html, "</div><small>{}</small><br>", t("scene.providerNote"));
            }
            let _ = write!(
                html,
                "<small>GP + SupGP · {}</small></details>",
                stamp(report.as_of)
            );
        }
        if scene && let Some(p) = &report.participant_positions {
            self.position_filters(html, p, None);
        }
        if scene && !report.debris_families.is_empty() {
            let _ = write!(
                html,
                r#"<details class="participant-epochs"><summary><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 4h5v5H4zM14 13h6v6h-6zM5 16l3 4m8-16 3 3M11 13h1"/></svg> {} · CelesTrak</summary>"#,
                t("launch.debris")
            );
            for family in &report.debris_families {
                let name = family.name;
                let feed = report.feed_checks.iter().find(|c| c.id == family.source);
                let status = match feed.map(|c| c.state) {
                    Some(SyncState::Current) => t("safety.checked"),
                    Some(SyncState::Stale) => t("env.stale"),
                    _ => t("safety.unresolved"),
                };
                let time = feed
                    .and_then(|c| c.confirmed)
                    .map(stamp)
                    .unwrap_or_default();
                let _ = write!(
                    html,
                    r#"<div class="map-layers"><strong><bdi>{name}</bdi></strong>"#
                );
                for (key, icon, label, ids) in [
                    (
                        "all",
                        "M4 5h5v5H4zM14 14h6v6h-6zM5 16l3 4m8-16 3 3",
                        t("launch.debris"),
                        Some(family.ids.as_slice()),
                    ),
                    (
                        "review",
                        "M3 5q9 0 18 14M3 19q9 0 18-14",
                        t("safety.map"),
                        family.participant_ids.as_deref(),
                    ),
                    (
                        "shared",
                        "M8 6a6 6 0 1 0 0 12 6 6 0 1 0 0-12M16 6a6 6 0 1 0 0 12 6 6 0 1 0 0-12",
                        t("safety.sharedObjects"),
                        family.shared_ids.as_deref(),
                    ),
                ] {
                    let Some(ids) = ids else {
                        continue;
                    };
                    let n = ids.len();
                    let snapshot = members(ids);
                    let disabled = if ids.is_empty() { " disabled" } else { "" };
                    let title = format!("{name} · {label} · {n}");
                    let short = if key == "shared" { "≥2" } else { &label };
                    let _ = write!(
                        html,
                        r#"<button data-encounter="debris-{}-{key}"{snapshot} data-name="{name} · {short}" title="{title}" aria-label="{title}" aria-pressed="false"{disabled}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="{icon}"/></svg> <bdi>{n}</bdi></button>"#,
                        family.launch
                    );
                }
                let _ = write!(html, "</div><small>{status} {time}</small>");
            }
            let _ = write!(html, "<p>{}</p></details>", t("safety.sharedObjects"));
        }
        let _ = write!(
            html,
            r#"<output role="status">{}</output></section>"#,
            t("safety.overlap")
        );
    }
    pub(super) fn leo_positions(&self, scan: &assessment::LeoPositions) -> String {
        let mut html = String::new();
        self.position_filters(&mut html, &scan.recent, Some("GP + SupGP ≤24 h"));
        self.position_filters(&mut html, &scan.all, Some("GP ≤7 d · SupGP ≤24 h"));
        html
    }
    fn position_filters(
        &self,
        html: &mut String,
        p: &assessment::ParticipantPositions,
        window: Option<&str>,
    ) {
        let total = p.compared + p.one_fit + p.unavailable;
        if total == 0 {
            return;
        }
        let name = window.map_or_else(|| self.t("safety.positionSpread"), str::to_owned);
        let attr = if window.is_some() {
            "data-position-set"
        } else {
            "data-encounter"
        };
        let note = self.t("safety.positionNote");
        let _ = write!(
            html,
            r#"<details class="participant-epochs"><summary><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="6" cy="12" r="4"/><circle cx="18" cy="12" r="4"/><path d="M5 5h14M8 2 5 5l3 3m8-6 3 3-3 3"/></svg> {name} · <bdi>{} / {total}</bdi></summary><small>{note}</small><small>SGP4 · TEME · {}</small><div class="map-layers">"#,
            p.compared,
            stamp(p.as_of)
        );
        for (key, label, ids) in [
            ("compared", self.t("safety.manyFits"), p.compared_ids()),
            ("one", self.t("safety.oneFit"), p.one_fit_ids()),
            ("none", self.t("sky.unavailable"), p.unavailable_ids()),
        ] {
            if ids.is_empty() {
                continue;
            }
            let title = format!("{name} · {label} · {}", ids.len());
            let _ = write!(
                html,
                r#"<button {attr}="position-{key}" data-ids='{}' data-name="{name} · {label}" title="{title}" aria-label="{title}" aria-pressed="false"><bdi>{label} · {}</bdi></button>"#,
                serde_json::to_string(ids).unwrap(),
                ids.len()
            );
        }
        html.push_str("</div>");
        let locate = self.t("safety.locate");
        for peak in &p.largest {
            let id = peak.norad;
            let delta = Self::position_distance(Some(peak.separation_km));
            let sources = |i: usize| {
                format!(
                    "{} · {}",
                    peak.sources[i].join(" + "),
                    stamp(peak.epochs[i])
                )
            };
            let _ = write!(
                html,
                r##"<div class="map-layers"><button {attr}="peak-{id}" data-ids='[{id}]' data-name="#{id} · {name} · {delta}" title="{locate} · #{id}" aria-label="{locate} · #{id}" aria-pressed="false"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="8"/><path d="M12 1v6m0 10v6M1 12h6m10 0h6"/></svg></button><a href="/catalogue/{id}/safety"><bdi>#{id}</bdi></a><details><summary><bdi>{delta}</bdi></summary><small><bdi>{}</bdi><br><bdi>{}</bdi></small></details></div>"##,
                sources(0),
                sources(1)
            );
        }
        html.push_str("</details>");
    }
    pub(super) fn pair_control(&self, [a, b]: [u32; 2]) -> String {
        if a == b || a == 0 || b == 0 {
            return String::new();
        }
        let label = format!("{} · #{a} × #{b}", self.t("safety.locate"));
        let shown = self.t("globe.shown");
        let note = self.t("safety.mapNote");
        format!(
            r##"<button type="button" class="target-shield" data-scene-pair="[{a},{b}]" data-label="#{a} × #{b}" data-shown="{shown}" title="{label} · {note}" aria-label="{label}"><svg aria-hidden="true" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M3 12h5m8 0h5M12 3v4m0 10v4"/><circle cx="9" cy="10" r="1.6"/><circle cx="15" cy="14" r="1.6"/></svg></button>"##
        )
    }
    fn review_map(&self, html: &mut String, report: &Assessment) {
        let cdm = report
            .cdm
            .as_ref()
            .map_or(&[][..], |c| c.shortlist.as_slice());
        let local = report
            .local_sweep
            .as_ref()
            .map_or(&[][..], |s| s.map_events.as_slice());
        let screens = report.socrates_within_1km.as_ref();
        let soc = screens.map_or(&[][..], |s| s.shortlist.as_slice());
        let soc_start = cdm.len() + local.len();
        let soc_label = format!(
            "SOCRATES · {} / {}",
            soc.len(),
            screens.map_or(0, |s| s.events)
        );
        if cdm.is_empty() && local.is_empty() && soc.is_empty() {
            return;
        }
        let t = |key| self.t(key);
        let _ = write!(
            html,
            r#"<section id="review-map" hidden><div><strong>◎ {}</strong><small>{}</small></div><div class="map-layers">"#,
            t("safety.map"),
            t("safety.mapNote"),
        );
        if let Some(c) = &report.cdm
            && !cdm.is_empty()
        {
            let _ = write!(
                html,
                r#"<button data-layer-start="0" title="{}">CDM · {} / {}</button>"#,
                t("safety.horizon"),
                cdm.len(),
                c.events
            );
            if let Some(i) = cdm.iter().position(|e| e.cross_check.estimates.is_empty()) {
                let label = format!(
                    "CDM · {} · {} / {}",
                    t("safety.noFit"),
                    c.fit_coverage.unavailable,
                    cdm.len()
                );
                let _ = write!(
                    html,
                    r#"<button data-layer-start="{i}" data-gap-layer aria-label="{label}" title="{label}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 2 2 21h20L12 2Zm0 7v5m0 3v1"/></svg> {}</button>"#,
                    c.fit_coverage.unavailable
                );
            }
        }
        if !local.is_empty() {
            let _ = write!(
                html,
                r#"<button data-layer-start="{}">{} · {}</button>"#,
                cdm.len(),
                t("safety.sweep"),
                local.len()
            );
        }
        if !soc.is_empty() {
            let _ = write!(
                html,
                r#"<button data-layer-start="{soc_start}" title="{} · ≤ 1 km · ≥ 1 km/s">{soc_label}</button>"#,
                t("safety.horizon")
            );
        }
        let _ = write!(
            html,
            r#"</div><select aria-label="{}" dir="ltr">"#,
            t("ops.events")
        );
        let mut rows = String::new();
        for (kind, label, n) in [
            (
                "cdm",
                format!(
                    "CDM · {} · {} / {}",
                    t("safety.horizon"),
                    cdm.len(),
                    report.cdm.as_ref().map_or(0, |r| r.events)
                ),
                cdm.len(),
            ),
            (
                "gp",
                format!("{} · {}", t("safety.sweep"), local.len()),
                local.len(),
            ),
            ("soc", soc_label, soc.len()),
        ] {
            if n == 0 {
                continue;
            }
            let _ = write!(html, r#"<optgroup label="{}">"#, esc(&label));
            for k in 0..n {
                let (i, ids, names, tca, miss, types) = if kind != "gp" {
                    let (start, e) = if kind == "cdm" {
                        (0, &cdm[k])
                    } else {
                        (soc_start, &soc[k])
                    };
                    (start + k, e.ids, &e.names, e.tca, e.miss_km, e.kinds)
                } else {
                    let e = &local[k].approach;
                    (
                        cdm.len() + k,
                        e.ids,
                        &local[k].names,
                        e.tca,
                        Some(e.miss_km),
                        local[k].kinds,
                    )
                };
                let name = |j: usize| {
                    if names[j].trim().is_empty() {
                        format!("NORAD {}", ids[j])
                    } else {
                        esc(&names[j])
                    }
                };
                let _ = write!(
                    html,
                    r#"<option value="{i}">{} UTC · {} × {} · {} × {}</option>"#,
                    tca.format("%m-%d %H:%M:%S"),
                    self.kind_label(types[0]),
                    self.kind_label(types[1]),
                    name(0),
                    name(1)
                );
                let no_fit = kind == "cdm" && cdm[k].cross_check.estimates.is_empty();
                let gap = if no_fit { " data-gap" } else { "" };
                let _ = write!(
                    rows,
                    r#"<div hidden data-review="{i}" data-source="{kind}"{gap}>"#
                );
                for j in 0..2 {
                    let _ = write!(
                        rows,
                        r#"<button disabled data-point="{}" title="{}"><bdi>#{} </bdi><span>{}</span></button>"#,
                        ids[j],
                        esc(&names[j]),
                        ids[j],
                        t("sky.unavailable")
                    );
                }
                rows.push_str(&self.pair_control(ids));
                let note = if no_fit {
                    format!(r#"<strong> · {}</strong>"#, t("safety.noFit"))
                } else if kind == "gp"
                    && local[k]
                        .review
                        .as_ref()
                        .is_some_and(|v| v.status == FitStatus::Outside)
                {
                    format!(r#"<strong> · {}</strong>"#, t("safety.outside"))
                } else {
                    String::new()
                };
                let _ = write!(
                    rows,
                    r##"<a href="#{kind}-{k}">{} <bdi>{}</bdi>{note} ↘</a></div>"##,
                    t("sky.distance"),
                    miss.map_or("—".into(), |v| format!("{:.1} m", 1000. * v))
                );
            }
            html.push_str("</optgroup>");
        }
        html.push_str("</select>");
        html.push_str(&rows);
        html.push_str("</section>");
    }
    fn comparison_label(&self, status: assessment::ScreenStatus) -> String {
        use assessment::ScreenStatus::*;
        self.t(match status {
            Matched => "safety.forecastMatches",
            NotRetained => "compare.filtered",
            DifferentTime => "compare.other",
            Separate => "compare.separate",
            One => "compare.one",
            Neither => "compare.neither",
        })
    }
    fn screen_note(&self, out: &mut String, e: &assessment::Approach) {
        let Some(v) = &e.screen_evidence else {
            let _ = write!(
                out,
                "<small>SOCRATES · {}</small>",
                self.t("sky.unavailable")
            );
            return;
        };
        let _ = write!(
            out,
            "<small>SOCRATES · {} · 72 h",
            self.comparison_label(v.status)
        );
        if v.status == assessment::ScreenStatus::One {
            let _ = write!(out, " · <bdi>#{}</bdi>", e.ids[usize::from(v.seen[1])]);
        }
        if let Some(s) = &e.matching_screen {
            let _ = write!(
                out,
                " · {} · {} · <bdi>Δt {:+.3} s</bdi>",
                stamp(s.tca),
                distance(Some(s.miss_km)),
                (s.tca - e.tca).num_milliseconds() as f64 / 1000.
            );
            if let Some(speed) = s.speed_km_s {
                let _ = write!(out, " · <bdi>{speed:.3} km/s</bdi>");
            }
        }
        out.push_str("</small>");
    }
    fn weather_detail(
        &self,
        out: &mut String,
        weather: Option<&assessment::Weather>,
        solar: Option<&assessment::SolarFlux>,
    ) {
        let t = |key| self.t(key);
        let _ = write!(
            out,
            r#"<article><header><h3>{}</h3><a href="/environment">CelesTrak ↗</a></header>"#,
            t("env.geo")
        );
        if let Some(w) = weather {
            let _ = write!(
                out,
                "<p><bdi>Kp max {:.1} · Ap {}</bdi></p><small>{} · <bdi>{} UTC</bdi> · {} {} {}</small>",
                w.max_kp,
                w.ap.map_or("—".into(), |v| v.to_string()),
                t("sky.observed"),
                esc(&w.day),
                t("env.age"),
                w.age_days,
                if w.stale {
                    t("env.stale")
                } else {
                    String::new()
                }
            );
        } else {
            out.push_str(&t("sky.missing"))
        }
        let _ = write!(
            out,
            r#"</article><article><header><h3>{}</h3><a href="/observations">NOAA GOES ↗</a></header><small>0.1–0.8 nm</small>"#,
            t("sky.solar")
        );
        if let Some(s) = solar {
            let reading = |v: assessment::XraySample| {
                format!(
                    "<bdi>{:.2} nW/m² · GOES-{}</bdi> · {}",
                    v.flux_w_m2 * 1e9,
                    v.satellite,
                    stamp(v.at)
                )
            };
            let _ = write!(out, "<p>{}</p>", reading(s.latest));
            for (show, key) in [(s.stale, "sky.older"), (s.cached, "sky.failed")] {
                if show {
                    let _ = write!(out, "<p>⚠ {}</p>", t(key));
                }
            }
            let _ = write!(
                out,
                "<small>{} · <bdi>{} / 1440 min</bdi></small><p>max · {}</p>",
                t("sky.chart"),
                s.sampled_minutes_24h,
                s.peak_24h.map_or_else(|| t("sky.missing"), reading)
            );
        } else {
            out.push_str(&t("sky.missing"))
        }
        let _ = write!(out, "</article><small>{}</small>", t("safety.weatherNote"));
    }
    fn comparison_panel(&self, html: &mut String, r: &Assessment) {
        let Some(review) = &r.cdm else { return };
        let Some(counts) = &review.screen_counts else {
            return;
        };
        let t = |k| self.t(k);
        let _ = write!(
            html,
            r#"<template data-topic="compare"><article class="screen-compare">
        <header><h3>CDM × SOCRATES · 72 h</h3><button type="button" data-open="review" class="target-shield" title="{0}" aria-label="{0}"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="8"/><path d="M4 12h16M12 4q-8 8 0 16 8-8 0-16"/></svg></button></header>
        <div><small>{1} → {2}</small></div><div><small>CDM · {3}</small></div><div><small>SOCRATES · {4}</small></div>
        <p>{5} · <bdi>±10 min · ≤ 1 km · ≥ 1 km/s</bdi></p>"#,
            t("safety.map"),
            stamp(r.as_of),
            stamp(r.until),
            self.alert_time(&r.alert_clocks.cdm, true),
            self.alert_time(&r.alert_clocks.socrates, false),
            t("safety.forecastMatches")
        );
        if review.events == 0 {
            html.push_str(&t("ops.empty"));
        }
        for status in assessment::ScreenStatus::ALL {
            let n = counts[&status];
            if n == 0 && status != assessment::ScreenStatus::Matched {
                continue;
            }
            let mut links = String::new();
            for (i, e) in review.shortlist.iter().enumerate().filter(|(_, e)| {
                e.screen_evidence
                    .as_ref()
                    .is_some_and(|v| v.status == status)
            }) {
                let _ = write!(
                    links,
                    r##"<a href="#cdm-{i}"><bdi>#{} × #{}</bdi> {} ↗</a>"##,
                    e.ids[0],
                    e.ids[1],
                    stamp(e.tca)
                );
            }
            let row = format!(
                r#"<span>{}</span><bdi>{n}</bdi><progress value="{n}" max="{}" aria-hidden="true"></progress>"#,
                self.comparison_label(status),
                review.events.max(1)
            );
            if links.is_empty() {
                let _ = write!(html, r#"<div class="screen-row">{row}</div>"#);
            } else {
                let _ = write!(
                    html,
                    r#"<details><summary class="screen-row">{row}</summary>{links}</details>"#
                );
            }
        }
        let _ = write!(
            html,
            "<p>{} · {} / {} CDM</p><small>{}</small></article></template>",
            t("safety.review"),
            review.shortlist.len(),
            review.events,
            t("compare.note")
        );
    }
    fn safety_tiles(&self, html: &mut String, r: &Assessment, lower: u32, coverage: String) {
        let t = |k| self.t(k);
        let mut tile = |name: &str, label: String, path: &str, value: String, scope: String| {
            let _ = write!(
                html,
                r#"<button type="button" data-open="{name}" title="{label}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="{path}"/></svg><span>{label}</span><bdi>{value}</bdi><small>{scope}</small></button>"#
            );
        };
        tile(
            "cdm",
            t("safety.soon"),
            "M12 2l9 4v6q-1 6-9 10-8-4-9-10V6zM12 7v6m0 3v.1",
            count(r.cdm.as_ref().map(|v| v.within_24h)),
            format!(
                "CDM · {} / 72 h{}",
                count(r.cdm.as_ref().map(|v| v.events)),
                self.sync_warning(&r.alert_clocks.cdm)
            ),
        );
        tile(
            "soc",
            "SOCRATES".into(),
            "M3 5q9 0 18 14M3 19q9 0 18-14M3 2v6M21 16v6",
            count(r.socrates_within_1km.as_ref().map(|v| v.events)),
            format!(
                "72 h · ≤ 1 km · ≥ 1 km/s{}",
                self.sync_warning(&r.alert_clocks.socrates)
            ),
        );
        tile(
            "gp",
            t("safety.sweep"),
            "M12 2v10l7-7M8 3a10 10 0 1 0 13 6M8 8a6 6 0 1 0 10 4",
            count(r.local_sweep.as_ref().map(|v| v.events)),
            r.local_sweep.as_ref().map_or_else(
                || t("sky.unavailable"),
                |s| {
                    let pattern = if s.start.date_naive() == s.until.date_naive()
                        && s.start.date_naive() == r.as_of.date_naive()
                    {
                        "%H:%M"
                    } else {
                        "%m-%d %H:%M"
                    };
                    format!(
                        "<bdi>{} → {} UTC</bdi>",
                        s.start.format(pattern),
                        s.until.format(pattern)
                    )
                },
            ),
        );
        tile(
            "bands",
            t("safety.peak"),
            "M2 7l10-5 10 5-10 5zM2 12l10 5 10-5M2 17l10 5 10-5",
            format!("{lower}–{} km", lower + 100),
            r.bands.iter().find(|b| b.lower_km == lower).map_or_else(
                || t("sky.unavailable"),
                |b| {
                    format!(
                        "{} {} · {} {}",
                        b.objects,
                        t("entry.objects"),
                        b.debris,
                        t("launch.debris")
                    )
                },
            ),
        );
        tile(
            "data",
            t("safety.recent"),
            "M3 20h18M5 16v-4m7 4V4m7 12V8",
            coverage,
            format!(
                "GP + SupGP · {} / {}",
                count(r.recent_including_supgp),
                r.population.objects
            ),
        );
        tile(
            "entry",
            t("safety.entry"),
            "M20 3L9 14m0-7v7h7M2 21q10-6 20 0",
            count(r.tip.as_ref().map(Vec::len)),
            format!("TIP · 72 h{}", self.sync_warning(&r.alert_clocks.tip)),
        );
        let kp = r.last_observed.as_ref().map_or("—".into(), |w| {
            format!("{:.1}{}", w.max_kp, if w.stale { " ⚠" } else { "" })
        });
        let flux = r.solar_xray.as_ref().map_or("—".into(), |s| {
            format!(
                "{:.2} nW/m²{}",
                s.latest.flux_w_m2 * 1e9,
                if s.stale || s.cached { " ⚠" } else { "" }
            )
        });
        let _ = write!(
            html,
            r#"<button class="leo-match weather-tile" data-open="weather" type="button" title="{}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 12a5 5 0 1 0 10 0 5 5 0 1 0-10 0M12 1v3m0 16v3M1 12h3m16 0h3M4 4l2 2m12 12 2 2M4 20l2-2M18 6l2-2"/></svg><span>{}</span><bdi>Kp max {kp}</bdi><small dir="ltr">GOES · {flux}</small></button>"#,
            t("safety.weatherNote"),
            t("env.title")
        );
        if let Some(matched) = &r.encounter_layers.matched {
            let _ = write!(
                html,
                r#"<button class="leo-match" data-open="compare" type="button" title="{}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M11 6a7 7 0 1 0 0 12M13 6a7 7 0 1 1 0 12M12 7q-6 5 0 10 6-5 0-10"/></svg><span>{}</span><bdi>{} / {} CDM</bdi><small>SOCRATES · ±10 min</small></button>"#,
                t("safety.forecastMatches"),
                t("safety.forecastMatches"),
                matched.events,
                count(r.cdm.as_ref().map(|c| c.events))
            );
        }
    }
    fn safety_report(&self, r: &Assessment, scene: bool) -> String {
        let t = |k| self.t(k);
        let p = &r.population;
        let Some(top) = r.bands.iter().max_by_key(|b| b.objects) else {
            return String::new();
        };
        let heading = format!("LEO · {} {}", p.objects, t("entry.objects"));
        let mut html = format!(
            r#"<section class="leo" id="leo"><header><h2>{}</h2><span>{} · {}</span></header><div class="leo-numbers">"#,
            heading,
            t("safety.horizon"),
            stamp(r.as_of)
        );
        let hp = r.recent_including_supgp.map_or("—".into(), |n| {
            format!("{:.1}%", n as f64 * 100. / p.objects as f64)
        });
        if scene {
            self.safety_tiles(&mut html, r, top.lower_km, hp);
            html.push_str("</div><small>");
            html += &t("safety.overlap");
            html.push_str("</small>");
            self.comparison_panel(&mut html, r);
            html.push_str(r#"<template data-topic="weather">"#);
            self.weather_detail(&mut html, r.last_observed.as_ref(), r.solar_xray.as_ref());
            html.push_str("</template>");
            html.push_str("<template data-topic=\"gp\">");
        } else {
            let tip = r
                .tip
                .as_ref()
                .and_then(|v| v.first())
                .map_or("—".into(), |a| {
                    format!("NORAD {} · {}", a.norad, stamp(a.predicted))
                });
            for (href, label, value, sub) in [
                (
                    "#leo-cdm",
                    t("safety.soon"),
                    count(r.cdm.as_ref().map(|v| v.within_24h)),
                    format!(
                        "72 h · {} CDM · {} {}{}",
                        count(r.cdm.as_ref().map(|v| v.events)),
                        count(r.cdm.as_ref().map(|v| v.pairs)),
                        t("safety.pairs"),
                        self.sync_warning(&r.alert_clocks.cdm)
                    ),
                ),
                (
                    "#leo-bands",
                    t("safety.peak"),
                    format!("{}–{} km", top.lower_km, top.lower_km + 100),
                    format!(
                        "{} {} · {} {}",
                        top.objects,
                        t("entry.objects"),
                        top.debris,
                        t("launch.debris")
                    ),
                ),
                (
                    "#leo-data",
                    t("safety.recent"),
                    hp,
                    format!(
                        "{} / {} LEO · GP + SupGP",
                        count(r.recent_including_supgp),
                        p.objects
                    ),
                ),
                (
                    "#leo-tip",
                    t("safety.entry"),
                    count(r.tip.as_ref().map(Vec::len)),
                    format!("{tip}{}", self.sync_warning(&r.alert_clocks.tip)),
                ),
            ] {
                let _ = write!(
                    html,
                    r#"<a href="{href}"><span>{label}</span><bdi>{value}</bdi><small>{sub}</small></a>"#
                );
            }
            html.push_str("</div>");
        }
        if let Some(s) = &r.local_sweep {
            let c = &s.coverage;
            let _ = write!(
                html,
                r#"<details id="leo-sweep" class="leo-check"><summary><strong>{} · {}</strong>　{}<small>{} → {} · {} {} / {} · {} {} · {} {}</small></summary>"#,
                t("safety.sweep"),
                s.events,
                t("safety.upcoming"),
                stamp(s.start),
                stamp(s.until),
                t("safety.screened"),
                c.screened,
                c.total,
                t("safety.unscreened"),
                c.total - c.screened,
                t("safety.forecastMatches"),
                count(s.either)
            );
            let _ = write!(
                html,
                r#"<p>CelesTrak {} · Spacebook {}　|　≥ 1 km/s × {}　|　CDM {} · SOCRATES {} (±10 min)</p><small>{} · SGP4 / TEME</small>"#,
                c.celestrak,
                c.spacebook,
                s.fast,
                count(s.cdm),
                count(s.socrates),
                t("safety.distanceNote")
            );
            if let Some(v) = &s.comparison {
                let _ = write!(
                    html,
                    r#"<section class="gp-passes"><span>① GP → ② GP + SupGP · {} <bdi>{}</bdi></span><span>{} <bdi>{}</bdi> ({} {})</span><span>{} <bdi>{}</bdi></span><span>{} <bdi>{}</bdi></span></section><small>±120 s · {}</small>"#,
                    t("safety.replaced"),
                    v.replaced,
                    t("safety.bothPasses"),
                    v.both,
                    t("safety.samePass"),
                    v.unchanged,
                    t("safety.basePass"),
                    v.baseline_only,
                    t("safety.updatedPass"),
                    v.updated_only,
                    t("safety.smaller")
                );
            }
            if let Some(v) = &s.verification {
                let _ = write!(
                    html,
                    r#"<section class="gp-counts" aria-label="{}">"#,
                    t("safety.recheck")
                );
                for (status, n) in [
                    (FitStatus::Outside, v.outside),
                    (FitStatus::MultipleWithin, v.multiple_within),
                    (FitStatus::SingleWithin, v.single_within),
                    (FitStatus::Unavailable, v.unavailable),
                ] {
                    let _ = write!(html, "<span><bdi>{n}</bdi> {}</span>", t(fit_key(status)));
                }
                html.push_str("</section>");
            }
            let offset = r.cdm.as_ref().map_or(0, |c| c.shortlist.len());
            for (k, event) in s.map_events.iter().enumerate() {
                let e = &event.approach;
                let [a, b] = e.ids;
                let provenance = |j: usize| orbit_origin(&e.sources[j]);
                let pass = match &event.comparison {
                    None => String::new(),
                    Some(Match::BaselineOnly) => format!("① {} · ", t("safety.basePass")),
                    Some(Match::Unchanged) => format!("①② {} · ", t("safety.samePass")),
                    Some(Match::UpdatedOnly) => format!("② {} · ", t("safety.updatedPass")),
                    Some(Match::Both {
                        primary_updated, ..
                    }) => format!(
                        "{} · {} ",
                        t("safety.bothPasses"),
                        if *primary_updated { "②" } else { "①" }
                    ),
                };
                let matched = match (e.cdm, e.socrates) {
                    (true, true) => "CDM + SOCRATES".into(),
                    (true, false) => "CDM".into(),
                    (false, true) => "SOCRATES".into(),
                    (false, false) if s.either.is_some() => t("safety.unmatched"),
                    _ => t("sky.unavailable"),
                };
                let _ = write!(
                    html,
                    r#"<div class="gp-event" id="gp-{k}"><button hidden data-locate="{}">◎ {} ↑</button> <a href="/catalogue/{a}">{} #{a} · {}</a> × <a href="/catalogue/{b}">{} #{b} · {}</a> · {pass}<bdi>{} UTC</bdi> · <bdi>{:.1} m</bdi> · <bdi>{}</bdi> · {}<small>{} · #{a} {} · {}　/　#{b} {} · {}</small>"#,
                    offset + k,
                    t("safety.locate"),
                    esc(&event.names[0]),
                    self.kind_label(event.kinds[0]),
                    esc(&event.names[1]),
                    self.kind_label(event.kinds[1]),
                    e.tca.format("%m-%d %H:%M:%S"),
                    e.miss_km * 1000.,
                    relative_speed(e.speed_km_s),
                    matched,
                    t("cat.epoch"),
                    provenance(0),
                    stamp(e.epochs[0]),
                    provenance(1),
                    stamp(e.epochs[1])
                );
                if let Some(Match::Both {
                    primary_updated,
                    other,
                }) = &event.comparison
                {
                    let _ = write!(
                        html,
                        "<small>{} <bdi>{} UTC · {:.1} m · {}</bdi>　#{a} {} · {}　/　#{b} {} · {}</small>",
                        if *primary_updated { "①" } else { "②" },
                        other.tca.format("%m-%d %H:%M:%S"),
                        other.miss_km * 1000.,
                        relative_speed(other.speed_km_s),
                        orbit_origin(&other.sources[0]),
                        stamp(other.epochs[0]),
                        orbit_origin(&other.sources[1]),
                        stamp(other.epochs[1])
                    );
                }
                if let Some(v) = &event.review {
                    self.orbit_check(&mut html, &v.check, Some(v))
                }
                html.push_str("</div>");
            }
            html.push_str("</details>");
            self.encounter_groups(
                &mut html,
                s.by_kind.as_deref().unwrap_or_default(),
                "gp",
                s.map_events.iter().map(|e| e.kinds),
            );
        }
        if scene {
            if r.local_sweep.is_none() {
                html += &t("sky.unavailable");
            }
            html.push_str(r#"</template><template data-topic="cdm" data-label="CDM · 72 h">"#);
        }
        if let Some(next) = r.cdm.as_ref().and_then(|v| v.earliest.as_ref()) {
            let _ = write!(
                html,
                r#"<div class="leo-next"><strong>{} · CDM</strong><a href="/catalogue/{}">{} #{}</a> × <a href="/catalogue/{}">{} #{}</a><bdi>{}</bdi><span>{} · {}</span><span>{} · {} · {}</span></div>"#,
                t("safety.next"),
                next.ids[0],
                esc(&next.names[0]),
                next.ids[0],
                next.ids[1],
                esc(&next.names[1]),
                next.ids[1],
                stamp(next.tca),
                t("sky.distance"),
                next.miss_km
                    .map_or("—".into(), |d| format!("{:.1} m", d * 1000.)),
                t("safety.issued"),
                issue_age(next.issued, r.as_of, &t("env.stale")),
                t("safety.verify")
            );
        }
        if !scene {
            html.push_str("<div class=\"leo-layout\">");
        }
        html.push_str("<article id=\"leo-cdm\">");
        for (cdm, source, clock, review) in [
            (true, "Space-Track CDM", &r.alert_clocks.cdm, r.cdm.as_ref()),
            (
                false,
                "CelesTrak SOCRATES · ≤ 1 km · ≥ 1 km/s",
                &r.alert_clocks.socrates,
                r.socrates_within_1km.as_ref(),
            ),
        ] {
            if scene && !cdm {
                html.push_str(
                    r#"</article></template><template data-topic="soc" data-label="SOCRATES · 72 h"><article id="leo-soc">"#,
                );
            }
            let _ = write!(
                html,
                "<h3>{}</h3><small>{source} · {}</small>",
                if cdm {
                    t("safety.review")
                } else {
                    t("sky.predicted")
                },
                self.alert_time(clock, cdm)
            );
            if !cdm {
                let label = t("sky.near");
                let _ = write!(
                    html,
                    r#"<a class="target-shield" href="/screening/socrates" title="SOCRATES · {label}" aria-label="SOCRATES · {label}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 5h2m3 0h13M3 12h2m3 0h13M3 19h2m3 0h13"/></svg></a>"#
                );
            }
            if !cdm && let Some(k) = &r.keeptrack_summary {
                let note = t("safety.digest");
                let stale = if k.stale {
                    format!("⚠ {}", t("env.stale"))
                } else {
                    String::new()
                };
                let _ = write!(
                    html,
                    r#"<details class="digest"><summary title="{note}">KeepTrack · {} · <bdi>{} / {}</bdi> {stale}</summary>
                <small>{note}</small><p>LEO · {} · <bdi>±10 min</bdi></p>
                <p>{} · <bdi>{}</bdi></p><small>KeepTrack · {}<br>SOCRATES · {}</small><small>{}</small></details>"#,
                    t("safety.forecastMatches"),
                    count(k.matched),
                    k.events,
                    t("safety.horizon"),
                    t("catalogue.noMatch"),
                    count(k.unmatched),
                    stamp(k.received_at),
                    k.full_confirmed.map_or_else(|| t("sky.unavailable"), stamp),
                    t("compare.note")
                );
            }
            if let Some(v) = review {
                if !cdm {
                    let _ = write!(
                        html,
                        "<p>{} {} · {} {}</p>",
                        v.events,
                        t("ops.events"),
                        v.pairs,
                        t("safety.pairs")
                    );
                }
                if cdm {
                    let _ = write!(
                        html,
                        "<p>{} · {} ≥ 24 h · {} {}</p>",
                        t("safety.verify"),
                        t("safety.issued"),
                        v.issued_over_24h_ago,
                        t("ops.events")
                    );
                }
                self.encounter_groups(
                    &mut html,
                    &v.by_kind,
                    if cdm { "cdm" } else { "soc" },
                    v.shortlist.iter().map(|e| e.kinds),
                );
                self.coverage_summary(&mut html, v);
                self.event_list(&mut html, v, cdm, r);
            } else {
                let _ = write!(html, "<p>{}</p>", t("sky.unavailable"));
            }
            let _ = write!(
                html,
                "<p class=\"sky-note\">{}</p>",
                if cdm {
                    t("safety.caution")
                } else {
                    t("sky.caution")
                }
            );
        }
        html += if scene {
            "</article></template>"
        } else {
            "</article><div>"
        };
        let _ = write!(
            html,
            r#"<article id="leo-bands"><header><h3>{}</h3>{}</header><div class="leo-types">"#,
            t("pop.stats"),
            if scene {
                String::new()
            } else {
                format!(r#"<a href="/globe?view=leo">{} ↗</a>"#, t("globe.title"))
            }
        );
        for (key, n, class) in [
            ("launch.payload", p.payloads, "pay"),
            ("launch.debris", p.debris, "deb"),
            ("launch.rocket", p.rocket_bodies, "rb"),
        ] {
            let _ = write!(
                html,
                "<span><i class=\"{class}\"></i>{} <b>{n}</b></span>",
                t(key)
            );
        }
        html.push_str("</div>");
        if let Some(peak) = r
            .bands
            .iter()
            .max_by_key(|b| b.debris)
            .filter(|b| b.debris > 0)
        {
            let _ = write!(
                html,
                "<p class=\"leo-line\">{} <bdi>{}–{} km · {}</bdi></p>",
                t("safety.debris"),
                peak.lower_km,
                peak.lower_km + 100,
                peak.debris
            );
        }
        html.push_str("<div class=\"leo-bars\" dir=\"ltr\">");
        for b in &r.bands {
            let lo = b.lower_km;
            let hi = lo + 100;
            let mut epochs=b.epoch_gaps.as_ref().map(|g| format!(r#" data-recent="{}" data-delayed="{}" data-old="{}" data-unavailable="{}""#,count(b.recent_including_supgp),g.over_24_to_72h,g.over_72h,g.unavailable)).unwrap_or_default();
            if let Some(s) = b.recent_providers {
                let _ = write!(
                    epochs,
                    r#" data-celestrak="{}" data-track="{}" data-book="{}" data-multiple="{}""#,
                    s.celestrak_only, s.space_track_only, s.spacebook_only, s.multiple
                );
            }
            let label = format!(
                "{lo}–{hi} km · {} {} · {} {} · {} {} / {}",
                t("entry.objects"),
                b.objects,
                t("launch.debris"),
                b.debris,
                t("safety.recent"),
                count(b.recent_including_supgp),
                b.objects
            );
            let _ = write!(
                html,
                r#"<button disabled data-band="{lo}" data-total="{}"{epochs} aria-label="{label}" title="{label}">"#,
                b.objects
            );
            let _ = write!(
                html,
                r#"<svg viewBox="0 0 20 100" preserveAspectRatio="none" role="img" aria-label="{lo}–{hi} km · {}"><title>{lo}–{hi} km · {}</title>"#,
                b.objects, b.objects
            );
            let mut y = 100.;
            for (class, n) in [
                ("pay", b.payloads),
                ("deb", b.debris),
                ("rb", b.rocket_bodies),
                ("unk", b.unknown),
            ] {
                let h = n as f64 * 100. / top.objects as f64;
                y -= h;
                let _ = write!(
                    html,
                    r#"<rect x="1" width="18" y="{y:.3}" height="{h:.3}" class="{class}"/>"#
                );
            }
            html.push_str(r#"<rect class="band-selection" x="1" width="18" y="100" height="0"/></svg></button>"#);
        }
        let _ = write!(
            html,
            r#"</div><div class="leo-axis" dir="ltr"><span>0</span><span>500</span><span>1,000</span><span>1,500</span><span>2,000 km</span></div><p class="sky-note">{}</p><details><summary>{}</summary><div class="env-scroll"><table><thead><tr><th>km</th><th>{}</th><th>{}</th><th>{}</th><th>{}</th><th>?</th><th>{}</th><th>GP</th><th>+ SupGP</th><th>24 &lt; Δt ≤ 72 h</th><th>&gt; 72 h</th><th>{} · {}</th></tr></thead><tbody>"#,
            t("safety.note"),
            t("safety.bands"),
            t("entry.objects"),
            t("launch.payload"),
            t("launch.debris"),
            t("launch.rocket"),
            t("safety.recent"),
            t("cat.epoch"),
            t("safety.unresolved")
        );
        for b in &r.bands {
            let gaps = b.epoch_gaps.as_ref();
            let _ = write!(
                html,
                "<tr><th><bdi>{}–{}</bdi></th><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                b.lower_km,
                b.lower_km + 100,
                b.objects,
                b.payloads,
                b.debris,
                b.rocket_bodies,
                b.unknown,
                count(b.recent_including_supgp),
                count(b.recent_elements),
                count(b.recent_supgp_only),
                count(gaps.map(|g| g.over_24_to_72h)),
                count(gaps.map(|g| g.over_72h)),
                count(gaps.map(|g| g.unavailable))
            );
        }
        let _ = write!(
            html,
            r#"</tbody></table></div><small>{}</small></details></article>"#,
            t("pop.note"),
        );
        if scene {
            html.push_str(r#"<template data-topic="data">"#);
        }
        if let Some(first) = r.pod_validation.first() {
            let total: usize = r.pod_validation.iter().map(|v| v.samples).sum();
            let _ = write!(
                html,
                r#"<article id="leo-pod"><h3>{}</h3><p class="leo-line">Sentinel‑1C / 1D<strong>{} {}</strong></p><small>Spacebook TLE · {}</small><p class="sky-note">{}</p><div class="env-scroll"><table><thead><tr><th>UTC</th><th>{}</th><th>1C · RMS</th><th>1D · RMS</th></tr></thead><tbody>"#,
                t("safety.pod"),
                total,
                t("safety.samples"),
                stamp(first.archived),
                t("safety.podNote"),
                t("safety.lead")
            );
            for [a, b] in r.pod_validation.as_chunks::<2>().0 {
                let low = (a.start.min(b.start) - a.archived).num_hours();
                let high = ((a.end.max(b.end) - a.archived).num_seconds() + 3599) / 3600;
                let _ = write!(
                    html,
                    r#"<tr><td>{}</td><td><bdi>{low}–{high} h</bdi></td><td><bdi>{:.0} m</bdi></td><td><bdi>{:.0} m</bdi></td></tr>"#,
                    a.start.format("%m-%d"),
                    a.rms_m,
                    b.rms_m
                );
            }
            html.push_str(r#"</tbody></table></div><small><a href="https://registry.opendata.aws/s1-orbits/">Copernicus Sentinel‑1 · AUX_RESORB</a></small></article>"#);
        }
        if let Some(c) = &r.operator_coverage {
            let _ = write!(
                html,
                r#"<article id="leo-fits"><h3>{}</h3><p class="leo-line">{}<strong>{} / {} LEO</strong></p><small>CelesTrak GP × SupGP · {}</small><p class="sky-note">{}</p><div class="env-scroll"><table><thead><tr><th>SupGP</th><th>{}</th><th>P50</th><th>P95</th></tr></thead><tbody>"#,
                t("safety.separation"),
                t("safety.paired"),
                c.compared_leo,
                c.matched_leo,
                stamp(r.as_of),
                t("safety.fitNote"),
                t("safety.paired")
            );
            for (key, f) in &c.feeds {
                let _ = write!(
                    html,
                    "<tr><th>{}</th><td><bdi>{} / {}</bdi></td><td><bdi>{}</bdi></td><td><bdi>{}</bdi></td></tr>",
                    group(key),
                    f.compared_leo,
                    f.matched_leo,
                    distance(f.median_km),
                    distance(f.p95_km)
                );
            }
            let _ = write!(
                html,
                "</tbody></table></div><details><summary>{}</summary>",
                t("sky.sync")
            );
            for key in c.feeds.keys() {
                let _ = write!(
                    html,
                    "<p class=\"leo-line\">{} <small>{}</small></p>",
                    group(key),
                    age(r.fetched.get(key).copied(), r.as_of, &t("env.stale"))
                );
            }
            html += "</details></article>";
        }
        if !scene {
            self.weather_detail(&mut html, r.last_observed.as_ref(), r.solar_xray.as_ref());
            html.push_str(r#"<article id="leo-tip">"#);
            let _ = write!(
                html,
                r#"<header><h3>{}</h3><a href="/reentry">TIP ↗</a></header><small>Space-Track · {}</small>"#,
                t("safety.entry"),
                self.alert_time(&r.alert_clocks.tip, true)
            );
            if let Some(list) = &r.tip {
                for e in list.iter().take(4) {
                    let _ = write!(
                        html,
                        r#"<p class="leo-line"><a href="/catalogue/{}">NORAD {}</a> {} <small>{} · {} min</small></p>"#,
                        e.norad,
                        e.norad,
                        stamp(e.predicted),
                        t("entry.window"),
                        e.window_min.map_or("—".into(), |n| n.to_string())
                    );
                }
            } else {
                html += &t("sky.unavailable")
            }
            html.push_str("</article>");
        }
        let _ = write!(
            html,
            "<article id=\"leo-data\"><h3>{}</h3><small>{}</small>",
            t("safety.recent"),
            t("sky.sync")
        );
        if let Some(extra) = r.recent_supgp_only {
            let _ = write!(
                html,
                r#"<p class="leo-line">GP <b>{}</b>　SupGP <b>+{extra}</b>　Σ <b>{}</b></p>"#,
                count(p.recent_elements),
                count(r.recent_including_supgp)
            );
        }
        for (name, key, id) in [
            ("CelesTrak SATCAT", "satcat", ""),
            ("Space-Track GP", "space-track-gp", "space-track"),
            ("Spacebook OMM", "spacebook-omm", "spacebook-omm"),
            ("CelesTrak GP", "gp", "gp"),
        ] {
            let _ = write!(
                html,
                "<p class=\"leo-line\">{name} <b>{}</b><small>{}</small></p>",
                if id.is_empty() {
                    p.objects.to_string()
                } else {
                    count(r.recent_by_source.get(id).copied())
                },
                age(r.fetched.get(key).copied(), r.as_of, &t("env.stale"))
            );
        }
        let _ = write!(
            html,
            "</article><article><h3>{}</h3><small>CelesTrak SATCAT · NORAD + COSPAR</small>",
            t("safety.match")
        );
        for (key, name) in [
            ("space-track-satcat", "Space-Track"),
            ("public-spacebook-satcat", "Spacebook"),
            ("discos-objects", "ESA DISCOS"),
            ("keeptrack-catalogue", "KeepTrack"),
        ] {
            let _ = write!(
                html,
                "<p class=\"leo-line\">{name} <b>{}</b></p>",
                count(r.identities.get(key).map(|v| v.matched))
            );
            if let Some(v) = r.identities.get(key) {
                let _ = write!(
                    html,
                    "<small>{} {} · {} {}<br>{}</small>",
                    t("safety.conflict"),
                    v.conflict,
                    t("safety.unresolved"),
                    v.unresolved,
                    age(r.fetched.get(key).copied(), r.as_of, &t("env.stale"))
                );
            }
        }
        html += if scene {
            "</article></template></section>"
        } else {
            "</article></div></div></section>"
        };
        html
    }
    fn orbit_check(&self, html: &mut String, check: &CrossCheck, local: Option<&PairReview>) {
        let t = |s| self.t(s);
        let value = if check.estimates.is_empty() {
            t("sky.unavailable")
        } else {
            check
                .estimates
                .iter()
                .map(|s| {
                    if s.miss_km > 1. && s.miss_km < 1.001 {
                        "&gt; 1 km".to_owned()
                    } else {
                        format!("{:.1} m", s.miss_km * 1000.)
                    }
                })
                .collect::<Vec<_>>()
                .join(" / ")
        };
        let status = local.map_or(String::new(), |v| {
            let label = t(fit_key(v.status));
            if v.status == FitStatus::Outside {
                format!(r#" · <strong class="fit-outside">{label}</strong>"#)
            } else {
                format!(" · {label}")
            }
        });
        let _ = write!(
            html,
            r#"<details class="leo-check"><summary>{}{status} · <bdi>{value}</bdi></summary><small>SGP4 ±120 s · {}</small>"#,
            t("safety.recheck"),
            t("safety.merged")
        );
        for s in &check.estimates {
            let mut sources = s.sources.join(" + ");
            if let Some(review) = local
                && s.sources.contains(&"SupGP")
            {
                for f in review.supgp_feeds.iter().flatten() {
                    sources.push_str(" · ");
                    sources.push_str(&group(f));
                }
            }
            let _ = write!(
                html,
                "<p><bdi>{}</bdi><small>{:.1} m · Δt {:+.3} s · {}</small><small>{} · {} / {}</small></p>",
                sources,
                s.miss_km * 1000.,
                s.offset_s,
                relative_speed(s.speed_km_s),
                t("cat.epoch"),
                issued_stamp(s.epochs[0]),
                issued_stamp(s.epochs[1])
            );
        }
        let reason = |gap| self.gap_reason(gap);
        for (site, gap) in &check.gaps {
            if let Some(inputs) = check.input_gaps.get(site) {
                for input in inputs {
                    let epoch = input
                        .epoch
                        .map_or_else(String::new, |t| format!(" · {}", issued_stamp(t)));
                    let _ = write!(
                        html,
                        "<small>{site} · <bdi>#{}</bdi> · {}{epoch}</small>",
                        input.norad_id,
                        reason(input.reason)
                    );
                }
            } else {
                let _ = write!(html, "<small>{site} · {}</small>", reason(*gap));
            }
        }
        *html += "</details>";
    }
    fn event_list(&self, html: &mut String, v: &Review, cdm: bool, report: &Assessment) {
        let t = |k| self.t(k);
        if v.shortlist.is_empty() {
            *html += &format!("<p>{}</p>", t("ops.empty"));
            return;
        }
        for (i, e) in v.shortlist.iter().enumerate() {
            if i == 3 {
                *html += &format!(
                    "<details><summary>{} · +{}</summary>",
                    t("ops.events"),
                    v.shortlist.len() - 3
                );
            }
            if cdm {
                let _ = write!(
                    html,
                    r#"<div class="leo-event" id="cdm-{i}"><div><button hidden data-locate="{i}">◎ {} ↑</button> "#,
                    t("safety.locate")
                );
            } else {
                let _ = write!(
                    html,
                    r#"<div class="leo-event" id="soc-{i}"><div>{}"#,
                    self.pair_control(e.ids)
                );
            }
            for j in 0..2 {
                let n = e.ids[j];
                let name = esc(&e.names[j]);
                if j == 1 {
                    *html += " × "
                }
                let _ = write!(
                    html,
                    r#"<a href="/catalogue/{n}"><bdi>{name} <small>#{n} · {}</small></bdi></a>"#,
                    self.kind_label(e.kinds[j])
                );
            }
            let metric = if cdm {
                format!("{} <bdi>{}</bdi>", t("ops.pc"), probability(e.pc))
            } else {
                format!(
                    "{} <bdi>{:.2} km/s</bdi>",
                    t("ops.speed"),
                    e.speed_km_s.unwrap_or_default()
                )
            };
            let _ = write!(
                html,
                "</div><div class=\"leo-line\"><span>{}</span><b>{}</b></div><small>{} · {metric}</small>",
                stamp(e.tca),
                e.miss_km
                    .map_or("—".into(), |v| format!("{:.1} m", 1000. * v)),
                t("sky.distance")
            );
            if cdm {
                let _ = write!(
                    html,
                    "<small>{} · {}</small>",
                    t("safety.issued"),
                    issue_age(e.issued, report.as_of, &t("env.stale"))
                );
                if let Some(old) = &e.previous {
                    let _ = write!(
                        html,
                        "<small>{} · {} · {} · Pc {}</small>",
                        t("safety.prior"),
                        issued_stamp(old.issued),
                        old.miss_km
                            .map_or("—".into(), |d| format!("{:.1} m", d * 1000.)),
                        probability(old.pc)
                    );
                }
                self.screen_note(html, e);
            }
            self.orbit_check(html, &e.cross_check, None);
            for d in &e.fit_differences {
                let _ = write!(
                    html,
                    r#"<details class="leo-check"><summary>#{} · {} · <bdi>{}</bdi></summary><small>{} · {}</small><small>GP · {}</small><small>SupGP · {} · {}</small></details>"#,
                    d.norad,
                    t("safety.separation"),
                    distance(Some(d.separation_km)),
                    stamp(d.at),
                    t("safety.fitNote"),
                    stamp(d.gp_epoch),
                    group(&d.feed),
                    stamp(d.supgp_epoch)
                );
            }
            *html += "</div>";
        }
        if v.shortlist.len() > 3 {
            *html += "</details>"
        }
    }
}
