//! Public ITC preview only. Sampling stays on the supplied UTC grid.
use super::*;
use spacesafety::Sample;
use std::fmt::Write;
pub(super) const BRIDGE: &str = concat!(
    r#"<script defer src="/viewer/bridge.js?v="#,
    env!("CARGO_PKG_VERSION"),
    r#""></script>"#
);
#[cfg(test)]
mod clock;
#[cfg(test)]
mod tests;
pub(super) fn id(path: &str) -> Option<&str> {
    path.strip_prefix("/replay/")
        .filter(|v| trajectories::valid(v))
}
pub(super) fn resource(path: &str) -> Option<(&'static str, &'static [u8])> {
    if path == "/viewer/icon.svg" {
        return Some(("image/svg+xml", include_bytes!("icon.svg")));
    }
    if path == "/viewer/inspect.js" {
        return Some(("text/javascript", include_bytes!("gallery/inspect.js")));
    }
    if path == "/viewer/bridge.js" {
        return Some(("text/javascript", include_bytes!("replay/bridge.js")));
    }
    include!(concat!(env!("OUT_DIR"), "/replay_assets.rs"))
}

#[derive(serde::Serialize)]
struct Point {
    ms: i64,
    metres: [f64; 3],
    axes: [[f64; 3]; 3],
    km: f64,
    x: f64,
    y: f64,
}

fn track(db: &Connection, samples: &[Sample]) -> crate::Result<Vec<Point>> {
    let first = samples.first().ok_or("empty track")?.epoch_ms;
    let end = first.checked_add(7200000).ok_or("invalid time")?;
    let mut orientation = crate::frames::Orientation::default();
    let mut points = Vec::new();
    let mut previous = None;
    for s in samples.iter().take(121).take_while(|s| s.epoch_ms <= end) {
        let ms = s.epoch_ms;
        if previous.is_some_and(|t| ms <= t || ms - t > 120000) {
            return Err("gap in trajectory".into());
        }
        previous = Some(ms);
        let tr = orientation.at(db, ms)?;
        let r = tr.terrestrial(s.state)?.r;
        let [x, y, z] = r;
        let km = (crate::propagation::norm(r) - 6371.) * 10.;
        points.push(Point {
            ms,
            axes: tr.axes(false),
            metres: r.map(|v| (v * 1000.).round()),
            km: km.round() / 10.,
            x: 360. + 2. * y.atan2(x).to_degrees(),
            y: 180. - 2. * z.atan2(x.hypot(y)).to_degrees(),
        });
    }
    if points.len() < 2 {
        return Err("insufficient points".into());
    }
    Ok(points)
}

impl Page<'_> {
    pub(super) fn replay(&self, db: &Connection, id: &str, samples: &[Sample]) -> String {
        let title = self.t("play.title");
        let mut out = format!(
            r#"<div class="sky-toolbar"><h2>{title}</h2><a href="/trajectories/{id}">← {}</a></div>"#,
            self.t("sky.elements")
        );
        let Ok(points) = track(db, samples) else {
            return out + &format!("<p>EOP / ITC · {}</p>", self.t("sky.unavailable"));
        };
        let data = serde_json::to_string(&points).expect("finite ITRF");
        let mut path = String::new();
        let mut prev = None;
        for p in &points {
            let op = if prev.is_none_or(|x: f64| (p.x - x).abs() > 360.) {
                'M'
            } else {
                'L'
            };
            write!(path, "{op}{:.2},{:.2}", p.x, p.y).unwrap();
            prev = Some(p.x);
        }
        let p = &points[0];
        let end = points.len() - 1;
        let alt = self.t("orbit.Alt");
        let play = self.t("play.start");
        let pause = self.t("play.pause");
        let unavailable = self.t("sky.unavailable");
        let time = |ms: i64| {
            db.query_row(
                "SELECT strftime('%Y-%m-%d %H:%M:%S',?1/1000.0,'unixepoch')",
                [ms],
                |r| r.get::<_, String>(0),
            )
            .unwrap_or_default()
        };
        let start = time(p.ms);
        let finish = time(points[end].ms);
        write!(out,r#"<article class="sky-item sky-replay" data-track='{data}'>
        <div class="sky-line"><bdi dir="ltr">{start} → {finish} UTC</bdi><small>ITRF · N = {}</small></div>
        <div class="sky-stage" dir="ltr">
        <svg id="trace" viewBox="0 0 720 360" role="img" aria-label="{title}">
        <path d="M0 90H720M0 180H720M0 270H720M180 0V360M360 0V360M540 0V360" stroke="var(--line)" fill="none"/>
        <path d="{path}" fill="none" stroke="var(--primary)" stroke-width="2"/>
        <circle id="marker" cx="{}" cy="{}" r="6" fill="var(--text)" stroke="var(--primary)" stroke-width="3"/>
        <g fill="var(--muted)" font-size="14"><text x="8" y="174">−180°</text><text x="366" y="174">0°</text><text x="666" y="174">180°</text><text x="366" y="20">90°</text><text x="366" y="350">−90°</text></g></svg>
        <canvas id="earth" hidden aria-label="{title}"></canvas></div>
        <div class="sky-line"><time id="instant" dir="ltr">{start} UTC</time><span>{alt} · <bdi id="height">{} km</bdi></span></div>
        <div id="transport" hidden dir="ltr"><button id="toggle" data-start="{play}" data-stop="{pause}">{play}</button>
        <button id="back" aria-label="−1">−1</button><input type="range" aria-label="{title}" min="0" max="{end}" value="0"><button id="forward" aria-label="+1">+1</button><bdi>120×</bdi></div>
        <small id="fallback">Wasm · {unavailable}</small><small id="flat" hidden>3D · {unavailable}</small>
        <small>ITC · {} · r − 6371 km · SpaceEyes / Natural Earth</small></article>"#,points.len(),p.x,p.y,p.km,self.t("sky.orbitData")).unwrap();
        if resource("/viewer/clock.wasm").is_some() {
            out += BRIDGE;
        }
        out
    }
}
