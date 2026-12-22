//! Certificate workspace only. Never derive vehicle success counts from SATCAT.
use super::*;
use rusqlite::types::ValueRef;

struct Report<'a> {
    heading: String,
    columns: &'a [&'a str],
    query: &'a str,
}
impl Report<'_> {
    fn render(&self, db: &Connection, page: &Page<'_>, out: &mut String) -> Api<()> {
        let mut stmt = db.prepare(self.query)?;
        let mut rows = stmt.query([])?;
        write!(out, "<h3>{}</h3>", self.heading).unwrap();
        let Some(first) = rows.next()? else {
            write!(out, "<p>{}</p>", page.t("ops.empty")).unwrap();
            return Ok(());
        };
        write!(out,r#"<div class="env-scroll" tabindex="0" role="region" aria-label="{}"><table><thead><tr>"#,self.heading).unwrap();
        for key in self.columns {
            let label = match *key {
                "UTC" | "ID" | "km" => key.to_string(),
                _ => page.t(key),
            };
            write!(out, r#"<th scope="col">{label}</th>"#).unwrap();
        }
        out.push_str("</tr></thead><tbody>");
        let mut render = |row: &rusqlite::Row<'_>| -> rusqlite::Result<()> {
            out.push_str("<tr>");
            for i in 0..self.columns.len() {
                let value = match row.get_ref(i)? {
                    ValueRef::Text(bytes) if !bytes.is_empty() => {
                        esc(&String::from_utf8_lossy(bytes)
                            .chars()
                            .take(240)
                            .collect::<String>())
                    }
                    ValueRef::Integer(v) => v.to_string(),
                    ValueRef::Real(v) if v.is_finite() => v.to_string(),
                    _ => "—".into(),
                };
                write!(out, "<td><bdi>{value}</bdi></td>").unwrap()
            }
            out.push_str("</tr>");
            Ok(())
        };
        render(first)?;
        while let Some(row) = rows.next()? {
            render(row)?
        }
        out.push_str("</tbody></table></div>");
        Ok(())
    }
}

