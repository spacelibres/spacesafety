//! Read only the normalized observation snapshots. Polling belongs to the scheduler.
use super::*;
use rusqlite::OptionalExtension;
use serde::Deserialize;
use std::fmt::Write;

#[derive(Deserialize)]
struct Radio {
    id: u64,
    norad: u64,
    station: u64,
    at: i64,
    name: String,
    frames: u64,
}
#[derive(Deserialize)]
struct Solar {
    at: i64,
    satellite: u64,
    flux: f64,
}
struct Snapshot<T> {
    failed: bool,
    samples: Vec<T>,
}
impl<T: serde::de::DeserializeOwned> Snapshot<T> {
    fn load(db: &Connection, key: &str, limit: usize) -> Api<Self> {
        // A damaged snapshot must not suppress unrelated observations.
        let saved = db
            .query_row(
                "SELECT checked_at>coalesce(received_at,0),
                    CASE WHEN length(CAST(payload AS BLOB))<=524288 THEN payload END
             FROM observation_feed WHERE source=?",
                [key],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?;
        let (failed, raw) = saved.unwrap_or_default();
        let mut samples: Vec<T> = raw
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        samples.truncate(limit);
        Ok(Self { failed, samples })
    }
}

fn stamp(db: &Connection, at: i64) -> Api<String> {
    Ok(db.query_row(
        "SELECT datetime(?1/1000,'unixepoch') || ' UTC'",
        [at],
        |r| r.get(0),
    )?)
}

fn curve(rows: &[Solar], label: &str) -> String {
    let Some(latest) = rows.first() else {
        return String::new();
    };
    let mut low = latest.flux;
    let mut high = low;
    for r in rows {
        low = low.min(r.flux);
        high = high.max(r.flux)
    }
    let mut path = String::with_capacity(rows.len() * 16);
    for (i, r) in rows.iter().enumerate() {
        let x = 600. - (latest.at - r.at) as f64 / 144000.;
        let y = if high == low {
            50.
        } else {
            96. - 92. * ((r.flux - low) / (high - low))
        };
        let joined =
            i > 0 && rows[i - 1].at - r.at <= 60000 && rows[i - 1].satellite == r.satellite;
        let cmd = if joined { 'L' } else { 'M' };
        write!(path, "{cmd}{x:.2},{y:.2}").unwrap();
        // Give isolated readings a visible round cap without interpolating a gap.
        if !joined {
            path += "l0,0"
        }
    }
    format!(
        r#"<div class="obs-plot" dir="ltr"><div><small>{:.1}</small><small>{:.1}</small></div>
<svg viewBox="0 0 600 100" preserveAspectRatio="none" role="img" aria-label="{label}">
<path d="M0 4H600M0 50H600M0 96H600" stroke="var(--line)" fill="none"/>
<path d="{path}" stroke="currentColor" stroke-linecap="round" vector-effect="non-scaling-stroke" stroke-width="1.6" fill="none"/></svg></div>
<small>{label} · nW/m²</small>"#,
        high * 1e9,
        low * 1e9
    )
}

impl Page<'_> {
    pub(super) fn counted(&self, key: &str, n: impl ToString) -> String {
        self.t(key).replace("{count}", &n.to_string())
    }
    fn freshness(&self, db: &Connection, at: i64, now: i64, failed: bool) -> Api<String> {
        let mut s = format!(
            r#"<div class="obs-date"><time dir="ltr">{}</time>"#,
            stamp(db, at)?
        );
        for (show, key) in [(now - at > 1800000, "sky.older"), (failed, "sky.failed")] {
            if show {
                write!(s, "<span>{}</span>", self.t(key)).unwrap()
            }
        }
        Ok(s + "</div>")
    }
    pub(super) fn observations(&self, db: &Connection, now: i64) -> Api<String> {
        let mut radio = Snapshot::<Radio>::load(db, "radio", 25)?;
        let mut solar = Snapshot::<Solar>::load(db, "solar", 1440)?;
        radio.samples.retain(|r| {
            r.id > 0 && r.norad > 0 && r.frames > 0 && r.station > 0 && (1..=now).contains(&r.at)
        });
        radio.samples.sort_by_key(|r| std::cmp::Reverse(r.at));
        solar.samples.retain(|r| {
            r.satellite > 0
                && (1..=now).contains(&r.at)
                && r.flux > 0.
                && (r.flux * 1e9).is_finite()
        });
        solar.samples.sort_by_key(|r| std::cmp::Reverse(r.at));
        solar.samples.dedup_by_key(|r| r.at);
        if let Some(latest) = solar.samples.first() {
            let start = latest.at - 86400000;
            solar.samples.retain(|r| r.at > start);
        }
        let t = |k| self.t(k);
        let mut out = format!(
            r#"<section class="obs-section" id="observations"><h2>{}</h2><div class="obs-grid">
<article><div class="sky-line"><h3>{}</h3><a href="https://network.satnogs.org/about/" target="_blank" rel="noreferrer">SatNOGS · CC BY-SA ↗</a></div>"#,
            t("sky.observed"),
            t("sky.radio")
        );
        let missing = format!("<p>{}</p>", t("sky.missing"));
        let url = |r: &Radio| format!("https://network.satnogs.org/observations/{}/", r.id);
        if let Some(r) = radio.samples.first() {
            out += &self.freshness(db, r.at, now, radio.failed)?;
            let name = if r.name.trim().is_empty() {
                format!("NORAD {}", r.norad)
            } else {
                esc(&r.name)
            };
            write!(out,r#"<a class="obs-value" href="{}" target="_blank" rel="noreferrer"><bdi>{name}</bdi> ↗</a>
<p>{} #{} · {}</p><small>{}</small>"#,url(r),t("sky.station"),r.station,self.counted("sky.frames",r.frames),t("sky.signalNote")).unwrap();
        } else {
            out += &missing
        }
        write!(out,r#"</article><article><div class="sky-line"><h3>{}</h3><a href="https://www.swpc.noaa.gov/products/goes-x-ray-flux" target="_blank" rel="noreferrer">NOAA GOES ↗</a></div>"#,t("sky.solar")).unwrap();
        if let Some(r) = solar.samples.first() {
            out += &self.freshness(db, r.at, now, solar.failed)?;
            write!(out,r#"<div class="obs-line"><a class="obs-value" dir="ltr" href="https://services.swpc.noaa.gov/json/goes/primary/xrays-1-day.json" target="_blank" rel="noreferrer">{:.2} nW/m²</a><small dir="ltr">GOES-{} · 0.1–0.8 nm</small></div>"#,r.flux*1e9,r.satellite).unwrap();
            out += &curve(&solar.samples, &t("sky.chart"));
        } else {
            out += &missing
        }
        out += "</article></div>";
        if !radio.samples.is_empty() {
            write!(
                out,
                "<details><summary>{}</summary>",
                self.counted("sky.records", radio.samples.len())
            )
            .unwrap();
            for r in &radio.samples {
                let name = if r.name.trim().is_empty() {
                    String::new()
                } else {
                    esc(&r.name) + " · "
                };
                write!(out,r#"<a href="{}" target="_blank" rel="noreferrer"><time dir="ltr">{}</time><b dir="auto">{name}NORAD {}</b><span>{} #{}</span><span>{} ↗</span></a>"#,url(r),stamp(db,r.at)?,r.norad,t("sky.station"),r.station,self.counted("sky.frames",r.frames)).unwrap();
            }
            out += "</details>";
        }
        Ok(out + "</section>")
    }
}
