//! Read-only daily observations. Never infer observed quality from a calendar date alone.
use super::*;
use crate::store::Feed;
use rusqlite::{OptionalExtension, Row, params};
use std::fmt::Write;

const WEATHER: &str = "SELECT w.day,w.f107_obs,w.f107_adj_ctr81,w.kp_sum,w.ap_avg,w.cp,w.isn,
CASE WHEN length(CAST(w.kp_json AS BLOB))<=256 THEN w.kp_json END kp,
CASE WHEN length(CAST(d.ap_json AS BLOB))<=256 THEN d.ap_json END ap
FROM space_weather w JOIN environment_driver d USING(day)
WHERE d.flux_quality='OBS' AND w.day<=?1 AND date(w.day,'+0 days')=w.day";
const EOP: &str = "SELECT date(mjd+2400000.5) AS day,mjd,x_arcsec,y_arcsec,ut1_utc_s,lod_s
FROM earth_orientation WHERE mjd BETWEEN 0 AND julianday(?1)-2400000.5";

struct Span {
    source: &'static str,
    first: String,
    last: String,
    imported: String,
    start: String,
    count: i64,
    gaps: i64,
    age: i64,
}
impl Span {
    fn load(db: &Connection, feed: Feed, today: &str) -> Api<Option<Self>> {
        if !db.table_exists(None, "environment_snapshot")? {
            return Ok(None);
        }
        let source = match feed {
            Feed::Weather
                if db.table_exists(None, "space_weather")?
                    && db.table_exists(None, "environment_driver")? =>
            {
                WEATHER
            }
            Feed::Orientation if db.table_exists(None, "earth_orientation")? => EOP,
            _ => return Ok(None),
        };
        let meta=db.query_row("SELECT min(last_observed,?1),imported_utc FROM environment_snapshot WHERE source=?2 AND date(last_observed,'+0 days')=last_observed",params![today,feed.label()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;
        let Some((limit, imported)) = meta else {
            return Ok(None);
        };
        Ok(db.query_row(&format!("SELECT min(day),max(day),count(*),CAST(julianday(max(day))-julianday(min(day))+1 AS INTEGER)-count(*),
CAST(julianday(?2)-julianday(max(day)) AS INTEGER),date(max(day),'-29 days') FROM ({source}) HAVING count(*)>0"),params![limit,today],|r|Ok(Self{source,first:r.get(0)?,last:r.get(1)?,count:r.get(2)?,gaps:r.get(3)?,age:r.get(4)?,start:r.get(5)?,imported})).optional()?)
    }
    fn missing_ranges(&self, db: &Connection, out: &mut String, label: &str) -> Api<()> {
        if self.gaps == 0 {
            return Ok(());
        }
        let mut stmt=db.prepare(&format!("WITH archive AS (SELECT day,lag(day) OVER (ORDER BY day) AS prev FROM ({}))
        SELECT date(prev,'+1 day'),date(day,'-1 day') FROM archive WHERE julianday(day)-julianday(prev)>1 ORDER BY day DESC LIMIT 51",self.source))?;
        let mut rows = stmt.query([&self.last])?;
        write!(
            out,
            "<details><summary>{label} · {}</summary><ul>",
            self.gaps
        )
        .unwrap();
        let mut n = 0;
        while let Some(r) = rows.next()? {
            if n == 50 {
                out.push_str("<li>…</li>");
                break;
            }
            let first: String = r.get(0)?;
            let last: String = r.get(1)?;
            let range = if first == last {
                first
            } else {
                format!("{first} → {last}")
            };
            write!(out, "<li><bdi>{}</bdi></li>", esc(&range)).unwrap();
            n += 1;
        }
        out.push_str("</ul></details>");
        Ok(())
    }
    fn recent<T>(&self, db: &Connection, read: fn(&Row<'_>) -> rusqlite::Result<T>) -> Api<Vec<T>> {
        let mut stmt=db.prepare(&format!("SELECT *,CAST(julianday(?1)-julianday(day) AS INTEGER) AS lag FROM ({}) WHERE day>=?2 ORDER BY day DESC LIMIT 30",self.source))?;
        Ok(stmt
            .query_map([&self.last, &self.start], read)?
            .collect::<rusqlite::Result<_>>()?)
    }
}
type Reading = Option<f64>;
fn value(r: &Row<'_>, name: &str) -> rusqlite::Result<Reading> {
    Ok(r.get::<_, Reading>(name)?.filter(|x| x.is_finite()))
}
fn show(v: Reading) -> String {
    v.map_or_else(|| "—".into(), |x| x.to_string())
}
type Slots = [Reading; 8];
fn slots(raw: Option<String>, max: f64, scale: f64) -> Slots {
    raw.and_then(|s| serde_json::from_str::<Slots>(&s).ok())
        .unwrap_or_default()
        .map(|v| v.filter(|x| (0.0..=max).contains(x)).map(|x| x / scale))
}
struct Weather {
    day: String,
    lag: i64,
    flux: Reading,
    adjusted_center: Reading,
    kp_sum: Reading,
    ap_mean: Reading,
    cp: Reading,
    spots: Reading,
    kp: Slots,
    ap: Slots,
}
impl Weather {
    fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            day: r.get("day")?,
            lag: r.get("lag")?,
            flux: value(r, "f107_obs")?,
            adjusted_center: value(r, "f107_adj_ctr81")?,
            kp_sum: value(r, "kp_sum")?
                .filter(|x| (0.0..=720.).contains(x))
                .map(|x| x / 10.),
            ap_mean: value(r, "ap_avg")?,
            cp: value(r, "cp")?,
            spots: value(r, "isn")?,
            kp: slots(r.get("kp")?, 90., 10.),
            ap: slots(r.get("ap")?, 400., 1.),
        })
    }
}
struct Orientation {
    day: String,
    mjd: i64,
    x: Reading,
    y: Reading,
    ut1: Reading,
    lod: Reading,
}
impl Orientation {
    fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            day: r.get("day")?,
            mjd: r.get("mjd")?,
            x: value(r, "x_arcsec")?,
            y: value(r, "y_arcsec")?,
            ut1: value(r, "ut1_utc_s")?,
            lod: value(r, "lod_s")?,
        })
    }
}
fn plot(rows: &[Weather], metric: fn(&Weather) -> Reading, label: &str) -> String {
    let (min, max) = rows
        .iter()
        .filter_map(metric)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), x| {
            (l.min(x), h.max(x))
        });
    if min > max {
        return "—".into();
    }
    let mut path = String::new();
    let mut dots = String::new();
    let mut previous = None;
    for r in rows {
        let Some(v) = metric(r) else { continue };
        let x = 594. - r.lag as f64 * 588. / 29.;
        let y = if max == min {
            50.
        } else {
            94. - 88. * ((v - min) / (max - min))
        };
        let op = if previous == Some(r.lag - 1) {
            'L'
        } else {
            'M'
        };
        write!(path, "{op}{x:.2} {y:.2}").unwrap();
        write!(
            dots,
            r#"<circle cx="{x:.2}" cy="{y:.2}" r="3"><title>{} · {v}</title></circle>"#,
            esc(&r.day)
        )
        .unwrap();
        previous = Some(r.lag);
    }
    format!(
        r#"<div class="obs-plot" dir="ltr"><div><small>{max}</small><small>{min}</small></div>
<svg viewBox="0 0 600 100" preserveAspectRatio="none" role="img" aria-label="{label}">
<path d="M0 6H600M0 50H600M0 94H600" stroke="var(--line)" fill="none"/>
<path d="{path}" stroke="currentColor" vector-effect="non-scaling-stroke" stroke-width="1.6" fill="none"/><g fill="currentColor">{dots}</g></svg></div>"#
    )
}