impl Page<'_> {
    pub(in crate::http::web) fn launch_feeds(&self, db: &Connection) -> Api<String> {
        let mut out = format!(
            r#"<section class="sky-wrap env-wrap launch-wrap"><h1>{} · {}</h1>"#,
            self.t("launch.title"),
            self.t("launch.fragments")
        );
        for (table, provider, key) in [
            ("keeptrack_upcoming_launch", "KeepTrack", "launch.net"),
            ("keeptrack_launch_stat", "KeepTrack", "entry.years"),
            ("space_track_boxscore", "Space-Track", "launch.country"),
            ("discos_fragmentation", "ESA DISCOS", "launch.fragments"),
        ] {
            write!(out,r#"<section class="obs-section"><div class="sky-line"><h2>{}</h2><small>{provider}</small></div>"#,self.t(key)).unwrap();
            if !db.table_exists(None, table)? {
                out += &self.t("sky.unavailable");
                out += "</section>";
                continue;
            }
            match table {
                "keeptrack_upcoming_launch" => {
                    let now: String =
                        db.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |r| {
                            r.get(0)
                        })?;
                    let future = format!("julianday(net)>=julianday('{now}')");
                    let count: i64 = db.query_row(
                        &format!("SELECT count(*) FROM keeptrack_upcoming_launch WHERE {future}"),
                        [],
                        |r| r.get(0),
                    )?;
                    Report{heading:format!("NET · {} {count}",self.t("sky.next")),columns:&["UTC","launch.title","launch.vehicle","launch.pad","launch.status"],query:&format!("SELECT net,name,vehicle,pad,status FROM keeptrack_upcoming_launch WHERE {future} ORDER BY julianday(net),id LIMIT 50")}.render(db,self,&mut out)?;
                    Report{heading:self.t("launch.tbd"),columns:&["launch.title","launch.vehicle","launch.pad","launch.status"],query:"SELECT name,vehicle,pad,status FROM keeptrack_upcoming_launch WHERE julianday(net) IS NULL ORDER BY name,id LIMIT 50"}.render(db,self,&mut out)?;
                }
                "keeptrack_launch_stat" => {
                    let mut stmt=db.prepare("SELECT key1,launches FROM keeptrack_launch_stat WHERE kind='year' AND key1 GLOB '[0-9][0-9][0-9][0-9]' ORDER BY key1 DESC LIMIT 30")?;
                    let data = stmt
                        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    let peak = data.iter().map(|v| v.1).max().unwrap_or(0).max(1);
                    if !data.is_empty() {
                        out += r#"<div class="entry-graph"><div class="entry-years">"#;
                        for (year, n) in &data {
                            write!(out,r#"<span><time>{year}</time><svg aria-hidden="true" viewBox="0 0 {peak} 10" preserveAspectRatio="none"><rect width="{n}" height="10" fill="currentColor"/></svg><bdi>{n}</bdi></span>"#).unwrap()
                        }
                        out += "</div></div>";
                    }
                    Report{heading:self.t("launch.title"),columns:&["UTC","launch.title","launch.success","launch.fail"],query:"SELECT key1,launches,successes,failures FROM keeptrack_launch_stat WHERE kind='year' AND key1 GLOB '[0-9][0-9][0-9][0-9]' ORDER BY key1 DESC LIMIT 30"}.render(db,self,&mut out)?;
                    Report{heading:self.t("launch.vehicle"),columns:&["UTC","launch.vehicle","launch.title","launch.success","launch.fail"],query:"SELECT key1,key2,launches,successes,failures FROM keeptrack_launch_stat WHERE kind='vehicle' AND key2 IS NOT NULL ORDER BY launches DESC,key1 DESC,key2 LIMIT 12"}.render(db,self,&mut out)?;
                }
                "space_track_boxscore" => {
                    let columns = &[
                        "launch.country",
                        "launch.orbital",
                        "sky.reentered",
                        "launch.total",
                    ];
                    for (key, filter) in [
                        ("launch.total", "country='ALL' LIMIT 1"),
                        (
                            "launch.orbital",
                            "country<>'ALL' ORDER BY orbital_total DESC,country LIMIT 30",
                        ),
                    ] {
                        Report{heading:self.t(key),columns,query:&format!("SELECT country,orbital_total,decayed_total,country_total FROM space_track_boxscore WHERE {filter}")}.render(db,self,&mut out)?;
                    }
                }
                _ => {
                    let (total,positions):(i64,i64)=db.query_row("SELECT count(*),count(*) FILTER (WHERE altitude_km BETWEEN 0 AND 1.7976931348623157e308 AND latitude_deg BETWEEN -90 AND 90 AND longitude_deg BETWEEN -180 AND 180) FROM discos_fragmentation",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
                    write!(out,r#"<div class="entry-head"><span>{}<strong>{total}</strong></span><span>{}<strong>{positions}</strong></span></div>"#,self.t("launch.total"),self.t("launch.positions")).unwrap();
                    Report{heading:self.t("launch.fragments"),columns:&["ops.type","launch.total"],query:"SELECT event_type,count(*) FROM discos_fragmentation GROUP BY event_type ORDER BY count(*) DESC,event_type LIMIT 12"}.render(db,self,&mut out)?;
                    Report{heading:self.t("ops.history"),columns:&["UTC","ID","ops.type","launch.height","entry.location","launch.description"],query:"SELECT epoch,discos_id,event_type,CASE WHEN altitude_km IS NOT NULL THEN altitude_km||' km' END,coalesce(latitude_deg||'°','—')||' / '||coalesce(longitude_deg||'°','—'),CASE WHEN length(comment)>120 THEN substr(comment,1,120)||'…' ELSE comment END FROM discos_fragmentation ORDER BY epoch DESC,discos_id LIMIT 50"}.render(db,self,&mut out)?;
                }
            }
            out += "</section>"
        }
        Ok(out + "</section>")
    }
}
