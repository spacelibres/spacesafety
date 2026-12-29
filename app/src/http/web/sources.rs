//! Render one catalogue snapshot. The caller selects anonymous or authorized data.
use super::*;
use catalogue::{Comparison, Detail, present};
use std::fmt::Write;
mod evidence;
mod search;
#[cfg(test)]
mod tests;

pub(super) fn id(path: &str) -> Option<i64> {
    let n = path.strip_prefix("/catalogue/")?;
    n.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| n.parse().ok())
        .flatten()
        .filter(|x| *x > 0)
}
fn source(key: &str) -> &'static str {
    match key {
        "satcat" => "CelesTrak SATCAT",
        "gp" => "CelesTrak GP",
        "manifest" => "Starlink",
        "spacetrack" | "space-track" => "Space-Track",
        "stgp" => "Space-Track GP",
        "discos" => "ESA DISCOS",
        "spacebook" => "Spacebook",
        "keeptrack" => "KeepTrack",
        "sbsup" => "SB SUP",
        _ => "—",
    }
}
fn display(v: &Value) -> String {
    if !present(v) {
        return "—".into();
    }
    match v {
        Value::String(s) => esc(s),
        _ => esc(&v.to_string()),
    }
}

type Labels = &'static [(&'static str, &'static str, &'static str)];
const SECTIONS: &[(&str, Labels)] = &[
    (
        "cat.identity",
        &[
            ("name", "fleet.name", ""),
            ("cospar_id", "COSPAR", ""),
            ("object_class", "obj.class", ""),
            ("country", "launch.country", ""),
            ("launch_site", "cat.site", ""),
            ("launch_date", "sky.launched", ""),
            ("decay_date", "sky.reentered", ""),
            ("rcs_size", "RCS", ""),
        ],
    ),
    (
        "cat.orbit",
        &[
            ("inclination_deg", "sky.incl", "°"),
            ("period_min", "cat.period", "min"),
            ("apogee_km", "cat.apo", "km"),
            ("perigee_km", "cat.peri", "km"),
            ("orbit_type", "cat.type", ""),
        ],
    ),
    (
        "cat.physical",
        &[
            ("mass_kg", "obj.mass", "kg"),
            ("dry_mass_kg", "cat.dry", "kg"),
            ("hard_body_radius_m", "fleet.radius", "m"),
            ("cross_section_avg_m2", "obj.area", "m²"),
            ("cross_section_max_m2", "cat.max", "m²"),
            ("cross_section_min_m2", "cat.min", "m²"),
            ("span_m", "cat.span", "m"),
            ("diameter_m", "cat.diameter", "m"),
            ("length_m", "cat.length", "m"),
            ("ballistic_coefficient", "cat.ballistic", ""),
            ("shape", "cat.shape", ""),
            ("manufacturer", "obj.maker", ""),
            ("bus", "cat.bus", ""),
        ],
    ),
];
impl Page<'_> {
    fn source_label(&self, label: &str) -> String {
        if label.contains('.') {
            self.t(label)
        } else {
            label.to_owned()
        }
    }
    fn source_card(&self, out: &mut String, f: &Comparison, label: &str, unit: &str) {
        let title = self.source_label(label);
        write!(out,r#"<article class="sky-item"><div class="sky-item-title"><strong>{title} {unit}</strong>"#).unwrap();
        if f.disagrees {
            write!(out, "<small>≠ {}</small>", self.t("cat.diff")).unwrap()
        }
        out.push_str("</div><div class=\"sky-metrics\">");
        for (key, v) in &f.values {
            write!(
                out,
                "<span><bdi>{}</bdi><bdi>{}</bdi></span>",
                source(key),
                display(v)
            )
            .unwrap()
        }
        if let Some(choice) = &f.chosen {
            write!(
                out,
                "<span>{}<bdi>{}</bdi></span>",
                self.t("cat.pref"),
                source(choice)
            )
            .unwrap()
        }
        write!(out,r#"</div><div class="sky-item-link"><div>{} · <bdi>{}</bdi><br><bdi>{}</bdi></div></div></article>"#,
            self.t("cat.used"),f.effective_source.map_or("—",source),display(&f.value)).unwrap()
    }

    pub(super) fn sources(&self, db: &Connection, mut d: Detail, protected: bool) -> Api<String> {
        let n = d.norad_id;
        // Only show feeds that contributed to this object. Preserve explicit
        // preferences even when their source has lost all values.
        let active = d
            .fields
            .values()
            .flat_map(|f| {
                f.values
                    .iter()
                    .filter_map(|(&k, v)| present(v).then_some(k))
            })
            .collect::<std::collections::BTreeSet<_>>();
        for field in d.fields.values_mut() {
            field.values.retain(|k, _| active.contains(k));
        }
        d.received_ms.retain(|k, _| active.contains(k));
        let back = if protected {
            format!(
                r#"<a href="/objects?norad={n}">← {}</a>"#,
                self.t("obj.title")
            )
        } else {
            format!(
                r#"<a href="/catalogue?q={n}">← {}</a>"#,
                self.t("sky.satellites")
            )
        };
        let mut out = format!(
            r#"<section class="sky-wrap sky-sources"><div class="sky-toolbar">{back}<small>NORAD {n}</small></div><h1><bdi>{}</bdi></h1><p>{}</p>"#,
            if present(&d.fields["name"].value) {
                display(&d.fields["name"].value)
            } else {
                format!("NORAD {n}")
            },
            self.t("cat.note")
        );
        if !protected {
            out += &self.target_shield(Some(n));
        }
        if protected && n <= 999999999 {
            write!(
                out,
                r#"<nav class="sky-switch"><a href="/catalogue/{n}?evidence=1">{} →</a></nav>"#,
                self.t("cat.evidence")
            )
            .unwrap();
        }
        let available = d
            .fields
            .values()
            .filter(|f| f.effective_source.is_some())
            .count();
        let diff = SECTIONS
            .iter()
            .flat_map(|(_, labels)| labels.iter())
            .filter(|(k, _, _)| d.fields[k].disagrees)
            .map(|(_, label, _)| self.source_label(label))
            .collect::<Vec<_>>();
        write!(out,r#"<div class="sky-toolbar"><h2>{} · {available} / {}</h2><strong>{} · {} <bdi>{}</bdi></strong></div>"#,self.t("cat.sources"),d.fields.len(),self.t("cat.diff"),diff.len(),diff.join(" / ")).unwrap();
        if present(&d.site_name) {
            write!(
                out,
                "<p>Space-Track · {} · <bdi>{}</bdi></p>",
                self.t("cat.site"),
                display(&d.site_name)
            )
            .unwrap();
        }
        if !d.received_ms.is_empty() || present(&d.gp_epoch) {
            write!(
                out,
                r#"<details class="sky-item"><summary>{} · UTC</summary><div class="sky-metrics">"#,
                self.t("sky.sync")
            )
            .unwrap();
            if present(&d.gp_epoch) {
                write!(
                    out,
                    "<span>CelesTrak GP · {}<bdi>{}</bdi></span>",
                    self.t("cat.epoch"),
                    display(&d.gp_epoch)
                )
                .unwrap()
            }
            if present(&d.space_track_epoch) {
                write!(
                    out,
                    "<span>Space-Track GP · {}<bdi>{}</bdi></span>",
                    self.t("cat.epoch"),
                    display(&d.space_track_epoch)
                )
                .unwrap();
            }
            for (k, stamp) in &d.received_ms {
                let at = stamp
                    .and_then(|ms| crate::store::utc(db, ms).ok())
                    .unwrap_or_else(|| "—".into());
                write!(out, "<span><bdi>{}</bdi><bdi>{at}</bdi></span>", source(k)).unwrap()
            }
            out.push_str("</div></details>")
        }
        for &(section, labels) in SECTIONS {
            let mut rows = labels
                .iter()
                .map(|&(k, label, unit)| (&d.fields[k], label, unit))
                .collect::<Vec<_>>();
            rows.sort_by_key(|(f, _, _)| (!f.disagrees, f.effective_source.is_none()));
            let used = rows
                .iter()
                .filter(|(f, _, _)| f.effective_source.is_some())
                .count();
            write!(out,r#"<details {}><summary><strong>{} · {used} / {}</strong></summary><div class="sky-cards">"#,if used>0{"open"}else{""},self.t(section),rows.len()).unwrap();
            for (f, label, unit) in rows {
                self.source_card(&mut out, f, label, unit)
            }
            out.push_str("</div></details>")
        }
        out.push_str("</section>");
        Ok(out)
    }
}