fn table(out: &mut String, label: &str, titles: &[&str]) {
    write!(out,r#"<details><summary>{label}</summary><div class="env-scroll" role="region" aria-label="{label}" tabindex="0"><table dir="ltr"><thead><tr>"#).unwrap();
    for title in titles {
        write!(out, r#"<th scope="col">{title}</th>"#).unwrap()
    }
    out.push_str("</tr></thead><tbody>");
}
fn row(out: &mut String, key: &str, values: &[Reading]) {
    write!(out, r#"<tr><th scope="row">{key}</th>"#).unwrap();
    for v in values {
        write!(out, "<td>{}</td>", show(*v)).unwrap()
    }
    out.push_str("</tr>")
}
const END: &str = "</tbody></table></div></details>";

impl Page<'_> {
    pub(super) fn environment(&self, db: &Connection) -> Api<String> {
        let today: String = db.query_row("SELECT date('now')", [], |r| r.get(0))?;
        self.environment_at(db, &today)
    }
    fn environment_at(&self, db: &Connection, today: &str) -> Api<String> {
        let mut out = format!(
            r#"<section class="sky-wrap env-wrap"><div class="sky-toolbar"><h1>{}</h1><small><bdi>{today} UTC</bdi></small></div>"#,
            self.t("env.title")
        );
        for (feed, key, url) in [
            (Feed::Weather, "sky.observed", "SpaceWx"),
            (Feed::Orientation, "env.eop", "EOP"),
        ] {
            write!(out,r#"<section class="obs-section"><div class="sky-line"><h2>{}</h2><a href="https://celestrak.org/SpaceData/{url}-format.php" target="_blank" rel="noreferrer">{} ↗</a></div>"#,self.t(key),feed.label()).unwrap();
            if let Some(span) = Span::load(db, feed, today)? {
                self.coverage(&span, &mut out);
                match feed {
                    Feed::Weather => {
                        self.weather_panel(&span, &span.recent(db, Weather::read)?, &mut out)
                    }
                    Feed::Orientation => {
                        self.orientation_panel(&span.recent(db, Orientation::read)?, &mut out)
                    }
                }
                span.missing_ranges(db, &mut out, &self.t("env.gaps"))?;
            } else {
                out += &self.t("sky.unavailable")
            }
            out += "</section>"
        }
        Ok(out + "</section>")
    }
    fn coverage(&self, s: &Span, out: &mut String) {
        write!(out,r#"<div class="obs-date"><bdi>{} → {}</bdi><small>{} <bdi>{}</bdi></small><small>{} <bdi>{}</bdi></small><small>{} <bdi>{}</bdi></small>"#,esc(&s.first),esc(&s.last),self.t("env.days"),s.count,self.t("env.gaps"),s.gaps,self.t("env.age"),s.age).unwrap();
        if s.age > 2 {
            write!(out, "<span>{}</span>", self.t("env.stale")).unwrap()
        }
        write!(
            out,
            "<small>{} <bdi>{} UTC</bdi></small></div>",
            self.t("ops.updated"),
            esc(&s.imported)
        )
        .unwrap()
    }
    fn weather_panel(&self, s: &Span, rows: &[Weather], out: &mut String) {
        let Some(w) = rows.first() else { return };
        out.push_str(r#"<div class="obs-grid">"#);
        let flux: fn(&Weather) -> Reading = |r| r.flux;
        for (key, unit, metric) in [
            ("env.solar", "F10.7 · sfu", flux),
            ("env.geo", "Ap", |r: &Weather| r.ap_mean),
        ] {
            let label = self.t(key);
            write!(out,r#"<article><div class="sky-line"><h3>{label}</h3><small><bdi>{}</bdi></small></div><p><bdi class="obs-value" dir="ltr">{} <small>{unit}</small></bdi></p>{}<div class="sky-line"><small>{}</small><small dir="ltr">{} → {}</small></div></article>"#,esc(&w.day),show(metric(w)),plot(rows,metric,&label),self.t("env.month"),esc(&s.start),esc(&s.last)).unwrap()
        }
        out.push_str("</div>");
        table(
            out,
            &format!("{} · {} UTC", self.t("env.slots"), esc(&w.day)),
            &["UTC", "Kp", "ap"],
        );
        for i in 0..8 {
            row(
                out,
                &format!("{:02}:00 – {:02}:00", 3 * i, 3 * i + 3),
                &[w.kp[i], w.ap[i]],
            )
        }
        out.push_str(END);
        table(
            out,
            &self.t("env.daily"),
            &[
                "UTC",
                "F10.7 (sfu)",
                "F10.7 ADJ 81 (sfu)",
                &format!("Kp · {}", self.t("env.sum")),
                &format!("Ap · {}", self.t("env.mean")),
                "Cp",
                &self.t("env.spots"),
            ],
        );
        for r in rows {
            row(
                out,
                &esc(&r.day),
                &[
                    r.flux,
                    r.adjusted_center,
                    r.kp_sum,
                    r.ap_mean,
                    r.cp,
                    r.spots,
                ],
            )
        }
        write!(
            out,
            "</tbody></table></div><small>{}</small></details>",
            self.t("env.note")
        )
        .unwrap()
    }
    fn orientation_panel(&self, rows: &[Orientation], out: &mut String) {
        let Some(r) = rows.first() else { return };
        write!(
            out,
            r#"<small>{}</small><div class="entry-head" dir="ltr">"#,
            self.t("env.use")
        )
        .unwrap();
        for (label, v) in [
            ("UT1−UTC (s)", r.ut1),
            ("LOD (s)", r.lod),
            ("X (″)", r.x),
            ("Y (″)", r.y),
        ] {
            write!(out, "<span>{label}<strong>{}</strong></span>", show(v)).unwrap()
        }
        out.push_str("</div>");
        table(
            out,
            &self.t("env.daily"),
            &["UTC", "MJD", "X (″)", "Y (″)", "UT1−UTC (s)", "LOD (s)"],
        );
        for r in rows {
            row(
                out,
                &esc(&r.day),
                &[Some(r.mjd as f64), r.x, r.y, r.ut1, r.lod],
            )
        }
        out.push_str(END);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quality_gaps_units_and_dates() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../environment.sql"))
            .unwrap();
        let args = Words::new();
        let p = Page::parse("/environment", &args, "").unwrap();
        assert_eq!(
            p.environment_at(&db, "1970-01-05")
                .unwrap()
                .matches(&p.t("sky.unavailable"))
                .count(),
            2
        );
        db.execute_batch("INSERT INTO environment_snapshot VALUES
('CelesTrak SW CSV','x','1970-01-02','<stamp>',2),
('CelesTrak EOP CSV','y','1970-01-01','t',1);
INSERT INTO space_weather(day,f107_obs,ap_avg,kp_sum,kp_json) VALUES
('1969-11-30',201,9,20,NULL),
('1969-12-31',130,NULL,10,NULL),
('1970-01-01',999,999,10,NULL),
('1970-01-02',130,0,327,'[53,47,40,33,43,30,43,37]'),
('1970-01-03',998,998,10,NULL);
INSERT INTO environment_driver(day,ap_json,flux_quality) SELECT day,'[0,1,2,3,4,5,6,7]','OBS' FROM space_weather WHERE day!='1970-01-01';
INSERT INTO earth_orientation(mjd,x_arcsec,y_arcsec,ut1_utc_s,lod_s) VALUES
(40587,0,-0.2,-0.042,0.0004),(40588,997,997,997,997);
PRAGMA query_only=ON;").unwrap();
        let span = Span::load(&db, Feed::Weather, "1970-01-05")
            .unwrap()
            .unwrap();
        assert_eq!((span.count, span.gaps, span.age), (3, 31, 3));
        let rows = span.recent(&db, Weather::read).unwrap();
        assert_eq!(rows.len(), 2);
        let chart = plot(&rows, |r| r.flux, "F");
        assert!(chart.contains("M594.00 50.00M") && !chart.contains("NaN"));
        for lang in LANGS.keys() {
            let a = Words::from([("lang".into(), lang.clone())]);
            let page = Page::parse("/environment", &a, "").unwrap();
            let body = page.environment_at(&db, "1970-01-05").unwrap();
            assert!(body.contains(&page.t("env.note")) && body.contains(&page.t("env.use")));
        }
        let html = p.environment_at(&db, "1970-01-05").unwrap();
        for token in [
            "&lt;stamp&gt;",
            "1969-12-01 → 1969-12-30",
            "<li><bdi>1970-01-01</bdi></li>",
            "<td>5.3</td><td>0</td>",
            "<td>32.7</td>",
            "<td>—</td>",
            "1970-01-01</th><td>40587</td>",
            "<td>-0.042</td>",
            &p.t("env.stale"),
        ] {
            assert!(html.contains(token), "{token}")
        }
        for token in ["<stamp>", "<td>999", "<td>998", "<td>997", "<td>201</td>"] {
            assert!(!html.contains(token))
        }
        let old = Span::load(&db, Feed::Weather, "1969-12-31")
            .unwrap()
            .unwrap();
        assert_eq!(old.last, "1969-12-31");
        assert_eq!(slots(Some("[2]".into()), 90., 10.), [None; 8]);
        assert_eq!(
            slots(Some("[-1,0,91,null,0,0,23,90]".into()), 90., 10.),
            [
                None,
                Some(0.),
                None,
                None,
                Some(0.),
                Some(0.),
                Some(2.3),
                Some(9.)
            ]
        );
    }
    #[test]
    #[ignore = "requires real environment observations"]
    fn measured_environment() {
        let mut db = database(false).unwrap();
        let tx = db.transaction().unwrap();
        let today: String = tx
            .query_row("SELECT date('now')", [], |r| r.get(0))
            .unwrap();
        for feed in [Feed::Weather, Feed::Orientation] {
            let span = Span::load(&tx, feed, &today).unwrap().unwrap();
            eprintln!(
                "{} {} .. {} count={} missing={} imported={}",
                feed.label(),
                span.first,
                span.last,
                span.count,
                span.gaps,
                span.imported
            );
            assert!(span.count > 30);
            match feed {
                Feed::Weather => {
                    let rows = span.recent(&tx, Weather::read).unwrap();
                    let r = &rows[0];
                    let raw:(String,f64,f64,i64)=tx.query_row("SELECT day,f107_obs,ap_avg,kp_sum FROM space_weather JOIN environment_driver USING(day) WHERE day<=? AND flux_quality='OBS' ORDER BY day DESC LIMIT 1",[&span.last],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
                    assert_eq!(
                        (&r.day, r.flux, r.ap_mean, r.kp_sum),
                        (&raw.0, Some(raw.1), Some(raw.2), Some(raw.3 as f64 / 10.))
                    );
                    assert!(r.kp.iter().chain(&r.ap).all(Option::is_some));
                    eprintln!("SW {raw:?}");
                }
                Feed::Orientation => {
                    let rows = span.recent(&tx, Orientation::read).unwrap();
                    let r = &rows[0];
                    let day: String = tx
                        .query_row("SELECT date((?1-40587)*86400,'unixepoch')", [r.mjd], |v| {
                            v.get(0)
                        })
                        .unwrap();
                    assert_eq!(day, r.day);
                    eprintln!("MJD {} UT1-UTC {:?}", r.mjd, r.ut1);
                }
            }
        }
    }
}
