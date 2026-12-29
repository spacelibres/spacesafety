//! One shared epoch. Earth orientation forecasts remain strictly display-only.
use super::*;
use crate::fleet::{Coverage, observed};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use spacesafety_gp::chrono::{DateTime, Utc};
use std::fmt::Write;

#[cfg(test)]
mod tests;
const LIMIT: usize = 50_000;
#[derive(Default)]
struct Snapshot {
    dots: Vec<Dot>,
    coverage: Coverage,
}
struct Dot {
    norad: u64,
    metres: [i32; 3],
    height_km: i32,
    inertial_cm_s: [i32; 3],
}
impl Snapshot {
    // Keep only the review set in memory, in event order for the dialog.
    fn unplaced(&self, pairs: &[[u32; 2]]) -> Vec<u32> {
        let mut pending: std::collections::HashSet<_> = pairs.iter().flatten().copied().collect();
        for dot in &self.dots {
            if pending.is_empty() {
                return Vec::new();
            }
            if let Ok(id) = u32::try_from(dot.norad) {
                pending.remove(&id);
            }
        }
        pairs
            .iter()
            .flatten()
            .copied()
            .filter(|id| pending.remove(id))
            .collect()
    }

    fn total(&self) -> usize {
        self.coverage.counts.total()
    }
    #[cfg(test)]
    fn read(
        db: &Connection,
        q: &str,
        all: bool,
        instant: DateTime<Utc>,
        transform: &crate::frames::Transform,
    ) -> Api<Self> {
        Self::collect(db, q, all, instant, transform, false, false)
    }
    fn collect(
        db: &Connection,
        q: &str,
        all: bool,
        instant: DateTime<Utc>,
        transform: &crate::frames::Transform,
        protected: bool,
        current: bool,
    ) -> Api<Self> {
        let mut snapshot = Self::default();
        let sql = snapshot
            .coverage
            .scene_query(db, protected, all, instant, current)?
            .ok_or_else(|| Failure::missing("no catalogue snapshot".into()))?;
        let mut stmt = db.prepare(&sql)?;
        let complete = snapshot.coverage.scan(
            &mut stmt.query([q])?,
            all,
            instant,
            transform,
            LIMIT,
            |norad, metres, height_km, inertial_cm_s| {
                snapshot.dots.push(Dot {
                    inertial_cm_s,
                    norad,
                    metres,
                    height_km,
                });
            },
        )?;
        if !complete {
            return Err(Failure::bad("over 50000 targets, narrow the search"));
        }
        Ok(snapshot)
    }
    // Numeric wire rows only. Merge overlapping pixels in the static SVG.
    #[cfg(test)]
    fn layers(&self) -> (String, String) {
        self.wire(false, true)
    }
    fn wire(&self, motion: bool, project: bool) -> (String, String) {
        let mut data = String::from("[");
        let mut path = String::new();
        let mut used = project.then(|| vec![false; 360 * 180]);
        for d in &self.dots {
            let [x, y, z] = d.metres;
            if data.len() > 1 {
                data.push(',')
            }
            write!(data, "[{},{x},{y},{z},{}", d.norad, d.height_km).unwrap();
            if motion {
                let [vx, vy, vz] = d.inertial_cm_s;
                write!(data, ",{vx},{vy},{vz}").unwrap();
            }
            data.push(']');
            let Some(used) = used.as_mut() else {
                continue;
            };
            let [x, y, z] = d.metres.map(f64::from);
            let col = ((180. + y.atan2(x).to_degrees()) as usize) % 360;
            let row = ((90. - z.atan2(x.hypot(y)).to_degrees()) as usize).min(179);
            if !std::mem::replace(&mut used[row * 360 + col], true) {
                write!(path, "M{col} {row}h1").unwrap()
            }
        }
        data.push(']');
        (data, path)
    }
}
impl Page<'_> {
    pub(super) fn globe(&self, db: &Connection) -> Api<String> {
        self.render_globe(db, false)
    }
    pub(super) fn render_globe(&self, db: &Connection, protected: bool) -> Api<String> {
        self.globe_with_markers(db, protected, &[])
    }
    pub(super) fn globe_with_markers(
        &self,
        db: &Connection,
        protected: bool,
        pairs: &[[u32; 2]],
    ) -> Api<String> {
        let t = |key| self.t(key);
        let title = t("globe.title");
        let q = utf8_percent_encode(self.q, NON_ALPHANUMERIC);
        let current = |on: bool| if on { r#"aria-current="page""# } else { "" };
        let scope = if self.all_gp { "all" } else { "leo" };
        let mut out = format!(
            r#"<section class="sky-wrap sky-globe"><div class="sky-toolbar"><h1>{title}</h1><nav class="sky-switch"><a href="?scope=leo&amp;q={q}" {}>LEO</a><a href="?scope=all&amp;q={q}" {}>{} GP</a></nav></div>
<form class="sky-search"><input type="hidden" name="scope" value="{scope}"><input type="search" name="q" maxlength="80" aria-label="{3}" placeholder="{3}" value="{4}"><button>{5}</button></form><p>{6}</p>"#,
            current(!self.all_gp),
            current(self.all_gp),
            t("pop.any"),
            t("sky.find"),
            esc(self.q),
            t("nav.searchLabel"),
            t("globe.note")
        );
        let unavailable = t("sky.unavailable");
        let now: DateTime<Utc> = std::time::SystemTime::now().into();
        let now = DateTime::from_timestamp(now.timestamp(), 0).unwrap();
        let Some((instant, transform, issued)) = observed(db)?.and_then(|dt| {
            if now > dt
                && let Ok((tr, issued)) = crate::frames::display::forecast(db, now, dt)
            {
                return Some((now, tr, Some(issued)));
            }
            let dt = dt.min(now);
            crate::frames::Orientation::default()
                .at(db, dt.timestamp_millis())
                .ok()
                .map(|tr| (dt, tr, None))
        }) else {
            return Ok(out + &format!("<p>EOP · {unavailable}</p></section>"));
        };
        let snapshot = Snapshot::collect(
            db,
            self.q,
            self.all_gp,
            instant,
            &transform,
            protected,
            instant == now,
        )?;
        let home = self.path == "/";
        let mut feeds = if protected {
            format!(
                "CelesTrak GP {} · Space-Track GP {} · SATCAT · CelesTrak EOP",
                snapshot.coverage.shown_ct(),
                snapshot.coverage.track
            )
        } else if snapshot.coverage.book > 0 || snapshot.coverage.supgp > 0 {
            format!(
                "CelesTrak GP {} · SATCAT · EOP",
                snapshot.coverage.shown_ct()
            )
        } else {
            "CelesTrak GP · SATCAT · EOP".into()
        };
        if snapshot.coverage.book > 0 {
            write!(feeds, " · Spacebook OMM {}", snapshot.coverage.book).unwrap();
        }
        if snapshot.coverage.supgp > 0 {
            write!(feeds, " · CelesTrak SupGP {}", snapshot.coverage.supgp).unwrap();
        }
        let motion = instant == now && snapshot.dots.len() <= 38000 && !snapshot.dots.is_empty();
        let mode = if let Some(date) = issued {
            format!(
                "{} · Spacebook EOP · {}",
                t("globe.predicted"),
                date.format("%m-%d %H:%M UTC")
            )
        } else {
            t("globe.archive")
        };
        let mut clock = format!(r#"<bdi id="globe-time">{instant}</bdi><small>{mode}</small>"#);
        if motion {
            let _ = write!(
                clock,
                r#"<div class="globe-clock"><button hidden id="motion" data-play="{}" data-pause="{}" data-stopped="{}">{}</button><a href="">{}</a></div>"#,
                t("play.start"),
                t("play.pause"),
                t("ops.blocked"),
                t("play.pause"),
                t("globe.refresh")
            );
        }
        write!(out,r#"<article class="sky-item sky-replay"><div class="sky-line">{clock}<small>{feeds} · SGP4 → ITRF</small></div>"#).unwrap();
        let counts = snapshot.coverage.counts;
        let shown = t("globe.shown");
        let missing = t("globe.missing");
        let failed = t("ops.failed");
        let future = t("globe.future");
        let back = t("globe.back");
        let timing = |c: crate::fleet::Counts| {
            let mut info = String::new();
            if c.future > 0 {
                write!(info, "<span>{future} <bdi>{}</bdi></span>", c.future).unwrap();
            }
            if c.back_propagated > 0 {
                write!(info, "<span>{back} <bdi>{}</bdi></span>", c.back_propagated).unwrap();
            }
            if info.is_empty() {
                info
            } else {
                format!(r#"<div class="sky-line">{info}</div>"#)
            }
        };
        let total = snapshot.total();
        if total > 0 {
            let ratio = 100.0 * counts.shown as f64 / total as f64;
            write!(out,r#"<div class="sky-line"><strong>{shown} <bdi>{} / {total} · {ratio:.1}%</bdi></strong><span>{missing} <b>{}</b> · <bdi>|Δt| &gt; 7 d</bdi> {} · {failed} {}</span></div>"#,counts.shown,counts.missing,counts.stale,counts.failed).unwrap();
            out.push_str(&timing(counts));
            if !self.all_gp {
                if snapshot.coverage.supplement > 0 {
                    write!(
                        out,
                        "<p>{} <b>{}</b></p>",
                        t("globe.extra"),
                        snapshot.coverage.supplement
                    )
                    .unwrap()
                }
                write!(
                    out,
                    r#"<details><summary>{}</summary><div class="sky-cards">"#,
                    t("obj.class")
                )
                .unwrap();
                for (key, c) in [
                    "launch.payload",
                    "launch.debris",
                    "launch.rocket",
                    "risk.unknown",
                ]
                .into_iter()
                .zip(snapshot.coverage.classes)
                {
                    let n = c.total();
                    if n == 0 {
                        continue;
                    }
                    let label = t(key);
                    write!(out,r#"<article class="sky-item"><div class="sky-line"><strong>{label}</strong><bdi>{} / {n}</bdi></div><progress aria-label="{label} · {shown}" max="{n}" value="{}"></progress><p>{missing} {} · <bdi>|Δt| &gt; 7 d</bdi> {} · {failed} {}</p>{}</article>"#,c.shown,c.shown,c.missing,c.stale,c.failed,timing(c)).unwrap()
                }
                out.push_str("</div></details>");
            }
        }
        let Some(first) = snapshot.dots.first() else {
            if total > 0 {
                return Ok(out + "</article></section>");
            }
            return Ok(out + &format!("<p>{}</p></article></section>", t("ops.empty")));
        };
        if home {
            let zin = t("scene.zoomIn");
            let zout = t("scene.zoomOut");
            out = format!(
                r##"<section class="sky-globe world"><article class="sky-replay">
<div class="world-search"><h1>{title} <bdi>3D</bdi></h1>
<form action="/globe" class="sky-search"><input type="hidden" name="scope" value="all"><input type="search" name="q" maxlength="80" aria-label="{0}" placeholder="{0}"><button>{1}</button></form>
<nav class="sky-switch"><a href="/globe?scope=all" aria-current="page">{2} GP</a><a href="/globe?scope=leo">LEO</a><a href="#leo">{3} ↓</a></nav></div>
<div class="world-zoom"><button id="closer" aria-label="{zin}">+</button><button id="farther" aria-label="{zout}">−</button></div>
<div class="world-info"><strong>{shown} <bdi>{4} / {total}</bdi></strong>{clock}<details><summary>{5}</summary>{feeds} · SGP4 → ITRF<br>{6}<br>{missing} {7} · |Δt| &gt; 7 d {8} · {failed} {9}{10}</details></div>"##,
                t("sky.find"),
                t("nav.searchLabel"),
                t("pop.any"),
                t("safety.title"),
                counts.shown,
                t("safety.forecast"),
                t("globe.note"),
                counts.missing,
                counts.stale,
                counts.failed,
                timing(counts)
            );
        }
        let (data, path) = snapshot.wire(motion, !home);
        let wasm = replay::resource("/viewer/clock.wasm").is_some();
        let preview = if home {
            let pending = if wasm {
                t("globe.loading")
            } else {
                format!("3D · {unavailable}")
            };
            format!(
                r#"<span id="globe-loading" role="status" dir="auto" data-error="3D · {unavailable}">{pending}</span>"#
            )
        } else {
            format!(
                r#"<svg id="trace" viewBox="0 0 360 180" role="img" aria-label="{title}"><path d="M0 90H360M180 0V180" stroke="var(--text)" opacity=".25"/><path d="{path}" stroke="var(--primary)" fill="none"/></svg>"#
            )
        };
        let excluded = if home && !protected {
            serde_json::to_string(&snapshot.coverage.omitted).unwrap()
        } else {
            "{}".to_owned()
        };
        let fallback_hidden = if home { " hidden" } else { "" };
        let frame = serde_json::json!({"ms":instant.timestamp_millis(),"axes":transform.axes(false),"motion":motion,"unplaced":snapshot.unplaced(pairs)});
        let id = first.norad;
        write!(out,r#"<div class="sky-stage" data-frame='{frame}' data-fleet='{data}' data-omitted='{excluded}' dir="ltr">{preview}<canvas id="earth" hidden aria-label="{title}"></canvas></div>
<div class="sky-line"><a id="target" href="/catalogue/{id}">NORAD {id} →</a><span>{} ≈ <bdi id="height">{} km</bdi></span></div>
<div id="transport" hidden dir="ltr"><button id="back">−1</button><input type="range" min="0" max="{}" value="0" aria-label="NORAD"><button id="forward">+1</button></div>
<small id="fallback"{fallback_hidden}>Wasm · {unavailable}</small><small id="flat" hidden>3D · {unavailable}</small><small> · SpaceEyes / Natural Earth</small></article></section>"#,t("orbit.Alt"),first.height_km,snapshot.dots.len()-1).unwrap();
        if wasm {
            let models = if home {
                // Discover SpaceEyes before parsing the large numeric fleet attribute.
                let version = env!("CARGO_PKG_VERSION");
                out.insert_str(0, &format!(r#"<link rel="modulepreload" href="/viewer/spaceeyes.js?v={version}"><link rel="preload" as="fetch" type="application/wasm" crossorigin href="/viewer/spaceeyes_bg.wasm?v={version}"><link rel="preload" as="fetch" type="application/wasm" crossorigin href="/viewer/clock.wasm?v={version}">"#));
                String::new()
            } else {
                self.suggestions(db, snapshot.dots.iter().map(|d| d.norad))?
            };
            if !models.is_empty() {
                out += &models;
                out += gallery::inspect::SCRIPT;
            }
            out += replay::BRIDGE
        }
        if out.len() > 3 * 1024 * 1024 - 65536 {
            return Err(Failure::bad("snapshot too large, narrow the search"));
        }
        Ok(out)
    }
}
