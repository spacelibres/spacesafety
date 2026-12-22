//! Reported estimates only. A gap in a series never implies a zero.
use super::*;

struct Estimate {
    pc: Option<f64>,
    miss: Option<f64>,
    hours: Option<f64>,
}
impl Estimate {
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            pc: r
                .get::<_, Option<f64>>("pc")?
                .filter(|v| (0.0..=1.).contains(v)),
            miss: r
                .get::<_, Option<f64>>("min_range_km")?
                .filter(|v| v.is_finite() && *v >= 0.),
            hours: r.get("hours")?,
        })
    }
}
fn plot(
    points: &[Estimate],
    label: &str,
    axis: &str,
    value: fn(&Estimate) -> Option<f64>,
) -> String {
    let vals = points.iter().filter_map(value);
    let (lo, hi) = vals.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| {
        (l.min(v), h.max(v))
    });
    if lo > hi {
        return format!("<article><h3>{label}</h3>—</article>");
    }
    let first = points[0].hours.unwrap_or(0.);
    let last = points.last().unwrap().hours.unwrap_or(0.);
    let mut path = String::new();
    let mut dots = String::new();
    let mut join = false;
    for (i, p) in points.iter().enumerate() {
        let Some(v) = value(p) else {
            join = false;
            continue;
        };
        let u = if first > last {
            (first - p.hours.unwrap()) / (first - last)
        } else if points.len() > 1 {
            i as f64 / (points.len() - 1) as f64
        } else {
            0.5
        };
        let x = 5. + 590. * u;
        let y = if hi > lo {
            95. - 90. * ((v - lo) / (hi - lo))
        } else {
            50.
        };
        write!(path, "{}{x:.2} {y:.2}", if join { "L" } else { "M" }).unwrap();
        write!(
            dots,
            r#"<circle cx="{x:.2}" cy="{y:.2}" r="3"><title>{v}</title></circle>"#
        )
        .unwrap();
        join = true;
    }
    format!(
        r#"<article><h3>{label}</h3><div class="obs-plot" dir="ltr"><div><small>{hi:.3e}</small><small>{lo:.3e}</small></div>
<svg viewBox="0 0 600 100" preserveAspectRatio="none" role="img" aria-label="{label}">
<path d="M0 5H600M0 50H600M0 95H600" stroke="var(--line)" fill="none"/>
<path d="{path}" stroke="currentColor" vector-effect="non-scaling-stroke" stroke-width="1.6" fill="none"/><g fill="currentColor">{dots}</g></svg></div><small>{axis}</small></article>"#
    )
}
impl Page<'_> {
    pub(super) fn legend(&self) -> String {
        let t = thresholds();
        format!(
            "<p><small>Pc · {} ≥ <bdi>{:e}</bdi> · {} ≥ <bdi>{:e}</bdi></small></p>",
            self.t("risk.high"),
            t.high(),
            self.t("risk.medium"),
            t.medium()
        )
    }
    pub(super) fn band(&self, pc: Option<f64>) -> String {
        self.t(&format!("risk.{}", thresholds().classify(pc).key()))
    }
    fn cdm_trend(&self, mut points: Vec<Estimate>, total: i64) -> String {
        if points.is_empty() {
            return String::new();
        }
        let n = points.len();
        let axis = if points.iter().all(|e| e.hours.is_some()) {
            points.sort_by(|a, b| b.hours.partial_cmp(&a.hours).unwrap());
            format!(
                "{} · <bdi>{:.2} → {:.2} h</bdi>",
                self.t("risk.hours"),
                points[0].hours.unwrap(),
                points[n - 1].hours.unwrap()
            )
        } else {
            points.reverse();
            format!("{} · <bdi>1 → {n}</bdi>", self.t("risk.sequence"))
        };
        format!(
            r#"<section class="obs-section"><h2>{} · CDM <bdi>{n} / {total}</bdi></h2><div class="obs-grid">{}{}</div></section>"#,
            self.t("ops.history"),
            plot(&points, &self.t("ops.pc"), &axis, |e| e.pc),
            plot(
                &points,
                &format!("{} · km", self.t("risk.miss")),
                &axis,
                |e| e.miss
            )
        )
    }
    pub(super) fn operator_trend(&self, db: &Connection, owner: &str, id: &str) -> Api<String> {
        let mut stmt=db.prepare(&format!("SELECT probability_of_collision pc,miss_distance_km min_range_km,NULL hours,count(*) OVER() FROM cdms WHERE {VISIBLE} AND event_id=?2 AND is_hypothetical=0 ORDER BY seq DESC,id LIMIT 200"))?;
        let mut total = 0;
        let points = stmt
            .query_map([owner, id], |r| {
                total = r.get(3)?;
                Estimate::read(r)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(self.cdm_trend(points, total))
    }
    pub(super) fn public_card(&self, r: &rusqlite::Row<'_>, out: &mut String) -> Api<()> {
        let id: String = r.get("id")?;
        let text = |col: &str| -> rusqlite::Result<String> {
            Ok(esc(&r
                .get::<_, Option<String>>(col)?
                .unwrap_or_else(|| "—".into())))
        };
        let obj = |i| -> rusqlite::Result<(Option<i64>, String)> {
            let norad: Option<i64> = r.get(format!("sat{i}_norad").as_str())?;
            Ok((
                norad,
                format!(
                    "{} · {}",
                    text(&format!("sat{i}_name"))?,
                    norad.map_or_else(|| "—".into(), |v| v.to_string())
                ),
            ))
        };
        let mut pair = [obj(1)?, obj(2)?];
        pair.sort_by_key(|e| e.0);
        let pc = r
            .get::<_, Option<f64>>("pc")?
            .filter(|x| (0.0..=1.).contains(x));
        write!(out,r#"<a class="sky-item" href="/published/{}">{}<small>Space-Track · {} · CDM × {}</small><div class="sky-metrics">{}{}{}</div></a>"#,encode(&id),title(&format!("<bdi>{}</bdi> · <bdi>{}</bdi>",pair[0].1,pair[1].1),&id),text("created")?,r.get::<_,i64>("message_count")?,
field(&self.t("ops.pc"),&format!("{} · {}",quantity(pc,""),self.band(pc))),
field(&self.t("risk.miss"),&quantity(r.get("min_range_km")?,"km")),field("TCA",&text("tca")?)).unwrap();
        Ok(())
    }
    pub(super) fn published_detail(&self, db: &Connection, id: &str) -> Api<String> {
        if !db.table_exists(None, "space_track_cdm_public")? {
            return Err(missing());
        }
        let mut stmt=db.prepare(&format!("{} SELECT cdm_id AS id,created,tca,pc,min_range_km,message_count,sat1_norad,sat1_name,sat2_norad,sat2_name,(julianday(tca)-julianday(created))*24 hours
FROM ranked JOIN space_track_cdm_public USING(cdm_id) JOIN (SELECT lo,hi,cluster FROM ranked WHERE cdm_id=?1) x ON ranked.lo IS x.lo AND ranked.hi IS x.hi AND ranked.cluster=x.cluster ORDER BY rn LIMIT 200",conjunctions::PUBLIC_CLUSTERS))?;
        let mut rows = stmt.query([id])?;
        let mut points = Vec::new();
        let mut cards = String::new();
        let mut total = 0;
        while let Some(r) = rows.next()? {
            total = r.get("message_count")?;
            points.push(Estimate::read(r)?);
            self.public_card(r, &mut cards)?;
        }
        if points.is_empty() {
            return Err(missing());
        }
        Ok(format!(
            r#"{}<div class="sky-cards">{cards}</div>"#,
            self.cdm_trend(points, total)
        ))
    }
}
