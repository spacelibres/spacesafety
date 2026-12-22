//! Public operator blend ephemerides only. The authenticated API owns file downloads.
use super::*;
use rusqlite::OptionalExtension;
use spacesafety::{OrbitalElements, Sample};
use std::fmt::Write;

pub(super) fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
pub(super) fn id(path: &str) -> Option<&str> {
    path.strip_prefix("/trajectories/").filter(|s| valid(s))
}

fn enabled(db: &Connection) -> Api<bool> {
    Ok(db.table_exists(None, "itc_origins")? && db.table_exists(None, "trajectories")?)
}
pub(super) fn arcs_sql(db: &Connection) -> Api<&'static str> {
    Ok(if enabled(db)? {
        "SELECT norad,id,end_at FROM (
         SELECT i.norad_id norad,t.id,t.end_at,
         row_number() OVER(PARTITION BY i.norad_id ORDER BY t.end_at DESC,t.uploaded_at DESC,t.id) AS rank
         FROM itc_origins i JOIN trajectories t ON i.trajectory_id=t.id
         WHERE t.file_format='itc' AND t.upload_type='definitive') WHERE rank=1"
    } else {
        "SELECT NULL norad,NULL id,NULL end_at WHERE 0"
    })
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Metric {
    Alt,
    Sma,
    Inc,
    Ecc,
    Raan,
    Aop,
    Ma,
}
impl Metric {
    const ALL: [Self; 7] = [
        Self::Alt,
        Self::Sma,
        Self::Inc,
        Self::Ecc,
        Self::Raan,
        Self::Aop,
        Self::Ma,
    ];
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Alt => "Alt",
            Self::Sma => "SMA",
            Self::Inc => "Inc",
            Self::Ecc => "Ecc",
            Self::Raan => "RAAN",
            Self::Aop => "AoP",
            Self::Ma => "MA",
        }
    }
    pub(super) fn parse(key: Option<&String>) -> Self {
        Self::ALL
            .into_iter()
            .find(|m| Some(m.key()) == key.map(String::as_str))
            .unwrap_or(Self::Alt)
    }
    fn title(self, page: &Page<'_>) -> String {
        if self == Self::Inc {
            page.t("sky.incl")
        } else {
            page.t(&format!("orbit.{}", self.key()))
        }
    }
    fn value(self, e: OrbitalElements) -> Option<f64> {
        match self {
            Self::Alt => Some(e.altitude_km + (6378.137 - 6371.)),
            Self::Sma => Some(e.sma_altitude_km),
            Self::Inc => Some(e.inclination_deg),
            Self::Ecc => Some(e.eccentricity),
            Self::Raan => e.raan_deg,
            Self::Aop => e.argument_of_perigee_deg,
            Self::Ma => e.mean_anomaly_deg,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Alt => "r − 6371 km",
            Self::Sma => "a − 6378.137 km",
            Self::Inc => "i (°)",
            Self::Ecc => "e",
            Self::Raan => "Ω (°)",
            Self::Aop => "ω (°)",
            Self::Ma => "M (°)",
        }
    }
}

