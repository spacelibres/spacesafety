//! The anonymous preview exposes only files registered to the NASA source.
use super::*;
#[cfg(test)]
mod tests;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use rusqlite::params;
use std::fmt::Write;
pub(super) mod inspect;
const PAGE: i64 = 20;
const NASA: &str = "nasa-github";
fn available(path: &str, preview: bool, public: bool) -> Option<String> {
    let url = models::asset_url(path, preview)?;
    if public
        && !url.starts_with("/models/nasa/")
        && !(preview && url.starts_with("/models/previews/"))
    {
        return None;
    }
    Some(url)
}
pub(super) fn file(db: &Connection, path: &str, uri: &hyper::Uri) -> Api<WireReply> {
    let missing = || Failure::missing("unknown model".into());
    if !(path.starts_with("nasa/") || path.starts_with("previews/"))
        || !db.table_exists(None, "model_asset")?
    {
        return Err(missing());
    }
    let decoded = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .map_err(|_| missing())?;
    let mut q=db.prepare("SELECT local_path,local_preview FROM model_asset WHERE source='nasa-github' AND
        (replace(local_path,char(92),'/') IN (?1,?2) OR replace(local_preview,char(92),'/') IN (?1,?2))")?;
    let mut rows = q.query(params![decoded.as_ref(), format!("data/models/{decoded}")])?;
    while let Some(r) = rows.next()? {
        for i in 0..2 {
            if let Some(local) = r.get::<_, Option<String>>(i)?
                && available(&local, i == 1, true).is_some_and(|s| s == uri.path())
            {
                return models::get(path, uri);
            }
        }
    }
    Err(missing())
}

impl Page<'_> {
    pub(super) fn gallery_hidden(&self) -> String {
        if self.model_source.is_empty() {
            return String::new();
        }
        format!(
            r#"<input type="hidden" name="source" value="{}">"#,
            esc(self.model_source)
        )
    }
    pub(super) fn gallery(&self, db: &Connection, protected: bool) -> Api<String> {
        let source = self.model_source;
        if !(matches!(source, "" | NASA) || protected && source == "spacebook") {
            return Err(Failure::bad("invalid model source"));
        }
        let q = utf8_percent_encode(self.q, NON_ALPHANUMERIC);
        let mut out = format!(
            r#"<section class="sky-wrap sky-gallery"><div class="sky-toolbar"><h1>{}</h1><a href="{}">← {}</a></div><p>{}</p><form class="sky-search">{}<input type="search" name="q" maxlength="256" aria-label="{}" placeholder="{}" value="{}"><button>{}</button></form>"#,
            self.t("mesh.title"),
            if protected { "/objects" } else { "/catalogue" },
            self.t(if protected {
                "obj.title"
            } else {
                "sky.satellites"
            }),
            self.t("mesh.note"),
            self.gallery_hidden(),
            self.t("fleet.name"),
            self.t("fleet.name"),
            esc(self.q),
            self.t("nav.searchLabel")
        );
        if !db.table_exists(None, "model_asset")? {
            return Ok(format!(
                "{out}<p>{}</p></section>",
                self.t("sky.unavailable")
            ));
        }
        let mut stmt=db.prepare("SELECT source,name,filename,size_bytes,local_path,local_preview,id FROM model_asset
         WHERE (source='nasa-github' OR (?1 AND source='spacebook'))
         AND (?2='' OR instr(upper(name),upper(?2))>0 OR instr(upper(filename),upper(?2))>0 OR id=?2)
         ORDER BY local_path IS NULL,local_preview IS NULL,source,name COLLATE NOCASE,id")?;
        let mut rows = stmt.query(params![protected, self.q])?;
        let mut counts = BTreeMap::<String, (usize, usize)>::new();
        let mut cards = String::new();
        let mut matches = 0;
        let start = i64::from(self.page - 1) * PAGE;
        while let Some(r) = rows.next()? {
            let src: String = r.get(0)?;
            let local = r
                .get::<_, Option<String>>(4)?
                .and_then(|v| available(&v, false, src == NASA));
            let summary = counts.entry(src.clone()).or_default();
            summary.0 += 1;
            summary.1 += usize::from(local.is_some());
            if !source.is_empty() && source != src {
                continue;
            }
            matches += 1;
            if matches <= start || matches > start + PAGE {
                continue;
            }
            let name = esc(&r.get::<_, String>(1)?);
            let filename = esc(&r.get::<_, String>(2)?);
            let bytes = r.get::<_, i64>(3)?;
            let size = match bytes {
                n if n > 0 => format!("{:.2} MiB", n as f64 / 1048576.),
                _ => "—".to_string(),
            };
            cards.push_str(r#"<article class="sky-item">"#);
            if let Some(preview) = r
                .get::<_, Option<String>>(5)?
                .and_then(|v| available(&v, true, src == NASA))
            {
                write!(
                    cards,
                    r#"<img src="{}" alt="{name}" loading="lazy">"#,
                    esc(&preview)
                )
                .unwrap();
            }
            write!(cards,r#"<div class="sky-item-title"><strong><bdi>{name}</bdi></strong><small><bdi>{filename}</bdi></small></div><div class="sky-metrics"><span><bdi>{}</bdi><bdi>{size}</bdi></span></div>"#,if src==NASA{"NASA"}else{"Spacebook"}).unwrap();
            if let Some(url) = local {
                if src == NASA
                    && url.ends_with(".glb")
                    && (1..=4194304).contains(&bytes)
                    && replay::resource("/viewer/mesh.js").is_some()
                {
                    cards += &self.inspector(&r.get::<_, String>(1)?, &url, None);
                }
                write!(
                    cards,
                    r#"<a class="sky-item-link" download="{filename}" href="{}">{} ↓</a>"#,
                    esc(&url),
                    self.t("mesh.download")
                )
                .unwrap()
            } else {
                write!(cards, "<small>{}</small>", self.t("mesh.remote")).unwrap()
            }
            if src == NASA {
                write!(
                    cards,
                    "<details><summary>ID</summary><bdi>{}</bdi></details>",
                    esc(&r.get::<_, String>(6)?)
                )
                .unwrap()
            }
            cards.push_str("</article>")
        }
        write!(
            out,
            r#"<div class="sky-toolbar"><nav class="sky-switch"><a href="?q={q}">{}</a>"#,
            self.t("pop.any")
        )
        .unwrap();
        for (key, (n, local)) in counts {
            write!(
                out,
                r#"<a href="?source={key}&amp;q={q}" {}><bdi>{}</bdi> · {} {local} / {n}</a>"#,
                if key == source {
                    "aria-current=\"page\""
                } else {
                    ""
                },
                if key == NASA { "NASA" } else { "Spacebook" },
                self.t("mesh.local")
            )
            .unwrap()
        }
        write!(
            out,
            "</nav><strong>{} · {matches}</strong></div>",
            self.t("launch.total")
        )
        .unwrap();
        if cards.is_empty() {
            out.push_str(&self.t("catalogue.noMatch"))
        }
        write!(
            out,
            r#"<div class="sky-cards">{cards}</div><nav class="sky-pages">"#
        )
        .unwrap();
        for (show, n, key) in [
            (self.page > 1, self.page - 1, "catalogue.prev"),
            (matches > start + PAGE, self.page + 1, "catalogue.next"),
        ] {
            if show {
                write!(
                    out,
                    r#"<a href="?page={n}&amp;source={source}&amp;q={q}">{}</a>"#,
                    self.t(key)
                )
                .unwrap()
            }
        }
        if out.contains("data-mesh=") {
            out += inspect::SCRIPT;
        }
        Ok(out + "</nav></section>")
    }
}
