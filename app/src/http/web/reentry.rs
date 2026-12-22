//! Catalogue dates, historical tracking messages and forecasts have different meanings.
//! Only the certificate workspace reads the vendor message tables.
use super::*;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rusqlite::{OptionalExtension, Row, params};
use std::fmt::Write;

const SIZE: i64 = 20;
const SATCAT:&str="SELECT norad,name,decay AS epoch,owner AS country,kind AS class,'CelesTrak SATCAT' AS feed
FROM ct_satcat WHERE center='EA' AND length(decay)=10 AND date(decay,'+0 days')=decay AND decay<=date(?1)";
const HISTORY:&str="SELECT norad_id AS norad,name,decay_epoch AS epoch,country,rcs_size AS class,source AS feed FROM
(SELECT *,row_number() OVER(PARTITION BY norad_id ORDER BY julianday(msg_epoch) DESC,msg_epoch DESC) AS rn
FROM space_track_decay WHERE msg_type='Historical') WHERE rn=1 AND julianday(decay_epoch)<=julianday(?1)";
const TIP:&str="SELECT norad_id AS norad,NULL AS name,decay_epoch AS epoch,window_min AS minutes,direction,lat_deg AS lat,lon_deg AS lon,high_interest,msg_epoch,'Space-Track TIP' AS feed
FROM (SELECT *,row_number() OVER(PARTITION BY norad_id,julianday(decay_epoch) ORDER BY julianday(msg_epoch) DESC,tip_id DESC) AS rn
FROM space_track_tip WHERE julianday(decay_epoch)>=julianday(?1)) WHERE rn=1";
const KEEP:&str="SELECT norad_id AS norad,name,decay_epoch AS epoch,window_hours*60 AS minutes,direction,lat,lon,high_interest,msg_epoch,'KeepTrack' AS feed
FROM keeptrack_reentry WHERE julianday(decay_epoch)>=julianday(?1)";

