//! One observed Earth orientation, one epoch and one position per eligible GP.
use super::*;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rusqlite::{OptionalExtension, Row};
use spacesafety::catalogue::{Heights, Regime};
use spacesafety_gp::{
    Frame, MeanElements, Orbit,
    chrono::{DateTime, Duration, Utc},
};
use std::fmt::Write;

#[cfg(test)]
mod tests;
const LIMIT: usize = 50_000;
#[derive(Default)]
struct Snapshot {
    dots: Vec<Dot>,
    stale: usize,
    failed: usize,
    track: usize,
}
struct Dot {
    norad: u64,
    metres: [i32; 3],
    height_km: i32,
}
fn elements(r: &Row<'_>, epoch: DateTime<Utc>) -> crate::Result<MeanElements> {
    Ok(MeanElements {
        norad_id: u64::from(r.get::<_, u32>(0)?),
        epoch,
        mean_motion_rev_per_day: r.get(2)?,
        eccentricity: r.get(3)?,
        inclination_deg: r.get(4)?,
        raan_deg: r.get(5)?,
        arg_perigee_deg: r.get(6)?,
        mean_anomaly_deg: r.get(7)?,
        ephemeris_type: r.get(8)?,
        bstar: r.get(9)?,
    })
}
fn leo(r: &Row<'_>) -> bool {
    let (Ok(perigee_km), Ok(apogee_km), Ok(center)) =
        (r.get(10), r.get(11), r.get::<_, String>(12))
    else {
        return false;
    };
    center == "EA"
        && Heights {
            perigee_km,
            apogee_km,
        }
        .regime()
            == Regime::Leo
}
fn observed(db: &Connection) -> Api<Option<DateTime<Utc>>> {
    if !db.table_exists(None, "environment_snapshot")? {
        return Ok(None);
    }
    let ms:Option<i64>=db.query_row("SELECT unixepoch(last_observed)*1000-1000 FROM environment_snapshot WHERE source='CelesTrak EOP CSV'",[],|r|r.get(0)).optional()?.flatten();
    Ok(ms.and_then(DateTime::from_timestamp_millis))
}
fn project(
    e: &MeanElements,
    instant: DateTime<Utc>,
    transform: &crate::frames::Transform,
) -> crate::Result<Dot> {
    let pv = Orbit::from_gp(e)
        .and_then(|o| o.at_utc(instant, Frame::Eme2000))
        .map_err(|_| "GP propagation failed")?;
    let r = transform
        .terrestrial(crate::propagation::State {
            r: pv.position_km,
            v: pv.velocity_km_s,
        })?
        .r;
    if r.iter().any(|v| !v.is_finite() || v.abs() > 2_147_483.) {
        return Err("outside snapshot range".into());
    }
    Ok(Dot {
        norad: e.norad_id,
        metres: r.map(|v| (v * 1000.).round() as i32),
        height_km: (crate::propagation::norm(r) - 6371.).round() as i32,
    })
}
// Resolve optional tables before preparing the statement. The anonymous path
// never inspects or binds an authenticated source.
fn query(db: &Connection, protected: bool) -> Api<String> {
    let ct = db.table_exists(None, "ct_gp")?;
    let st = protected && db.table_exists(None, "space_track_gp")?;
    let mut sets = Vec::new();
    let mut joins = String::new();
    let mut searches = vec!["?1=''", "CAST(p.norad AS TEXT)=?1"];
    let cols = if ct {
        sets.push("SELECT norad FROM ct_gp");
        joins.push_str(" LEFT JOIN ct_gp g ON g.norad=p.norad");
        searches.push("instr(upper(g.name),upper(?1))>0");
        "g.epoch,g.motion,g.eccentricity,g.inclination,g.raan,g.argp,g.anomaly,g.ephemeris,g.bstar"
    } else {
        "NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL"
    };
    let tle = if st {
        sets.push("SELECT norad_id AS norad FROM space_track_gp");
        joins.push_str(" LEFT JOIN space_track_gp t ON t.norad_id=p.norad");
        searches.push("instr(upper(t.name),upper(?1))>0");
        "t.line1,t.line2"
    } else {
        "NULL,NULL"
    };
    if sets.is_empty() {
        return Err(Failure::missing("no GP snapshots".into()));
    }
    let satcat = db.table_exists(None, "ct_satcat")?;
    let extra = protected && db.table_exists(None, "space_track_satcat")?;
    if satcat {
        joins.push_str(" LEFT JOIN ct_satcat s ON s.norad=p.norad");
        searches.push("instr(upper(s.name),upper(?1))>0");
    }
    if extra {
        joins.push_str(" LEFT JOIN space_track_satcat a ON a.norad_id=p.norad");
        searches.push("instr(upper(a.sat_name),upper(?1))>0");
    }
    let heights = match (satcat, extra) {
        (true, true) => {
            "CASE WHEN s.norad IS NULL THEN a.perigee_km ELSE s.perigee END,CASE WHEN s.norad IS NULL THEN a.apogee_km ELSE s.apogee END,CASE WHEN s.norad IS NULL AND a.norad_id IS NOT NULL THEN 'EA' ELSE s.center END"
        }
        (true, false) => "s.perigee,s.apogee,s.center",
        (false, true) => "a.perigee_km,a.apogee_km,'EA'",
        _ => "NULL,NULL,NULL",
    };
    Ok(format!(
        "SELECT p.norad,{cols},{heights},{tle} FROM ({}) p{joins} WHERE {} ORDER BY p.norad",
        sets.join(" UNION "),
        searches.join(" OR ")
    ))
}
fn selected(r: &Row<'_>) -> Option<(DateTime<Utc>, Option<MeanElements>)> {
    let ct = r
        .get::<_, String>(1)
        .ok()
        .and_then(|s| s.parse::<DateTime<Utc>>().ok());
    let st = (|| {
        let a = r.get::<_, String>(13).ok()?;
        let b = r.get::<_, String>(14).ok()?;
        let data = spacesafety_gp::Elements::from_tle(None, a.as_bytes(), b.as_bytes()).ok()?;
        (data.norad_id == u64::from(r.get::<_, u32>(0).ok()?)).then(|| MeanElements::from(&data))
    })();
    match (ct, st) {
        (Some(epoch), Some(t)) if epoch > t.epoch => Some((epoch, None)),
        (_, Some(t)) => Some((t.epoch, Some(t))),
        (Some(epoch), None) => Some((epoch, None)),
        _ => None,
    }
}
impl Snapshot {
    fn total(&self) -> usize {
        self.dots.len() + self.stale + self.failed
    }
    #[cfg(test)]
    fn read(
        db: &Connection,
        q: &str,
        all: bool,
        instant: DateTime<Utc>,
        transform: &crate::frames::Transform,
    ) -> Api<Self> {
        Self::collect(db, q, all, instant, transform, false)
    }
    fn collect(
        db: &Connection,
        q: &str,
        all: bool,
        instant: DateTime<Utc>,
        transform: &crate::frames::Transform,
        protected: bool,
    ) -> Api<Self> {
        let mut snapshot = Self::default();
        let mut stmt = db.prepare(&query(db, protected)?)?;
        let mut rows = stmt.query([q])?;
        while let Some(r) = rows.next()? {
            if !all && !leo(r) {
                continue;
            }
            if snapshot.total() >= LIMIT {
                return Err(Failure::bad("over 50000 targets, narrow the search"));
            }
            let Some((epoch, track)) = selected(r) else {
                snapshot.failed += 1;
                continue;
            };
            if instant.signed_duration_since(epoch).abs() > Duration::days(7) {
                snapshot.stale += 1;
                continue;
            }
            let gp = track.map_or_else(|| elements(r, epoch), Ok);
            match gp.and_then(|e| project(&e, instant, transform)) {
                Ok(dot) => {
                    snapshot.track += usize::from(track.is_some());
                    snapshot.dots.push(dot)
                }
                Err(_) => snapshot.failed += 1,
            }
        }
        Ok(snapshot)
    }
    // Numeric wire rows only. Merge overlapping pixels in the static SVG.
    fn layers(&self) -> (String, String) {
        let mut data = String::from("[");
        let mut path = String::new();
        let mut used = vec![false; 360 * 180];
        for d in &self.dots {
            let [x, y, z] = d.metres;
            if data.len() > 1 {
                data.push(',')
            }
            write!(data, "[{},{x},{y},{z},{}]", d.norad, d.height_km).unwrap();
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
        let Some((instant, transform)) = observed(db)?.and_then(|dt| {
            crate::frames::Orientation::default()
                .at(db, dt.timestamp_millis())
                .ok()
                .map(|tr| (dt, tr))
        }) else {
            return Ok(out + &format!("<p>EOP · {unavailable}</p></section>"));
        };
        let snapshot = Snapshot::collect(db, self.q, self.all_gp, instant, &transform, protected)?;
        let feeds = if protected {
            format!(
                "CelesTrak GP {} · Space-Track GP {} · SATCAT · CelesTrak EOP",
                snapshot.dots.len() - snapshot.track,
                snapshot.track
            )
        } else {
            "CelesTrak GP · SATCAT · EOP".into()
        };
        write!(out,r#"<article class="sky-item sky-replay"><div class="sky-line"><bdi>{instant}</bdi><small>{feeds} · SGP4 → ITRF</small></div>
<p>{} <b>{}</b> / {} {} · <bdi>|Δt| &gt; 7 d</bdi> {} · {} {}</p>"#,t("globe.shown"),snapshot.dots.len(),t("launch.total"),snapshot.total(),snapshot.stale,t("ops.failed"),snapshot.failed).unwrap();
        let Some(first) = snapshot.dots.first() else {
            return Ok(out + &format!("<p>{}</p></article></section>", t("ops.empty")));
        };
        let (data, path) = snapshot.layers();
        let id = first.norad;
        write!(out,r#"<div class="sky-stage" data-fleet='{data}' dir="ltr"><svg id="trace" viewBox="0 0 360 180" role="img" aria-label="{title}"><path d="M0 90H360M180 0V180" stroke="var(--text)" opacity=".25"/><path d="{path}" stroke="var(--primary)" fill="none"/></svg><canvas id="earth" hidden aria-label="{title}"></canvas><div id="credits"></div></div>
<div class="sky-line"><a id="target" href="/catalogue/{id}">NORAD {id} →</a><span>{} ≈ <bdi id="height">{} km</bdi></span></div>
<div id="transport" hidden dir="ltr"><button id="back">−1</button><input type="range" min="0" max="{}" value="0" aria-label="NORAD"><button id="forward">+1</button></div>
<small id="fallback">Wasm · {unavailable}</small><small id="flat" hidden>3D · {unavailable}</small><small> · CesiumJS / Natural Earth</small></article></section>"#,t("orbit.Alt"),first.height_km,snapshot.dots.len()-1).unwrap();
        if replay::resource("/viewer/clock.wasm").is_some() {
            out += r#"<script defer src="/viewer/bridge.js"></script>"#
        }
        if out.len() > 3 * 1024 * 1024 - 65536 {
            return Err(Failure::bad("snapshot too large, narrow the search"));
        }
        Ok(out)
    }
}
