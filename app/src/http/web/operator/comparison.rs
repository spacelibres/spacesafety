//! Owner-only comparison of definitive uploads in one SQLite read snapshot.
use super::*;
use spacesafety::{
    Sample,
    accuracy::{Comparison, QuantilePoint, Unavailable},
};
const MINUTES: [i64; 6] = [1, 60, 180, 360, 720, 1440];
const SCOPE: &str = "FROM trajectories WHERE operator_id=?1 AND object_id=?2 AND upload_type='definitive' AND state_source='operator_ephemeris'";
const FIELDS: &str = "SELECT id,seq,uploaded_at,file_format";

#[derive(Default)]
pub(in crate::http::web) struct Options<'a> {
    reference: Option<&'a str>,
    minutes: i64,
    exact: bool,
}
impl<'a> Options<'a> {
    pub(in crate::http::web) fn parse(path: &str, args: &'a Words) -> Api<Self> {
        if !path.starts_with("/objects/")
            || args.get("section").map(String::as_str) != Some("compare")
        {
            return Ok(Self::default());
        }
        let reference = args.get("reference").map(String::as_str);
        if reference
            .is_some_and(|id| id.is_empty() || id.len() > 256 || id.chars().any(char::is_control))
        {
            return Err(Failure::bad("invalid reference"));
        }
        let minutes = args
            .get("minutes")
            .map_or(Some(180), |s| s.parse().ok())
            .filter(|n| MINUTES.contains(n))
            .ok_or_else(|| Failure::bad("invalid horizon"))?;
        let exact = match args.get("exact").map(String::as_str) {
            None | Some("0") => false,
            Some("1") => true,
            _ => return Err(Failure::bad("invalid interpolation mode")),
        };
        Ok(Self {
            reference,
            minutes,
            exact,
        })
    }
    pub(in crate::http::web) fn hidden(&self) -> String {
        if self.minutes == 0 {
            return String::new();
        }
        let mut out = format!(
            r#"<input type="hidden" name="minutes" value="{}"><input type="hidden" name="exact" value="{}">"#,
            self.minutes,
            u8::from(self.exact)
        );
        if let Some(id) = self.reference {
            write!(
                out,
                r#"<input type="hidden" name="reference" value="{}">"#,
                esc(id)
            )
            .unwrap()
        }
        out
    }
}
struct Upload {
    id: String,
    seq: i64,
    time: String,
    format: String,
}
impl Upload {
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            seq: r.get(1)?,
            time: r.get(2)?,
            format: r.get(3)?,
        })
    }
    fn link(&self) -> String {
        format!(
            r#"<a href="/trajectories/{}"><bdi>{} · {} · {}</bdi></a>"#,
            encode(&self.id),
            esc(&self.time),
            esc(&self.format.to_ascii_uppercase()),
            esc(&self.id)
        )
    }
}
// Keep the original horizon origin plus both neighbours. Never turn an
// out-of-window request into a valid interpolation by trimming the arc.
fn support(points: &[Sample], horizon: i64) -> Vec<Sample> {
    let target = points[0].epoch_ms + horizon;
    let right = points
        .partition_point(|p| p.epoch_ms < target)
        .clamp(1, points.len() - 1);
    let mut kept = vec![points[0]];
    if right > 1 {
        kept.push(points[right - 1])
    }
    kept.push(points[right]);
    kept
}
fn number(x: Option<f64>) -> String {
    x.map_or_else(
        || "—".into(),
        |n| {
            if n == 0. {
                "0".into()
            } else if (0.001..1e6).contains(&n.abs()) {
                format!("{n:.3}")
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .into()
            } else {
                format!("{n:.3e}")
            }
        },
    )
}
fn cdf(points: &[QuantilePoint], label: &str) -> String {
    if points.is_empty() {
        return String::new();
    }
    let lo = points[0].value;
    let hi = points[points.len() - 1].value;
    let mut path = String::from("M0 96");
    for p in points {
        let x = if hi > lo {
            4. + 292. * (p.value - lo) / (hi - lo)
        } else {
            150.
        };
        write!(path, "H{x:.2}V{:.2}", 96. - 92. * p.cumulative_probability).unwrap()
    }
    format!(
        r#"<div dir="ltr"><small>{label} · 0 → 100%</small><svg width="100%" viewBox="0 0 300 100" role="img" aria-label="{label}"><path d="{path}H300" fill="none" stroke="currentColor" stroke-width="2"/></svg><small>{} → {}</small></div>"#,
        number(Some(lo)),
        number(Some(hi))
    )
}
impl Page<'_> {
    pub(super) fn compare_history(
        &self,
        db: &Connection,
        owner: &str,
        object: &str,
        out: &mut String,
    ) -> Api<()> {
        let opts = &self.comparison;
        let base = db
            .query_row(
                &format!("{FIELDS} {SCOPE} AND (?3 IS NULL OR id=?3) ORDER BY seq DESC,id LIMIT 1"),
                params![owner, object, opts.reference],
                Upload::read,
            )
            .optional()?;
        write!(
            out,
            "<h2>{}</h2><p>{}</p>",
            self.t("cmp.title"),
            self.t("cmp.note")
        )
        .unwrap();
        let Some(base) = base else {
            if opts.reference.is_some() {
                return Err(missing());
            }
            *out += &self.t("cmp.need");
            return Ok(());
        };
        write!(out,r#"<p>{} · {}</p><form class="sky-switch"><input type="hidden" name="section" value="compare"><input type="hidden" name="reference" value="{}"><label>{} <select class="cs-trigger" name="minutes">"#,self.t("cmp.ref"),base.link(),esc(&base.id),self.t("cmp.horizon")).unwrap();
        for m in MINUTES {
            let label = if m < 60 {
                format!("{m} min")
            } else {
                format!("{} h", m / 60)
            };
            write!(
                out,
                r#"<option value="{m}" {}>{label}</option>"#,
                if m == opts.minutes { "selected" } else { "" }
            )
            .unwrap()
        }
        write!(out,r#"</select></label><label><input type="checkbox" name="exact" value="1" {}>{}</label><button class="cs-trigger">{}</button></form>"#,if opts.exact{"checked"}else{""},self.t("cmp.exact"),self.t("palette.apply")).unwrap();
        let mut stmt = db.prepare(&format!(
            "{FIELDS} {SCOPE} AND seq<?3 ORDER BY seq DESC,id LIMIT 8"
        ))?;
        let older = stmt
            .query_map(params![owner, object, base.seq], Upload::read)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if older.is_empty() {
            *out += &format!("<p>{}</p>", self.t("cmp.need"));
            return Ok(());
        }
        let Ok(reference) = crate::feeds::owned_samples(db, &base.id, owner) else {
            write!(
                out,
                "<p>{} · {}</p>",
                self.t("cmp.ref"),
                self.t("sky.unavailable")
            )
            .unwrap();
            return Ok(());
        };
        let settings = Comparison {
            horizon_ms: opts.minutes * 60_000,
            max_gap_ms: if opts.exact { 0 } else { 60_000 },
        };
        let mut arcs = Vec::new();
        let mut indices = Vec::new();
        for item in &older {
            indices.push(
                crate::feeds::owned_samples(db, &item.id, owner)
                    .ok()
                    .map(|points| {
                        arcs.push(support(&points, settings.horizon_ms));
                        arcs.len() - 1
                    }),
            )
        }
        let Ok(report) = settings.evaluate(&reference, arcs.iter().map(Vec::as_slice)) else {
            *out += &self.t("sky.unavailable");
            return Ok(());
        };
        write!(
            out,
            r#"<h3>{} · {} / {}</h3>"#,
            self.t("cmp.count"),
            report.compared,
            older.len()
        )
        .unwrap();
        let axes = ["R", "T", "N"];
        if let Some(summary) = report.rtn {
            *out += r#"<div class="sky-cards">"#;
            for (axis, s) in axes.into_iter().zip(summary) {
                write!(out,r#"<article class="sky-item"><h3>{axis} · RMS <bdi>{} m</bdi></h3><div class="sky-metrics">{}{}{}{}{}</div>{}{}</article>"#,number(Some(s.rms_m)),
                    field(&self.t("cmp.mean"),&format!("{} m",number(Some(s.mean_m)))),
                    field("SD (m)",&number(Some(s.population_std_m))),
                    field("n (σ)",&s.sigma_count.to_string()),
                    field("μ (|Δ|/σ)",&number(s.mean_absolute_z)),
                    field("|Δ| > 3σ",&s.fraction_outside_3_sigma.map_or_else(||"—".into(),|v|format!("{:.1}%",100.*v))),
                    cdf(&s.error_cdf,"CDF · Δ (m)"),cdf(&s.absolute_z_cdf,"CDF · |Δ|/σ")).unwrap()
            }
            *out += "</div>";
        }
        *out += r#"<div class="sky-cards">"#;
        for (item, index) in older.iter().zip(indices) {
            write!(out, r#"<article class="sky-item">{}"#, item.link()).unwrap();
            if let Some(e) =
                index.and_then(|i| report.evaluations.iter().find(|e| e.prediction_index == i))
            {
                let epoch = store::utc(db, e.target_ms).map_err(|_| Failure::internal())?;
                write!(out, "<small><bdi>{}</bdi></small>", esc(&epoch)).unwrap();
                match e.difference {
                    Err(reason) => {
                        let side = self.t(match reason {
                            Unavailable::ReferenceWindow | Unavailable::ReferenceGap => "cmp.ref",
                            _ => "cmp.pred",
                        });
                        let why = self.t(match reason {
                            Unavailable::PredictionWindow | Unavailable::ReferenceWindow => {
                                "cmp.window"
                            }
                            _ => "cmp.gap",
                        });
                        write!(out, "<p>{side} · {why}</p>").unwrap()
                    }
                    Ok(d) => {
                        for (used, key) in [
                            (d.prediction_interpolated, "cmp.pred"),
                            (d.reference_interpolated, "cmp.ref"),
                        ] {
                            if used {
                                write!(
                                    out,
                                    "<small>{} · {}</small>",
                                    self.t(key),
                                    self.t("cmp.interp")
                                )
                                .unwrap()
                            }
                        }
                        *out += r#"<div class="sky-metrics">"#;
                        for (i, axis) in axes.iter().enumerate() {
                            *out += &field(
                                &format!("{axis} · Δ / σ (m)"),
                                &format!(
                                    "{} / {}",
                                    number(Some(d.error_m[i])),
                                    number(d.sigma_m.map(|s| s[i]))
                                ),
                            )
                        }
                        *out += "</div>"
                    }
                }
            } else {
                *out += &self.t("sky.unavailable")
            }
            *out += "</article>";
        }
        *out += "</div>";
        Ok(())
    }
}
#[cfg(test)]
mod tests;
