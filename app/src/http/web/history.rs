//! Shared SATCAT provenance, annual bars and history filters.
use super::*;
use rusqlite::OptionalExtension;
use std::fmt::Write;
pub(super) struct Timeline {
    pub(super) years: Vec<(i64, i64)>,
    pub(super) total: i64,
    pub(super) current: i64,
}
impl Timeline {
    pub(super) fn read(db: &Connection, source: &str, now: &str) -> Api<Self> {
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
    pub(super) fn draw(&self, out: &mut String, label: &str, selected: &str) {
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
    pub(super) fn satcat_stamp(&self, db: &Connection, out: &mut String) -> Api<()> {
        if db.table_exists(None, "public_sync")? {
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
        Ok(())
    }
    pub(super) fn history_filter(&self, out: &mut String) {
        let year = self.year;
        let path = esc(self.path);
        write!(out,r##"<form id="records" class="sky-switch" action="#records"><input type="hidden" name="year" value="{year}">"##).unwrap();
        if !year.is_empty() {
            write!(
                out,
                r##"<a href="{path}#records">{year} × · {}</a>"##,
                self.t("risk.dates")
            )
            .unwrap()
        }
        write!(out,r#"<input type="search" class="cs-trigger" name="q" aria-label="{0}" placeholder="{0}" value="{1}"><button class="cs-trigger">{2}</button></form><div class="sky-cards">"#,self.t("sky.find"),esc(self.q),self.t("nav.searchLabel")).unwrap();
    }
}
