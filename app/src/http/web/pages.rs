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
            &"SELECT count(*),(SELECT count(*) FROM ct_gp) FROM public_index"
                .replace("ct_gp", crate::debris::relation(db)?),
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
        if self.path == "/observations/checks" {
            return self.checks(db);
        }
        if self.path == "/globe" {
            return self.globe(db);
        }
        if self.path == "/models" {
            return self.gallery(db, false);
        }
        if matches!(self.path, "/statistics" | "/browse") {
            return self.population_page(db, None, false);
        }
        if let Some(id) = safety::target_id(self.path) {
            return self.target_safety(db, id);
        }
        if let Some(id) = sources::id(self.path) {
            return self.sources(db, catalogue::anonymous(db, id)?, false);
        }
        if self.path == "/launches" || launches::code(self.path).is_some() {
            return self.launches(db);
        }
        if self.path == "/environment" {
            return self.environment(db);
        }
        if self.path == "/reentry" {
            return self.reentry(db, false);
        }
        let t = |k| self.t(k);
        if let Some(id) = replay::id(self.path) {
            return self.trajectory(db, id);
        }
        if let Some(id) = trajectories::id(self.path) {
            return self.trajectory(db, id);
        }
        if self.path == "/catalogue" {
            return self.catalogue(db);
        }
        if self.path == "/screening/socrates" {
            return self.forecast(db, false);
        }
        if self.path == "/observations" {
            return self.observations(db, store::now_ms().map_err(|_| Failure::internal())?);
        }
        if self.path == "/" && replay::resource("/viewer/clock.wasm").is_some() {
            let preview = store::now_ms()
                .ok()
                .and_then(|at| spacesafety_catalogue::assessment::scene_preview(db, at).ok());
            let pairs = preview
                .as_ref()
                .map_or(&[][..], |p| p.marker_pairs.as_slice());
            if let Ok(globe) = self.globe_with_markers(db, false, pairs)
                && globe.contains("data-fleet=")
            {
                return Ok(self.scene(globe, preview.as_ref()));
            }
        }
        let s = Summary::read(db)?;
        let hero = format!(
            r#"<section class="sky-hero sky-panorama"><div class="sky-eyebrow">{}</div><h1>{}</h1>
<p><span>{} <b>{}</b></span><i></i><span>{} <b>{}</b></span><i></i><span>{} <b>{}</b></span></p>
<div class="sky-hero-actions"><a class="sky-go" href="/catalogue">{} →</a><a class="sky-go" href="/globe">{} ↗</a></div></section><div class="sky-wrap sky-home">"#,
            t("safety.forecast"),
            t("safety.title"),
            t("sky.all"),
            s.objects,
            t("sky.elements"),
            s.gp,
            t("sky.tracked"),
            s.tracked,
            t("sky.browse"),
            t("globe.title")
        );
        let mut out = hero;
        out += &self.safety(db).1;
        out += &self.observations(db, store::now_ms().map_err(|_| Failure::internal())?)?;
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
        out += "</details>";
        if s.tracked > 0 {
            out += &format!(
                r#"<div class="sky-toolbar"><h2>{}</h2><a href="/catalogue?tracked=1">{} ({}) →</a></div>"#,
                t("sky.tracked"),
                t("sky.track"),
                s.tracked
            );
            out += &self.cards(db, true)?;
        }
        out += "</div>";
        Ok(out)
    }
    fn pagination(&self, more: bool) -> String {
        let mut out = String::from("<nav class=\"sky-pages\">");
        let filter = if self.path == "/screening/socrates" {
            format!("upcoming={}", u8::from(self.upcoming))
        } else {
            format!(
                "q={}&amp;tracked={}&amp;view={}",
                utf8_percent_encode(self.q, NON_ALPHANUMERIC),
                self.tracked,
                self.view
            )
        };
        for (show, page, label) in [
            (self.page > 1, self.page - 1, "catalogue.prev"),
            (more, self.page + 1, "catalogue.next"),
        ] {
            if show {
                out += &format!(
                    r#"<a href="?{filter}&amp;page={page}">{}</a>"#,
                    self.t(label)
                )
            }
        }
        out + "</nav>"
    }
    fn local_summary(&self, db: &Connection) -> Api<String> {
        let pairs = if db.table_exists(None, "screening_jobs")? {
            let n:i64=db.query_row("SELECT count(*) FROM (
              SELECT DISTINCT min(trajectory_id,against_trajectory_id),max(trajectory_id,against_trajectory_id)
              FROM screening_jobs WHERE status='completed' AND against_trajectory_id IS NOT NULL AND trajectory_id IS NOT NULL)",[],|r|r.get(0))?;
            self.counted("sky.pairs", n)
        } else {
            self.t("sky.unavailable")
        };
        let events = if db.table_exists(None, "events")? {
            let n: i64 = db.query_row("SELECT count(*) FROM events", [], |r| r.get(0))?;
            self.counted("sky.events", n)
        } else {
            self.t("sky.unavailable")
        };
        Ok(format!(
            r#"<article class="sky-item sky-local"><div class="sky-line"><h2>{}</h2></div><small>{}</small><p>{pairs}</p><strong>{events}</strong></article>"#,
            self.t("sky.local"),
            self.t("sky.compare")
        ))
    }
    fn forecast(&self, db: &Connection, home: bool) -> Api<String> {
        let t = |k| self.t(k);
        let meta = |key: &str| {
            db.query_row("SELECT value FROM socrates_meta WHERE key=?", [key], |r| {
                r.get::<_, String>(0)
            })
            .optional()
        };
        let mut source = String::from("CelesTrak SOCRATES");
        let mut stamp = String::new();
        if db.table_exists(None, "socrates_meta")? {
            if meta("scope")?.as_deref() == Some("sample") {
                source += " · ";
                source += &t("sky.sample")
            }
            if let Some(at) = meta("source_last_modified")?.filter(|s| !s.is_empty()) {
                stamp = t("socrates.sourceStamp").replace("{at}", &esc(&at));
            }
        }
        let mut out = if home {
            format!(
                r#"<div class="sky-line sky-heading"><h2>{}</h2></div><div class="sky-summary">
<a class="sky-pass" href="/screening/socrates"><div class="sky-line"><h2>{}</h2>→</div><small>{source}</small>"#,
                t("sky.predicted"),
                t("sky.forecast")
            )
        } else {
            let mut links = String::new();
            for (value, label) in [(true, "sky.next"), (false, "sky.any")] {
                links += &format!(
                    r#"<a href="?upcoming={}" {}>{}</a>"#,
                    u8::from(value),
                    if self.upcoming == value {
                        r#"aria-current="page""#
                    } else {
                        ""
                    },
                    t(label)
                )
            }
            format!(
                r#"<section class="sky-wrap sky-timeline"><div class="sky-toolbar"><h1>{}</h1><nav class="sky-switch">{links}</nav></div>
<p>{source} · {stamp}</p><p>{} · {}</p><div class="sky-cards compact">"#,
                t("sky.near"),
                t("sky.scope"),
                t("sky.caution")
            )
        };
        let edge = if home || self.upcoming {
            db.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |r| {
                r.get::<_, String>(0)
            })?
        } else {
            String::new()
        };
        let mut stmt=db.prepare("SELECT name1,name2,tca,min_range_km,norad1,norad2 FROM socrates_event WHERE tca>? AND rel_speed_kms>=1 AND min_range_km IS NOT NULL ORDER BY tca,rowid LIMIT ? OFFSET ?")?;
        let limit = if home { 1 } else { SIZE };
        let mut rows = stmt.query(rusqlite::params![
            edge,
            limit + 1,
            if home { 0 } else { (self.page - 1) * SIZE }
        ])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            count += 1;
            if count > limit {
                break;
            }
            let ids = [row.get::<_, u32>(4)?, row.get::<_, u32>(5)?];
            let object = |i: usize| -> Api<String> {
                let name = esc(&row.get::<_, String>(i)?);
                let id = ids[i];
                Ok(if home || id == 0 {
                    name
                } else {
                    format!(r#"<a href="/catalogue/{id}">{name} <bdi>#{id}</bdi></a>"#)
                })
            };
            let (a, b) = (object(0)?, object(1)?);
            let at = esc(&row.get::<_, String>(2)?);
            let km = row.get::<_, f64>(3)?;
            let distance = if km > 0. && km < 0.001 {
                format!("{} m", km * 1000.)
            } else {
                format!("{km:.3} km")
            };
            if !home {
                out += r#"<article class="sky-item">"#
            }
            out += &format!(
                r#"<div class="sky-pair"><strong dir="auto">{a}</strong><div><small>{}</small><b dir="ltr">{distance}</b></div><strong dir="auto">{b}</strong></div><footer><time dir="ltr">{at}</time><span>{}</span></footer>"#,
                t("sky.distance"),
                if home {
                    t("sky.caution")
                } else {
                    self.pair_control(ids)
                }
            );
            if !home {
                out += "</article>"
            }
        }
        if count == 0 {
            out += &t(if home { "sky.none" } else { "sky.empty" })
        }
        if home {
            out += "</a>";
            out += &self.local_summary(db)?;
            Ok(out + "</div>")
        } else {
            out += "</div>";
            out += &self.pagination(count > limit);
            Ok(out + "</section>")
        }
    }
    fn catalogue(&self, db: &Connection) -> Api<String> {
        let t = |k| self.t(k);
        let mut out = format!(
            r#"<section class="sky-wrap"><div class="sky-hero"><h1>{}</h1><form class="sky-search"><input type="hidden" name="tracked" value="{}"><input type="hidden" name="view" value="{}"><input type="search" name="q" maxlength="80" aria-label="{3}" placeholder="{3}" value="{4}"><button>{5}</button></form></div><div class="sky-toolbar"><nav class="sky-switch">"#,
            t("sky.explore"),
            self.tracked,
            self.view,
            t("sky.find"),
            esc(self.q),
            t("nav.searchLabel")
        );
        let q = utf8_percent_encode(self.q, NON_ALPHANUMERIC);
        let link = |filter: &str, view: &str, key: &str| {
            format!(
                r#"<a href="?tracked={filter}&amp;view={view}&amp;q={q}" {}>{}</a>"#,
                if filter == self.tracked && view == self.view {
                    r#"aria-current="page""#
                } else {
                    ""
                },
                self.t(key)
            )
        };
        for (filter, key) in [
            ("", "sky.all"),
            ("gp", "sky.elements"),
            ("1", "sky.tracked"),
        ] {
            out += &link(filter, self.view, key)
        }
        out += &format!(
            r#"<a href="/globe?q={q}" data-catalogue-map="/scene/catalogue?tracked={}&amp;q={q}" data-label="{}" data-shown="{}" data-empty="{7}" title="{3}" aria-label="{3}"><svg aria-hidden="true" viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.6"><circle cx="12" cy="12" r="9"/><ellipse cx="12" cy="12" rx="4" ry="9"/><path d="M3 12h18"/></svg></a><output role="status"></output><a href="/statistics">{4}</a><a href="/browse?q={q}">{5}</a><a href="/models">{6}</a></nav><nav class="sky-switch">"#,
            self.tracked,
            esc(&if self.q.is_empty() {
                self.t(match self.tracked {
                    "1" => "sky.tracked",
                    "gp" => "sky.elements",
                    _ => "sky.all",
                })
            } else {
                self.q.to_owned()
            }),
            t("globe.shown"),
            t("globe.title"),
            t("pop.stats"),
            t("pop.browse"),
            t("mesh.title"),
            t("ops.empty")
        );
        for (view, key) in [("grid", "sky.grid"), ("list", "sky.list")] {
            out += &link(self.tracked, view, key)
        }
        out += "</nav></div>";
        out += &self.cards(db, false)?;
        Ok(out + "</section>")
    }
    fn catalogue_hits(&self, db: &Connection, home: bool) -> Api<String> {
        // Only trusted SQL constants are composed. Search and page inputs remain bound.
        let arcs = trajectories::arcs_sql(db)?;
        let source = match (home, self.tracked) {
            (true, _) | (_, "1") => {
                "SELECT a.norad,coalesce(p.name,'NORAD '||a.norad) name FROM arcs a LEFT JOIN public_index p USING(norad)"
            }
            (_, "gp") => "SELECT norad,name FROM ct_gp",
            _ => "SELECT norad,name FROM public_index",
        };
        Ok(format!("WITH arcs AS ({arcs}), pool AS ({source}),
        hits AS (SELECT norad,name FROM pool WHERE ?1='' OR instr(upper(name),upper(?1))>0 OR CAST(norad AS TEXT)=?1 ORDER BY CAST(norad AS TEXT)=?1 DESC,norad"))
    }

    pub(super) fn catalogue_ids(&self, db: &Connection) -> Api<Vec<u32>> {
        let hits = self.catalogue_hits(db, false)?;
        let sql =
            format!("{hits}) SELECT norad FROM hits ORDER BY CAST(norad AS TEXT)=?1 DESC,norad")
                .replace("ct_gp", crate::debris::relation(db)?);
        let mut stmt = db.prepare(&sql)?;
        let ids = stmt
            .query_map([self.q], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ids)
    }

    fn cards(&self, db: &Connection, home: bool) -> Api<String> {
        let t = |k| self.t(k);
        let mut out = if !home && self.view == "list" {
            String::from(r#"<div class="sky-cards compact">"#)
        } else {
            String::from(r#"<div class="sky-cards">"#)
        };
        let hits = self.catalogue_hits(db, home)?;
        let mut stmt=db.prepare(&format!("{hits} LIMIT ?2 OFFSET ?3)
SELECT h.norad,h.name,c.launch,c.decay,c.perigee,c.apogee,coalesce(g.inclination,c.inclination),g.epoch,a.id,a.end_at,g.motion,g.eccentricity,g.raan,g.argp,g.anomaly,
 c.norad IS NOT NULL OR g.norad IS NOT NULL OR EXISTS(SELECT 1 FROM sl_index m WHERE m.norad=h.norad)
 FROM hits h LEFT JOIN ct_satcat c USING(norad) LEFT JOIN ct_gp g USING(norad) LEFT JOIN arcs a USING(norad)
 ORDER BY CAST(h.norad AS TEXT)=?1 DESC,h.norad").replace("ct_gp",crate::debris::relation(db)?))?;
        let limit = if home { 4 } else { SIZE };
        let mut rows = stmt.query(rusqlite::params![
            if home { "" } else { self.q },
            limit + 1,
            if home { 0 } else { (self.page - 1) * SIZE }
        ])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            count += 1;
            if count > limit {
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
            out += "</div>";
            if !home && row.get::<_, bool>(15)? {
                out += &format!(
                    r#"<a class="sky-item-link" href="/catalogue/{}">{} →</a>"#,
                    row.get::<_, i64>(0)?,
                    t("cat.sources")
                );
            }
            if let Some(id) = row
                .get::<_, Option<String>>(8)?
                .filter(|id| trajectories::valid(id))
            {
                let until = esc(&row.get::<_, String>(9)?);
                out += &format!(
                    r#"<small>{} <bdi>{until}</bdi></small><a class="sky-item-link" href="/trajectories/{id}">{} →</a>"#,
                    t("sky.until"),
                    t("sky.track")
                );
            }
            if !home && row.get::<_, Option<String>>(7)?.is_some() {
                out += &format!(
                    "<details><summary>{}</summary><small dir=\"ltr\">",
                    t("sky.elements")
                );
                for (i, key, unit) in [
                    (10, "n", " rev/d"),
                    (11, "e", ""),
                    (12, "Ω", "°"),
                    (13, "ω", "°"),
                    (14, "M", "°"),
                ] {
                    if let Some(v) = row.get::<_, Option<f64>>(i)? {
                        out += &format!("{key} = {v}{unit}<br>")
                    }
                }
                out += "</small></details>";
            }
            out += "</article>";
        }
        if count == 0 {
            out += &t("catalogue.noMatch")
        }
        out += "</div>";
        if !home {
            out += &self.pagination(count > limit)
        }
        Ok(out)
    }
}