fn plot(samples: &[Sample], metric: Metric, title: &str) -> Option<String> {
    let start = samples.first()?.epoch_ms;
    let duration = samples.last()?.epoch_ms - start;
    if duration <= 0 {
        return None;
    }
    let values: Vec<_> = samples
        .iter()
        .map(|s| {
            s.state
                .orbital_elements()
                .ok()
                .and_then(|e| metric.value(e))
        })
        .collect();
    let low = values.iter().flatten().copied().reduce(f64::min)?;
    let high = values.iter().flatten().copied().reduce(f64::max)?;
    let mut path = String::new();
    let mut last: Option<f64> = None;
    for (s, value) in samples.iter().zip(values) {
        let Some(v) = value else {
            last = None;
            continue;
        };
        let x = 4. + 712. * (s.epoch_ms - start) as f64 / duration as f64;
        let y = if high - low < 1e-10 {
            100.
        } else {
            194. - 188. * (v - low) / (high - low)
        };
        let wrap = matches!(metric, Metric::Raan | Metric::Aop | Metric::Ma);
        let cmd = if last.is_none_or(|prev| wrap && (prev - v).abs() > 180.) {
            'M'
        } else {
            'L'
        };
        write!(path, "{cmd}{x:.2},{y:.2}").unwrap();
        if cmd == 'M' {
            path += "l0,0"
        }
        last = Some(v);
    }
    let label = metric.label();
    let range = if matches!(metric, Metric::Alt | Metric::Sma) {
        format!("{low:.2} – {high:.2} km")
    } else {
        format!("{low:.6} – {high:.6}")
    };
    Some(format!(
        r#"<strong>{title} · <bdi>{label}</bdi></strong><div dir="ltr"><small>{range}</small>
    <svg viewBox="0 0 720 200" width="100%" role="img" aria-label="{title} · {label}">
    <path d="M4 6H716M4 100H716M4 194H716" fill="none" stroke="var(--line)"/>
    <path d="{path}" fill="none" stroke="var(--primary)" stroke-width="1.3" stroke-linecap="round" vector-effect="non-scaling-stroke"/></svg></div>"#
    ))
}
fn short_time(time: &str) -> String {
    esc(&time
        .replace('T', " ")
        .replace(".000Z", "Z")
        .replace('Z', " UTC"))
}
struct ArcInfo {
    norad: i64,
    name: String,
    start: String,
    end: String,
    points: i64,
}
impl Page<'_> {
    pub(super) fn trajectory(&self, db: &Connection, id: &str) -> Api<String> {
        let missing = || Failure::missing("trajectory not found".into());
        if !valid(id) || !enabled(db)? {
            return Err(missing());
        }
        let info=db.query_row(
            "SELECT i.norad_id,coalesce(p.name,'NORAD '||i.norad_id),t.start_at,t.end_at,t.point_count
             FROM itc_origins i JOIN trajectories t ON t.id=i.trajectory_id
             LEFT JOIN public_index p ON p.norad=i.norad_id
             WHERE t.id=? AND t.file_format='itc' AND t.upload_type='definitive'",
            [id],|r|Ok(ArcInfo{norad:r.get(0)?,name:r.get(1)?,start:r.get(2)?,end:r.get(3)?,points:r.get(4)?})
        ).optional()?.ok_or_else(missing)?;
        let t = |k| self.t(k);
        let mut out = format!(
            r#"<section class="sky-wrap"><div class="sky-toolbar"><a href="/catalogue?tracked=1">← {}</a><small>Starlink ITC · EME2000</small></div>
        <article class="sky-item"><div class="sky-item-title"><strong dir="auto">{}</strong><small>NORAD {}</small></div>
        <div class="sky-metrics"><span>{} <bdi dir="ltr">{} → {}</bdi></span><span>ITC <bdi>{id} · N = {}</bdi></span></div>"#,
            t("sky.tracked"),
            esc(&info.name),
            info.norad,
            t("sky.coverage"),
            short_time(&info.start),
            short_time(&info.end),
            info.points
        );
        let Ok((samples, _)) = crate::itc::lookup(db, info.norad, Some(id)) else {
            return Ok(out + &format!("<p>{}</p></article></section>", t("sky.unavailable")));
        };
        let altitude = crate::propagation::norm(samples[0].state.r) - 6371.;
        write!(out,r#"<div class="sky-metrics"><span>{} <bdi>{altitude:.1} km</bdi></span></div><small>{}</small></article>
        "#,t("sky.height"),t("sky.orbitData")).unwrap();
        if replay::id(self.path).is_some() {
            out += &self.replay(db, id, &samples);
        } else {
            write!(
                out,
                r#"<nav class="sky-switch"><a href="/replay/{id}">{} →</a></nav>"#,
                self.t("play.title")
            )
            .unwrap();
            out += &self.trend(&samples, &info.start, &info.end);
        }
        Ok(out + "</section>")
    }
    pub(super) fn trend(&self, samples: &[Sample], start: &str, end: &str) -> String {
        let mut out = format!(
            r#"<div class="sky-toolbar"><h2>{}</h2><nav class="sky-switch">"#,
            self.t("sky.elements")
        );
        for m in Metric::ALL {
            let current = if m == self.metric {
                r#"aria-current="page""#
            } else {
                ""
            };
            write!(
                out,
                r#"<a href="?metric={}" {current} title="{}">{}</a>"#,
                m.key(),
                m.title(self),
                if m == Metric::Alt {
                    m.title(self)
                } else {
                    m.key().to_owned()
                }
            )
            .unwrap()
        }
        out += "</nav></div><article class=\"sky-item\">";
        out += &plot(samples, self.metric, &self.metric.title(self))
            .unwrap_or_else(|| self.t("sky.unavailable"));
        write!(out,r#"<div class="sky-metrics" dir="ltr"><span><time>{}</time><time>{}</time></span></div></article>"#,short_time(start),short_time(end)).unwrap();
        out
    }
}
