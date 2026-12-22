//! Public SATCAT groupings are independent of launch statistics and schedules.
use super::*;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rusqlite::params;
use std::fmt::Write;
mod feeds;
#[cfg(test)]
mod tests;

const PAGE: u32 = 20;
const MEMBERS: &str =
    "SELECT substr(intl,1,8) AS code,intl,name,norad,kind,site,launch FROM ct_satcat
WHERE length(intl) BETWEEN 9 AND 11 AND intl GLOB '[12][0-9][0-9][0-9]-[0-9][0-9][0-9][A-Z]*'
AND substr(intl,9) NOT GLOB '*[^A-Z]*' AND substr(intl,6,3)<>'000'
AND date(launch,'+0 days')=launch AND launch<=date('now')";

pub(super) fn code(path: &str) -> Option<&str> {
    let id = path.strip_prefix("/launches/")?;
    (id.len() == 8
        && id.bytes().enumerate().all(|(i, c)| {
            if i == 4 {
                c == b'-'
            } else {
                c.is_ascii_digit()
            }
        }))
    .then_some(id)
}
struct LaunchGroup {
    code: String,
    first: String,
    last: String,
    example: String,
    objects: i64,
    payloads: i64,
    rockets: i64,
    debris: i64,
}
impl LaunchGroup {
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            code: r.get(0)?,
            first: r.get(1)?,
            last: r.get(2)?,
            example: r.get(3)?,
            objects: r.get(4)?,
            payloads: r.get(5)?,
            rockets: r.get(6)?,
            debris: r.get(7)?,
        })
    }
}
impl Page<'_> {
    pub(super) fn launches(&self, db: &Connection) -> Api<String> {
        let mut out = format!(
            r#"<section class="sky-wrap entry-wrap"><h1>{}</h1><section class="obs-section"><div class="sky-line"><small>{}</small><a href="https://celestrak.org/satcat/satcat-format.php" rel="noreferrer" target="_blank">CelesTrak SATCAT ↗</a></div>"#,
            self.t("launch.groups"),
            self.t("launch.note")
        );
        if !db.table_exists(None, "ct_satcat")? {
            return Ok(out + &self.t("sky.unavailable") + "</section></section>");
        }
        let id = code(self.path);
        let offset = (self.page - 1) * PAGE;
        let mut n = 0;
        if let Some(id) = id {
            let count: i64 = db.query_row(
                &format!("SELECT count(*) FROM ({MEMBERS}) WHERE code=?1"),
                [id],
                |r| r.get(0),
            )?;
            if count == 0 {
                return Err(Failure::missing("unknown launch group".into()));
            }
            write!(out,r#"<div class="sky-toolbar"><h2><bdi>{id}</bdi> · {} {count}</h2><nav class="sky-switch"><a href="/launches?year={}">{} ↗</a></nav></div></section><div class="sky-cards">"#,self.t("entry.objects"),&id[..4],self.t("entry.years")).unwrap();
            let mut stmt=db.prepare(&format!("SELECT norad,name,intl,coalesce(nullif(kind,''),'—'),coalesce(nullif(site,''),'—'),launch FROM ({MEMBERS}) WHERE code=?1 ORDER BY norad LIMIT ?2 OFFSET ?3"))?;
            let mut rows = stmt.query(params![id, PAGE + 1, offset])?;
            while let Some(r) = rows.next()? {
                n += 1;
                if n > PAGE {
                    break;
                }
                let norad: i64 = r.get(0)?;
                let col = |i: usize| r.get::<_, String>(i).map(|s| esc(&s));
                let kind = match col(3)?.as_str() {
                    "PAY" => self.t("launch.payload"),
                    "R/B" => self.t("launch.rocket"),
                    "DEB" => self.t("launch.debris"),
                    other => other.into(),
                };
                write!(out,r#"<a class="sky-item" href="/catalogue?q={norad}"><div class="sky-item-title"><strong>{}</strong><small>NORAD {norad}</small></div><bdi>{} · {kind}</bdi><small><bdi>{} · {}</bdi></small></a>"#,col(1)?,col(2)?,col(5)?,col(4)?).unwrap()
            }
        } else {
            self.satcat_stamp(db, &mut out)?;
            let year = self.year;
            let mut years=db.prepare(&format!("SELECT CAST(substr(code,1,4) AS INTEGER),count(DISTINCT code) FROM ({MEMBERS}) GROUP BY 1 ORDER BY 1 DESC"))?;
            let years = years
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let current: i64 =
                db.query_row("SELECT CAST(strftime('%Y','now') AS INTEGER)", [], |r| {
                    r.get(0)
                })?;
            let timeline = history::Timeline {
                total: years.iter().map(|r| r.1).sum(),
                current: years.iter().find(|r| r.0 == current).map_or(0, |r| r.1),
                years,
            };
            write!(out,r#"<div class="entry-head"><span>{}<strong>{}</strong></span><span>{current} UTC<strong>{}</strong></span></div>"#,self.t("launch.groups"),timeline.total,timeline.current).unwrap();
            timeline.draw(&mut out, &self.t("entry.years"), year);
            out += "</section>";
            self.history_filter(&mut out);
            // HAVING keeps every member when a single object matched.
            let mut stmt = db.prepare(&format!(
                "WITH candidates AS (
SELECT *, CASE WHEN CAST(norad AS TEXT)=?2 OR intl=upper(?2) THEN 2
WHEN ?2<>'' AND instr(upper(name),upper(?2))>0 THEN 1 ELSE 0 END AS hit
FROM ({MEMBERS}) WHERE ?1='' OR substr(code,1,4)=?1)
SELECT code,min(launch),max(launch),coalesce(min(CASE WHEN hit=2 THEN name END),
min(CASE WHEN hit=1 THEN name END),min(CASE WHEN kind='PAY' THEN name END),min(name)),count(*),
sum(kind IS 'PAY'),sum(kind IS 'R/B'),sum(kind IS 'DEB') FROM candidates GROUP BY code
HAVING ?2='' OR code=?2 OR max(hit)>0
ORDER BY min(launch) DESC,code DESC LIMIT ?3 OFFSET ?4"
            ))?;
            for group in
                stmt.query_map(params![year, self.q, PAGE + 1, offset], LaunchGroup::read)?
            {
                n += 1;
                if n > PAGE {
                    break;
                }
                let g = group?;
                let date = if g.first == g.last {
                    g.first
                } else {
                    format!("{} → {}", g.first, g.last)
                };
                write!(out,r#"<a class="sky-item" href="/launches/{0}"><div class="sky-item-title"><strong>{0}</strong><small>{1}</small></div><bdi>{2} · {3} {4}</bdi><div class="sky-metrics">"#,esc(&g.code),esc(&g.example),esc(&date),self.t("entry.objects"),g.objects).unwrap();
                for (key, num) in [
                    ("launch.payload", g.payloads),
                    ("launch.rocket", g.rockets),
                    ("launch.debris", g.debris),
                ] {
                    write!(out, "<span>{}<bdi>{num}</bdi></span>", self.t(key)).unwrap()
                }
                out += "</div></a>";
            }
        }
        if n == 0 {
            out += &self.t("ops.empty")
        }
        out += r#"</div><nav class="sky-pages">"#;
        for (show, page, key) in [
            (self.page > 1, self.page - 1, "catalogue.prev"),
            (n > PAGE, self.page + 1, "catalogue.next"),
        ] {
            if show {
                let extra = if id.is_some() {
                    String::new()
                } else {
                    format!(
                        "&amp;year={}&amp;q={}#records",
                        self.year,
                        utf8_percent_encode(self.q, NON_ALPHANUMERIC)
                    )
                };
                write!(out, r#"<a href="?page={page}{extra}">{}</a>"#, self.t(key)).unwrap()
            }
        }
        Ok(out + "</nav></section>")
    }
}
