use super::*;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
fn ordered(m: &Counts) -> Vec<(&String, &usize)> {
    let mut rows = m.iter().collect::<Vec<_>>();
    rows.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
    rows
}
pub(super) fn median(v: &mut [f64]) -> f64 {
    v.sort_unstable_by(f64::total_cmp);
    v[(v.len() - 1) / 2] * 0.5 + v[v.len() / 2] * 0.5
}
impl Page<'_> {
    fn label_for(&self, i: usize, v: &str) -> String {
        match (i, v) {
            (_, NA) => self.t("risk.unknown"),
            (1, "PAYLOAD") => self.t("launch.payload"),
            (1, "ROCKET BODY") => self.t("launch.rocket"),
            (1, "DEBRIS") => self.t("launch.debris"),
            _ => esc(v),
        }
    }
    fn destination(&self, path: &str, changes: &[(usize, &str)], live: bool, page: u32) -> String {
        let mut s = format!("{path}?page={page}");
        let mut append = |k: &str, v: &str| {
            if !v.is_empty() {
                write!(s, "&amp;{k}={}", utf8_percent_encode(v, NON_ALPHANUMERIC)).unwrap()
            }
        };
        append("q", self.q);
        if live {
            append("orbits", "1")
        }
        for (i, (key, _)) in DIMS.iter().enumerate() {
            let val = changes
                .iter()
                .find(|(j, _)| *j == i)
                .map_or(self.population.values[i], |(_, v)| *v);
            append(key, val)
        }
        s
    }
    fn browse_results(&self, out: &mut String, s: &Stats, live: &str) {
        let find = self.t("sky.find");
        write!(out,r#"<form class="sky-item"><div class="sky-cards"><label>{find}<input class="cs-trigger" type="search" maxlength="256" name="q" value="{}"></label>"#,esc(self.q)).unwrap();
        for (i, (k, key)) in DIMS.iter().enumerate() {
            let selected = self.population.values[i];
            let counts = &s.facets[i];
            if selected.is_empty() && counts.keys().all(|k| k == NA) {
                continue;
            }
            write!(
                out,
                r#"<label>{}<select class="cs-trigger" name="{k}"><option value="">{}</option>"#,
                self.t(key),
                self.t("pop.any")
            )
            .unwrap();
            let mut found = false;
            for (value, n) in ordered(counts).into_iter().take(400) {
                let active = selected == value;
                found |= active;
                write!(
                    out,
                    r#"<option value="{}" {}>{} · {n}</option>"#,
                    esc(value),
                    if active { "selected" } else { "" },
                    self.label_for(i, value)
                )
                .unwrap()
            }
            if !found && !selected.is_empty() {
                write!(
                    out,
                    r#"<option selected value="{}">{} · {}</option>"#,
                    esc(selected),
                    self.label_for(i, selected),
                    counts.get(selected).unwrap_or(&0)
                )
                .unwrap()
            }
            out.push_str("</select></label>")
        }
        write!(out,r#"</div><div class="sky-switch"><label><input type="checkbox" name="orbits" value="1" {}> {live}</label><button class="sky-go">{}</button><a href="/browse">{}</a></div></form>"#,if self.population.orbit{"checked"}else{""},self.t("nav.searchLabel"),self.t("fleet.reset")).unwrap();
        if s.rows.is_empty() {
            write!(out, "<p>{}</p>", self.t("catalogue.noMatch")).unwrap()
        }
        out.push_str(r#"<div class="sky-cards pop-results">"#);
        for hit in &s.rows {
            write!(out,r#"<a class="sky-item" href="/catalogue/{}"><div class="sky-item-title"><strong><bdi>{}</bdi></strong><small>NORAD {}</small></div><div class="sky-metrics">"#,hit.id,esc(&hit.name),hit.id).unwrap();
            for (i, v) in hit.fields.iter().enumerate() {
                if i < 2 || v != NA {
                    write!(
                        out,
                        "<span>{}<bdi>{}</bdi></span>",
                        self.t(DIMS[i].1),
                        self.label_for(i, v)
                    )
                    .unwrap()
                }
            }
            if let Some(m) = hit.mass {
                write!(out, "<span>{}<bdi>{m} kg</bdi></span>", self.t("obj.mass")).unwrap()
            }
            if hit.orbit {
                write!(out, "<b>{live}</b>").unwrap()
            }
            out.push_str("</div></a>")
        }
        out.push_str(r#"</div><nav class="sky-pages">"#);
        for (show, page, key) in [
            (self.page > 1, self.page - 1, "catalogue.prev"),
            (
                self.page as usize * LIMIT < s.total,
                self.page + 1,
                "catalogue.next",
            ),
        ] {
            if show {
                write!(
                    out,
                    r#"<a href="{}">{}</a>"#,
                    self.destination("/browse", &[], self.population.orbit, page),
                    self.t(key)
                )
                .unwrap()
            }
        }
        out.push_str("</nav>")
    }
    fn distributions(&self, out: &mut String, s: &mut Stats) {
        if s.total == 0 {
            write!(out, "<p>{}</p>", self.t("catalogue.noMatch")).unwrap();
            return;
        }
        out.push_str(r#"<div class="sky-cards">"#);
        for (i, m) in s.groups.iter().enumerate() {
            if i > 1 && m.keys().all(|k| k == NA) {
                continue;
            }
            write!(
                out,
                r#"<article class="sky-item"><h2>{}</h2>"#,
                self.t(DIMS[i].1)
            )
            .unwrap();
            for (key, n) in ordered(m).into_iter().take(12) {
                let pct = *n as f64 * 100. / s.total as f64;
                let share = if pct < 0.1 {
                    "&lt;0.1".to_owned()
                } else {
                    format!("{pct:.1}")
                };
                write!(out,r#"<a href="{}"><span>{}<bdi>{n} · {share}%</bdi></span><progress aria-hidden="true" value="{n}" max="{}">{n}</progress></a>"#,self.destination("/browse",&[(i,key)],self.population.orbit,1),self.label_for(i,key),s.total).unwrap()
            }
            out.push_str("</article>")
        }
        out.push_str("</div>");
        for (i, cells) in s.cross.iter().enumerate() {
            let dim = i + 1;
            if cells.keys().all(|k| k == NA) {
                continue;
            }
            write!(out,r#"<div class="pop-table" tabindex="0"><table><caption>{} × {}</caption><thead><tr><th>{}</th>"#,self.t(DIMS[dim].1),self.t("cat.orbit"),self.t(DIMS[dim].1)).unwrap();
            for k in s.groups[0].keys() {
                write!(out, "<th>{}</th>", self.label_for(0, k)).unwrap()
            }
            out.push_str("</tr></thead><tbody>");
            for (key, _) in ordered(&s.groups[dim]).into_iter().take(12) {
                write!(out, "<tr><th>{}</th>", self.label_for(dim, key)).unwrap();
                for band in s.groups[0].keys() {
                    if let Some(n) = cells[key].get(band) {
                        write!(
                            out,
                            r#"<td><a href="{}">{n}</a></td>"#,
                            self.destination(
                                "/browse",
                                &[(dim, key), (0, band)],
                                self.population.orbit,
                                1
                            )
                        )
                        .unwrap()
                    } else {
                        out.push_str("<td>0</td>")
                    }
                }
                out.push_str("</tr>")
            }
            out.push_str("</tbody></table></div>")
        }
        if !s.mass.is_empty() {
            write!(out,r#"<div class="pop-table"><table><caption>{} · kg</caption><tr><th>{}</th><th>n</th><th>{}</th><th>Σ</th></tr>"#,self.t("obj.mass"),self.t("cat.orbit"),self.t("pop.median")).unwrap();
            for (key, v) in &mut s.mass {
                write!(
                    out,
                    "<tr><th>{}</th><td>{}</td><td>{:.2}</td><td>{:.2}</td></tr>",
                    self.label_for(0, key),
                    v.len(),
                    median(v),
                    v.iter().sum::<f64>()
                )
                .unwrap()
            }
            out.push_str("</table></div>")
        }
    }
    pub(in crate::http::web) fn population_page(
        &self,
        db: &Connection,
        wide: Option<&Connection>,
        protected: bool,
    ) -> Api<String> {
        let mut s = self.collect_population(db, wide, protected)?;
        let stats = self.path == "/statistics";
        let live = self.t(if wide.is_some() {
            "pop.noDecay"
        } else {
            "launch.orbital"
        });
        let current = self.population.orbit;
        let mut out = format!(
            r#"<section class="sky-wrap sky-pop"><div class="sky-toolbar"><h1>{}</h1><nav class="sky-switch"><a href="{}">{}</a><a href="{}">{}</a></nav></div>"#,
            self.t(if stats { "pop.stats" } else { "pop.browse" }),
            self.destination(
                if stats { "/browse" } else { "/statistics" },
                &[],
                current,
                1
            ),
            self.t(if stats { "pop.browse" } else { "pop.stats" }),
            self.path,
            self.t("fleet.reset")
        );
        write!(
            out,
            "<p>{}</p>",
            self.t(if wide.is_some() {
                "pop.wide"
            } else {
                "pop.note"
            })
        )
        .unwrap();
        out.push_str(r#"<nav class="sky-switch">"#);
        if protected && !stats {
            write!(
                out,
                r#"<a href="/browse?evidence=1&amp;q={}">{}</a>"#,
                utf8_percent_encode(self.q, NON_ALPHANUMERIC),
                self.t("cat.union")
            )
            .unwrap();
        }
        if !self.q.is_empty() {
            write!(out, "<b>{}</b>", esc(self.q)).unwrap()
        }
        for (i, v) in self
            .population
            .values
            .iter()
            .enumerate()
            .filter(|(_, v)| !v.is_empty())
        {
            write!(
                out,
                r#"<a href="{}">{} · {} ×</a>"#,
                self.destination(self.path, &[(i, "")], current, 1),
                self.t(DIMS[i].1),
                self.label_for(i, v)
            )
            .unwrap()
        }
        if current {
            write!(
                out,
                r#"<a href="{}">{live} ×</a>"#,
                self.destination(self.path, &[], false, 1)
            )
            .unwrap()
        }
        out.push_str(r#"</nav><div class="sky-summary pop-counts">"#);
        if !current {
            write!(
                out,
                r#"<a href="{}">{}<strong>{}</strong></a>"#,
                self.destination("/browse", &[], false, 1),
                self.t("sky.all"),
                s.total
            )
            .unwrap();
        }
        let regime = self.population.values[0];
        let live_title = if regime.is_empty() {
            live.clone()
        } else {
            format!("{} · {live}", self.label_for(0, regime))
        };
        write!(
            out,
            r#"<a href="{}">{live_title}<strong>{}</strong></a>"#,
            self.destination("/browse", &[], true, 1),
            s.orbit
        )
        .unwrap();
        if regime.is_empty() {
            write!(
                out,
                r#"<a href="{}">LEO · {live}<strong>{}</strong></a>"#,
                self.destination("/browse", &[(0, "LEO")], true, 1),
                s.leo
            )
            .unwrap()
        }
        out.push_str("</div>");
        if stats {
            self.distributions(&mut out, &mut s)
        } else {
            self.browse_results(&mut out, &s, &live)
        }
        Ok(out + "</section>")
    }
}
