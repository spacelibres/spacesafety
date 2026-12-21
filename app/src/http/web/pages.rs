use super::*;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rusqlite::OptionalExtension;

const SIZE: u32 = 20;
struct Summary {
    objects: i64,
    gp: i64,
    tracked: i64,
}
impl Summary {
    fn read(db: &Connection) -> Api<Self> {
        let (objects, gp) = db.query_row(
            "SELECT count(*),(SELECT count(*) FROM ct_gp) FROM public_index",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let tracked = if db.table_exists(None, "itc_origins")?
            && db.table_exists(None, "trajectories")?
        {
            db.query_row("SELECT count(DISTINCT i.norad_id) FROM itc_origins i JOIN trajectories t ON t.id=i.trajectory_id WHERE t.upload_type='definitive' AND t.file_format='itc'",[],|r|r.get(0))?
        } else {
            0
        };
        Ok(Self {
            objects,
            gp,
            tracked,
        })
    }
}
impl Page<'_> {
    pub(super) fn render(&self, db: &Connection) -> Api<String> {
        let t = |k| self.t(k);
        if self.path == "/catalogue" {
            return self.catalogue(db);
        }
        if self.path == "/screening/socrates" {
            return self.forecast(db, false);
        }
        let s = Summary::read(db)?;
        let mut out = format!(
            r#"<section class="sky-hero sky-panorama"><div class="sky-eyebrow">{}</div><h1>{}</h1>
<p><span>{} <b>{}</b></span><i></i><span>{} <b>{}</b></span><i></i><span>{} <b>{}</b></span></p>
<a class="sky-go" href="/catalogue">{} →</a></section><div class="sky-wrap">
<section class="obs-section"><h2>{}</h2><div class="obs-grid">"#,
            t("sky.network"),
            t("sky.sky"),
            t("sky.all"),
            s.objects,
            t("sky.elements"),
            s.gp,
            t("sky.tracked"),
            s.tracked,
            t("sky.browse"),
            t("sky.observed")
        );
        for (key, source, title) in [
            ("radio", "SatNOGS", "sky.radio"),
            ("solar", "NOAA GOES", "sky.solar"),
        ] {
            out += &format!(
                r#"<article><div class="sky-line"><h3>{}</h3><small>{source}</small></div>"#,
                t(title)
            );
            let row=db.query_row("WITH latest AS (SELECT json_extract(payload,'$[0]') AS item FROM observation_feed WHERE source=? AND json_valid(payload))
SELECT datetime(json_extract(item,'$.at')/1000,'unixepoch'), unixepoch()-json_extract(item,'$.at')/1000>1800, json_extract(item,'$.name'),json_extract(item,'$.flux') FROM latest WHERE datetime(json_extract(item,'$.at')/1000,'unixepoch') IS NOT NULL",[key],|r|Ok((r.get::<_,String>(0)?,r.get::<_,bool>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,Option<f64>>(3)?))).optional()?;
            if let Some((at, old, name, flux)) = row {
                let value = match key {
                    "solar" => flux
                        .filter(|f| f.is_finite() && *f > 0.)
                        .map(|f| format!("{:.2} nW/m²", f * 1e9)),
                    _ => name.filter(|n| !n.is_empty()).map(|n| esc(&n)),
                }
                .unwrap_or_else(|| t("sky.missing"));
                out += &format!(
                    r#"<div class="obs-date"><time dir="ltr">{at} UTC</time><span>{}</span></div><bdi class="obs-value">{value}</bdi>"#,
                    if old { t("sky.older") } else { String::new() }
                );
            } else {
                out += &format!("<p>{}</p>", t("sky.missing"))
            }
            if key == "radio" {
                out += &format!("<br><small>{}</small>", t("sky.signalNote"))
            }
            out += "</article>";
        }
        out += "</div></section>";
        out += &self.forecast(db, true)?;
        out += &format!(
            r#"<details class="source-sync"><summary>{}</summary>"#,
            t("sky.sync")
        );
        let mut stmt=db.prepare("SELECT feed,rows,datetime(received/1000,'unixepoch'),error IS NOT NULL FROM public_sync ORDER BY feed")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let name = match row.get::<_, String>(0)?.as_str() {
                "manifest" => "Starlink ITC",
                "gp" => "CelesTrak GP",
                "satcat" => "CelesTrak SATCAT",
                "socrates" => "CelesTrak SOCRATES",
                _ => continue,
            };
            let count = row
                .get::<_, Option<i64>>(1)?
                .map_or("—".into(), |n| n.to_string());
            let at = row
                .get::<_, Option<String>>(2)?
                .map_or("—".into(), |s| format!("{s} UTC"));
            out += &format!(
                r#"<div><strong>{name}</strong><span>{count}</span><time dir="ltr">{at}</time><small>{}</small></div>"#,
                if row.get(3)? {
                    t("sky.unavailable")
                } else {
                    String::new()
                }
            );
        }
        out += "</details></div>";
        Ok(out)
    }
    fn pagination(&self, more: bool) -> String {
        let mut out = String::from("<nav class=\"sky-pages\">");
        let q = utf8_percent_encode(self.q, NON_ALPHANUMERIC);
        for (show, page, label) in [
            (self.page > 1, self.page - 1, "catalogue.prev"),
            (more, self.page + 1, "catalogue.next"),
        ] {
            if show {
                out += &format!(r#"<a href="?q={q}&amp;page={page}">{}</a>"#, self.t(label))
            }
        }
        out + "</nav>"
    }
    fn forecast(&self, db: &Connection, home: bool) -> Api<String> {
        let t = |k| self.t(k);
        let mut out = format!(
            r#"<section class="sky-wrap sky-timeline"><div class="sky-line"><h2>{}</h2><a href="/screening/socrates">CelesTrak SOCRATES ↗</a></div><p>{} · {}</p><div class="sky-cards compact">"#,
            t(if home { "sky.forecast" } else { "sky.near" }),
            t("sky.scope"),
            t("sky.caution")
        );
        let mut stmt=db.prepare("SELECT name1,name2,tca,min_range_km FROM socrates_event WHERE tca>strftime('%Y-%m-%dT%H:%M:%fZ','now') AND rel_speed_kms>=1 AND min_range_km IS NOT NULL ORDER BY tca,rowid LIMIT ? OFFSET ?")?;
        let limit = if home { 1 } else { SIZE };
        let mut rows = stmt.query([limit + 1, if home { 0 } else { (self.page - 1) * SIZE }])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            count += 1;
            if count > limit {
                break;
            }
            out += &format!(
                r#"<article class="sky-item"><strong dir="ltr">{} · {}</strong><time dir="ltr">{}</time><span>{} <bdi>{:.3} km</bdi></span></article>"#,
                esc(&row.get::<_, String>(0)?),
                esc(&row.get::<_, String>(1)?),
                esc(&row.get::<_, String>(2)?),
                t("sky.distance"),
                row.get::<_, f64>(3)?
            );
        }
        if count == 0 {
            out += &t("sky.none")
        }
        out += "</div>";
        if !home {
            out += &self.pagination(count > limit)
        }
        Ok(out + "</section>")
    }
    fn catalogue(&self, db: &Connection) -> Api<String> {
        let t = |k| self.t(k);
        let mut out = format!(
            r#"<section class="sky-wrap"><div class="sky-hero"><h1>{}</h1><form class="sky-search"><input type="search" name="q" maxlength="80" aria-label="{1}" placeholder="{1}" value="{2}"><button>{3}</button></form></div><div class="sky-toolbar"><h2>{4}</h2></div><div class="sky-cards">"#,
            t("sky.explore"),
            t("sky.find"),
            esc(self.q),
            t("nav.searchLabel"),
            t("sky.all")
        );
        let mut stmt=db.prepare("WITH hits AS (SELECT norad,name FROM public_index WHERE ?1='' OR instr(upper(name),upper(?1))>0 OR CAST(norad AS TEXT)=?1 ORDER BY CAST(norad AS TEXT)=?1 DESC,norad LIMIT ?2 OFFSET ?3)
SELECT h.norad,h.name,c.launch,c.decay,c.perigee,c.apogee,coalesce(g.inclination,c.inclination),g.epoch FROM hits h LEFT JOIN ct_satcat c USING(norad) LEFT JOIN ct_gp g USING(norad) ORDER BY CAST(h.norad AS TEXT)=?1 DESC,h.norad")?;
        let mut rows = stmt.query(rusqlite::params![self.q, SIZE + 1, (self.page - 1) * SIZE])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            count += 1;
            if count > SIZE {
                break;
            }
            out += &format!(
                r#"<article class="sky-item"><div class="sky-item-title"><strong>{}</strong><small>NORAD {}</small></div><div class="sky-metrics">"#,
                esc(&row.get::<_, String>(1)?),
                row.get::<_, i64>(0)?
            );
            let mut metrics = String::new();
            for (i, key) in [
                (2, "sky.launched"),
                (3, "sky.reentered"),
                (7, "sky.elements"),
            ] {
                if let Some(value) = row.get::<_, Option<String>>(i)? {
                    metrics += &format!("<span>{} <bdi>{}</bdi></span>", t(key), esc(&value))
                }
            }
            if row.get::<_, Option<String>>(3)?.is_none()
                && let (Some(a), Some(b)) =
                    (row.get::<_, Option<f64>>(4)?, row.get::<_, Option<f64>>(5)?)
            {
                metrics += &format!("<span>{} <bdi>{a} / {b} km</bdi></span>", t("sky.range"))
            }
            if let Some(i) = row.get::<_, Option<f64>>(6)? {
                metrics += &format!("<span>{} <bdi>{i}°</bdi></span>", t("sky.incl"))
            }
            if metrics.is_empty() {
                metrics = t("sky.index")
            }
            out += &metrics;
            out += "</div></article>";
        }
        if count == 0 {
            out += &t("catalogue.noMatch")
        }
        out += "</div>";
        out += &self.pagination(count > SIZE);
        Ok(out + "</section>")
    }
}