fn text(r: &Row<'_>, key: &str) -> rusqlite::Result<String> {
    Ok(r.get::<_, Option<String>>(key)?
        .filter(|s| !s.is_empty())
        .map_or("—".into(), |s| esc(&s)))
}
fn metric(out: &mut String, key: &str, val: &str) {
    write!(out, "<span>{key}<bdi>{val}</bdi></span>").unwrap()
}
struct Timeline {
    years: Vec<(i64, i64)>,
    total: i64,
    current: i64,
}
impl Timeline {
    fn read(db: &Connection, source: &str, now: &str) -> Api<Self> {
        let mut stmt=db.prepare(&format!("SELECT CAST(strftime('%Y',epoch) AS INTEGER),count(*) FROM ({source}) GROUP BY 1 ORDER BY 1 DESC"))?;
        let years = stmt
            .query_map([now], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<(i64, i64)>>>()?;
        let total = years.iter().map(|(_, count)| count).sum();
        let current = years
            .iter()
            .find(|(yr, _)| yr.to_string() == now[..4])
            .map_or(0, |p| p.1);
        Ok(Self {
            years,
            total,
            current,
        })
    }
    fn draw(&self, out: &mut String, label: &str, selected: &str) {
        if self.total == 0 {
            return;
        }
        let peak = self.years.iter().take(20).map(|v| v.1).max().unwrap();
        write!(
            out,
            r#"<article class="entry-graph"><h3>{label}</h3><div class="entry-years">"#
        )
        .unwrap();
        for (i, (year, n)) in self.years.iter().take(20).enumerate() {
            if i == 5 {
                write!(
                    out,
                    r#"</div><details><summary>{year} – {}</summary><div class="entry-years">"#,
                    self.years[self.years.len().min(20) - 1].0
                )
                .unwrap()
            }
            let current = if year.to_string() == selected {
                r#"aria-current="true""#
            } else {
                ""
            };
            write!(out,r##"<a href="?year={year}#records" {current}><time>{year}</time><svg aria-hidden="true" viewBox="0 0 {peak} 10" preserveAspectRatio="none"><rect width="{n}" height="10" fill="currentColor"/></svg><bdi>{n}</bdi></a>"##).unwrap()
        }
        out.push_str("</div>");
        if self.years.len() > 5 {
            out.push_str("</details>")
        }
        out.push_str("</article>");
    }
}

impl Page<'_> {
    pub(super) fn reentry(&self, db: &Connection, protected: bool) -> Api<String> {
        let now = store::utc(db, store::now_ms().map_err(|_| Failure::internal())?)
            .map_err(|_| Failure::internal())?;
        self.reentry_at(db, protected, &now)
    }
    fn reentry_at(&self, db: &Connection, protected: bool, now: &str) -> Api<String> {
        let mut out = format!(
            r#"<section class="sky-wrap entry-wrap"><h1>{}</h1>"#,
            self.t("entry.title")
        );
        if protected {
            self.future_entries(db, now, &mut out)?;
        }
        let (table, source, heading, provider) = if protected {
            ("space_track_decay", HISTORY, "entry.history", "Space-Track")
        } else {
            ("ct_satcat", SATCAT, "entry.dates", "CelesTrak SATCAT")
        };
        write!(
            out,
            r#"<section class="obs-section"><h2>{}</h2><small>{provider}</small>"#,
            self.t(heading)
        )
        .unwrap();
        if !db.table_exists(None, table)? {
            return Ok(out + " · " + &self.t("sky.unavailable") + "</section></section>");
        }
        if !protected && db.table_exists(None, "public_sync")? {
            let stamp:Option<(Option<String>,bool)>=db.query_row("SELECT datetime(received/1000,'unixepoch'),error IS NOT NULL FROM public_sync WHERE feed='satcat'",[],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            if let Some((at, failed)) = stamp {
                if let Some(at) = at {
                    write!(
                        out,
                        "<small> · {} <bdi>{at} UTC</bdi></small>",
                        self.t("ops.updated")
                    )
                    .unwrap()
                }
                if failed {
                    write!(out, "<small> · {}</small>", self.t("sky.unavailable")).unwrap()
                }
            }
        }
        let stats = Timeline::read(db, source, now)?;
        write!(out,r#"<div class="entry-head"><span>{}<strong>{}</strong></span><span>{} UTC<strong>{}</strong></span>"#,self.t("entry.objects"),stats.total,&now[..4],stats.current).unwrap();
        if protected {
            let count: i64 = db.query_row(
                "SELECT count(*) FROM space_track_decay WHERE msg_type='Prediction'",
                [],
                |r| r.get(0),
            )?;
            write!(
                out,
                "<span>Space-Track · {} ({})<strong>{count}</strong></span>",
                self.t("entry.forecasts"),
                self.t("risk.dates")
            )
            .unwrap();
        }
        out += "</div>";
        stats.draw(&mut out, &self.t("entry.years"), self.year);
        out += "</section>";
        let year = self.year;
        write!(out,r##"<form id="records" class="sky-switch" action="#records"><input type="hidden" name="year" value="{year}">"##).unwrap();
        if !year.is_empty() {
            write!(
                out,
                r##"<a href="/reentry#records">{year} × · {}</a>"##,
                self.t("risk.dates")
            )
            .unwrap()
        }
        write!(out,r#"<input type="search" class="cs-trigger" name="q" aria-label="{0}" placeholder="{0}" value="{1}"><button class="cs-trigger">{2}</button></form><div class="sky-cards">"#,self.t("sky.find"),esc(self.q),self.t("nav.searchLabel")).unwrap();
        let mut stmt=db.prepare(&format!("SELECT * FROM ({source}) WHERE (?5='' OR strftime('%Y',epoch)=?5) AND (?2='' OR instr(upper(name),upper(?2))>0 OR CAST(norad AS TEXT)=?2) ORDER BY julianday(epoch) DESC,norad LIMIT ?3 OFFSET ?4"))?;
        let mut rows = stmt.query(params![
            now,
            self.q,
            SIZE + 1,
            (self.page - 1) * SIZE as u32,
            year
        ])?;
        let mut n = 0;
        while let Some(r) = rows.next()? {
            n += 1;
            if n > SIZE {
                break;
            }
            let id: i64 = r.get("norad")?;
            let info = if protected { "RCS " } else { "" };
            let heading = format!(
                r#"<div class="sky-item-title"><strong>{}</strong><small>NORAD {id}</small></div>"#,
                text(r, "name")?
            );
            if protected {
                write!(out, r#"<article class="sky-item">{heading}"#).unwrap()
            } else {
                write!(
                    out,
                    r#"<a class="sky-item" href="/catalogue?q={id}">{heading}"#
                )
                .unwrap()
            }
            write!(
                out,
                r#"<bdi>{}</bdi><small>{} · {} · {info}{}</small>"#,
                text(r, "epoch")?,
                text(r, "feed")?,
                text(r, "country")?,
                text(r, "class")?
            )
            .unwrap();
            out += if protected { "</article>" } else { "</a>" };
        }
        if n == 0 {
            out += &self.t("ops.empty")
        }
        out += r#"</div><nav class="sky-pages">"#;
        for (show, page, key) in [
            (self.page > 1, self.page - 1, "catalogue.prev"),
            (n > SIZE, self.page + 1, "catalogue.next"),
        ] {
            if show {
                write!(
                    out,
                    r#"<a href="?page={page}&amp;year={year}&amp;q={}#records">{}</a>"#,
                    utf8_percent_encode(self.q, NON_ALPHANUMERIC),
                    self.t(key)
                )
                .unwrap()
            }
        }
        Ok(out + "</nav></section>")
    }
    fn future_entries(&self, db: &Connection, now: &str, out: &mut String) -> Api<()> {
        write!(
            out,
            r#"<section class="obs-section"><h2>{}</h2><div class="entry-head">"#,
            self.t("entry.forecasts")
        )
        .unwrap();
        let mut queries = Vec::new();
        for (table, label, query) in [
            ("space_track_tip", "Space-Track TIP", TIP),
            ("keeptrack_reentry", "KeepTrack", KEEP),
        ] {
            let value = if db.table_exists(None, table)? {
                queries.push(query);
                db.query_row(&format!("SELECT count(*) FROM ({query})"), [now], |r| {
                    r.get::<_, i64>(0)
                })?
                .to_string()
            } else {
                self.t("sky.unavailable")
            };
            write!(out, "<span>{label}<strong>{value}</strong></span>").unwrap();
        }
        out.push_str("</div>");
        if queries.is_empty() {
            out.push_str("</section>");
            return Ok(());
        }
        let names = if db.table_exists(None, "master_object")? {
            "(SELECT name FROM master_object m WHERE m.norad_id=f.norad)"
        } else if db.table_exists(None, "ct_satcat")? {
            "(SELECT name FROM ct_satcat c WHERE c.norad=f.norad)"
        } else {
            "NULL"
        };
        let mut stmt=db.prepare(&format!("SELECT *,coalesce({names},f.name) AS object_name,round((julianday(epoch)-julianday(?1))*86400) AS seconds FROM ({}) f ORDER BY julianday(epoch),norad,feed LIMIT 100",queries.join(" UNION ALL ")))?;
        let mut rows = stmt.query([now])?;
        let mut empty = true;
        out.push_str(r#"<div class="sky-cards">"#);
        while let Some(r) = rows.next()? {
            empty = false;
            self.entry_card(r, out)?;
        }
        if empty {
            out.push_str(&self.t("ops.empty"))
        }
        out.push_str("</div></section>");
        Ok(())
    }
    fn entry_card(&self, r: &Row<'_>, out: &mut String) -> Api<()> {
        let number = |col: &str, unit: &str| -> rusqlite::Result<String> {
            Ok(r.get::<_, Option<f64>>(col)?
                .filter(|v| v.is_finite())
                .map_or_else(|| "—".into(), |v| format!("{v}{unit}")))
        };
        let highlight = if r.get::<_, bool>("high_interest")? {
            format!(" · {}", self.t("entry.interest"))
        } else {
            String::new()
        };
        write!(out,r#"<article class="sky-item"><div class="sky-item-title"><strong>{}</strong><small>NORAD {}</small></div><small>{}{highlight}</small><bdi>{}</bdi><div class="sky-metrics">"#,text(r,"object_name")?,r.get::<_,i64>("norad")?,text(r,"feed")?,text(r,"epoch")?).unwrap();
        let s = r.get::<_, f64>("seconds")? as u64;
        metric(
            out,
            &self.t("entry.remaining"),
            &format!("{} h {} min {} s", s / 3600, s / 60 % 60, s % 60),
        );
        metric(out, &self.t("entry.window"), &number("minutes", " min")?);
        metric(out, &self.t("entry.direction"), &text(r, "direction")?);
        metric(
            out,
            &self.t("entry.location"),
            &format!("{} / {}", number("lat", "°")?, number("lon", "°")?),
        );
        metric(out, &self.t("ops.updated"), &text(r, "msg_epoch")?);
        out.push_str("</div></article>");
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    const NOW: &str = "2026-01-01T00:00:00.000Z";
    #[test]
    fn reentry_provenance() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../public.sql")).unwrap();
        let args = Words::new();
        let p = Page::parse("/reentry", &args, "").unwrap();
        assert!(
            p.reentry_at(&db, true, NOW)
                .unwrap()
                .contains(&p.t("sky.unavailable"))
        );
        db.execute_batch("INSERT INTO ct_satcat(norad,name,center,decay) VALUES
(1,'<A>','EA','2025-12-31'),(2,'Future','EA','2026-01-02'),(3,'Moon','MO','2025-11-11'),(4,'Invalid','EA','2025-02-29');
CREATE TABLE space_track_tip(norad_id,msg_epoch,decay_epoch,window_min,direction,lat_deg,lon_deg,high_interest,tip_id);
INSERT INTO space_track_tip VALUES(1,'2025-12-29','2026-01-01T01:00:00Z',45,'old',0,0,0,'a'),
(1,'2025-12-30','2026-01-01T01:00:00.000Z',0,'<new>',0,NULL,1,'b'),
(1,'2025-12-31','2025-12-31T23:59:59Z',0,'expired',0,0,0,'c');
CREATE TABLE keeptrack_reentry(norad_id,name,decay_epoch,window_hours,direction,lat,lon,high_interest,msg_epoch);
INSERT INTO keeptrack_reentry VALUES(1,'B','2026-01-01T01:00:00Z',1.5,NULL,NULL,0,0,NULL),
(2,'oldkeep','2025-12-31',0,NULL,0,0,0,NULL);
CREATE TABLE space_track_decay(norad_id,name,decay_epoch,country,rcs_size,source,msg_epoch,msg_type);
INSERT INTO space_track_decay VALUES(7,'earlier','2024-01-01',NULL,NULL,'TIP','2024-01-02','Historical'),
(7,'corrected','2025-01-01',NULL,NULL,'TIP','2025-01-02','Historical'),
(8,'forecastonly','2025-01-01',NULL,NULL,'TIP','2025-01-01','Prediction');PRAGMA query_only=ON;").unwrap();
        let a = Timeline::read(&db, SATCAT, NOW).unwrap();
        assert_eq!((a.total, a.current), (1, 0));
        let public = p.reentry_at(&db, false, NOW).unwrap();
        assert!(
            public.contains("&lt;A&gt;")
                && !public.contains("KeepTrack")
                && !public.contains("corrected")
        );
        let f = Words::from([("year".into(), "2024".into())]);
        assert!(
            !Page::parse("/reentry", &f, "")
                .unwrap()
                .reentry_at(&db, false, NOW)
                .unwrap()
                .contains("&lt;A&gt;")
        );
        let work = p.reentry_at(&db, true, NOW).unwrap();
        for v in [
            "90 min",
            "0 min",
            "0° / —",
            "1 h 0 min",
            "&lt;new&gt;",
            "corrected",
            "KeepTrack<strong>1",
            "Space-Track TIP<strong>1",
            "2026 UTC<strong>0",
        ] {
            assert!(work.contains(v), "{v}")
        }
        for v in [
            "oldkeep",
            "expired",
            "earlier",
            "forecastonly",
            "45 min",
            "<new>",
        ] {
            assert!(!work.contains(v), "{v}")
        }
        assert_eq!(work.matches("NORAD 1<").count(), 2);
    }
    #[test]
    #[ignore = "requires local SATCAT"]
    fn reentry_observed() {
        let mut db = database(false).unwrap();
        let tx = db.transaction().unwrap();
        let now = store::utc(&tx, store::now_ms().unwrap()).unwrap();
        let timeline = Timeline::read(&tx, SATCAT, &now).unwrap();
        let count:i64=tx.query_row("SELECT count(*) FROM ct_satcat WHERE center='EA' AND decay IS NOT NULL AND decay<>'' AND decay<=date('now')",[],|r|r.get(0)).unwrap();
        eprintln!(
            "SATCAT dates {count}, this year {}, latest {:?}",
            timeline.current,
            timeline.years.first()
        );
        assert_eq!(count, timeline.total);
        assert!(count > 20);
        let args = Words::new();
        let p = Page::parse("/reentry", &args, "").unwrap();
        let html = p.render(&tx).unwrap();
        assert_eq!(html.matches("href=\"/catalogue?q=").count(), 20);
    }
}
