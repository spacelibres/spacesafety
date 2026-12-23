use super::*;
use crate::catalogue_object::search::{LIMIT, search};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

impl Page<'_> {
    pub(in crate::http::web) fn catalogue_search(&self, db: &Connection) -> Api<String> {
        let wide = catalogue::authorized_preferences()?;
        let (total, items) =
            search(db, wide.as_ref(), self.q, self.page).map_err(|_| Failure::internal())?;
        let mut out = format!(
            r#"<section class="sky-wrap sky-sources"><nav class="sky-switch"><a href="/browse">← {}</a></nav><h1>{} · {total}</h1><form class="sky-toolbar" action="/browse"><input type="hidden" name="evidence" value="1"><label>{} · NORAD / COSPAR <input type="search" name="q" value="{}"></label><button class="sky-go">{}</button></form><p>{}</p><div class="sky-cards">"#,
            self.t("pop.browse"),
            self.t("cat.union"),
            self.t("sky.find"),
            esc(self.q),
            self.t("nav.searchLabel"),
            self.t("cat.note")
        );
        if items.is_empty() {
            write!(out, "<p>{}</p>", self.t("ops.empty")).unwrap();
        }
        for data in items {
            let id = data["norad_id"].as_u64().ok_or_else(Failure::internal)?;
            let value = |k: &str| esc(data["fields"][k]["value"].as_str().unwrap_or("—"));
            write!(out,r#"<article class="sky-item"><div class="sky-item-title"><strong><bdi>{}</bdi></strong></div><p><bdi>NORAD {id} · {}</bdi></p>"#,value("name"),value("cospar_id")).unwrap();
            for key in ["space-track", "spacebook", "discos", "keeptrack"] {
                let label = match data["enrichment"]["providers"][key]["state"].as_str() {
                    Some("present") => "cat.native",
                    Some("quarantined") => "cat.isolated",
                    _ => "cat.absent",
                };
                write!(
                    out,
                    "<small><bdi>{}</bdi> · {}</small>",
                    source(key),
                    self.t(label)
                )
                .unwrap();
                let name = &data["fields"]["name"];
                if label == "cat.isolated"
                    && name["value"].is_null()
                    && let Some(entries) = name["evidence"].as_array()
                {
                    for entry in entries.iter().filter(|e| e["provider"] == key) {
                        if let Some(raw) = entry["value"].as_str() {
                            write!(
                                out,
                                "<small><bdi>{}</bdi> · {} · <bdi>{}</bdi></small>",
                                source(key),
                                self.t("cat.excluded"),
                                esc(raw)
                            )
                            .unwrap();
                        }
                    }
                }
            }
            write!(
                out,
                r#"<a href="/catalogue/{id}?evidence=1">{}</a></article>"#,
                self.t("cat.evidence")
            )
            .unwrap();
        }
        out.push_str(r#"</div><nav class="sky-pages">"#);
        for (show, page, label) in [
            (self.page > 1, self.page - 1, "catalogue.prev"),
            (
                self.page as usize * LIMIT < total,
                self.page + 1,
                "catalogue.next",
            ),
        ] {
            if show {
                write!(
                    out,
                    r#"<a href="/browse?evidence=1&amp;page={page}&amp;q={}">{}</a>"#,
                    utf8_percent_encode(self.q, NON_ALPHANUMERIC),
                    self.t(label)
                )
                .unwrap();
            }
        }
        out.push_str("</nav></section>");
        Ok(out)
    }
}
