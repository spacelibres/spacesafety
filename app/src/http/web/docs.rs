//! Immutable service documentation. Only known slugs can resolve to an article.
use super::*;
use pulldown_cmark::{Event, Options, Parser, Tag, html};
use serde::Deserialize;
use std::fmt::Write;
#[cfg(test)]
mod tests;

#[derive(Deserialize)]
struct Text {
    en: String,
    #[serde(rename = "zh-CN")]
    zh: String,
}
impl Text {
    fn label(&self, zh: bool) -> String {
        esc(if zh { &self.zh } else { &self.en })
    }
}
#[derive(Deserialize)]
struct Navigation {
    service: Text,
    sections: Vec<Section>,
}
#[derive(Deserialize)]
struct Section {
    id: String,
    title: Text,
    #[serde(default)]
    pages: Vec<Article>,
    #[serde(default)]
    groups: Vec<Group>,
}
#[derive(Deserialize)]
struct Article {
    slug: String,
    title: Text,
}
#[derive(Deserialize)]
struct Group {
    id: String,
    title: Text,
}
#[derive(Deserialize)]
struct Reference {
    endpoints: Vec<Endpoint>,
}
#[derive(Deserialize)]
struct Endpoint {
    slug: String,
    title: Text,
    method: String,
    path: String,
    summary: Text,
    section: String,
    auth: String,
    #[serde(default)]
    extension: bool,
    params: Vec<Field>,
    body: Vec<Field>,
    responses: Vec<Answer>,
    #[serde(default)]
    notes: Vec<Text>,
}
#[derive(Deserialize)]
struct Field {
    name: String,
    r#type: String,
    r#in: Option<String>,
    required: bool,
    desc: Text,
    default: Option<serde_json::Value>,
    #[serde(default)]
    values: Vec<String>,
    #[serde(default)]
    extension: bool,
}
#[derive(Deserialize)]
struct Answer {
    status: u16,
    meaning: Text,
    #[serde(default)]
    fields: Vec<(String, String)>,
    example: Option<serde_json::Value>,
}
static NAV: LazyLock<Navigation> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../content/docs/nav.json"))
        .expect("documentation navigation")
});
static API: LazyLock<Reference> = LazyLock::new(|| {
    let mut api: Reference =
        serde_json::from_str(include_str!("../../../../content/docs/endpoints.json"))
            .expect("API reference");
    let extra: Reference =
        serde_json::from_str(include_str!("../../../../content/docs/rust-endpoints.json"))
            .expect("Rust API reference");
    api.endpoints.extend(extra.endpoints);
    api
});
pub(super) fn handles(path: &str) -> bool {
    path == "/docs" || path.starts_with("/docs/")
}

fn article(slug: &str, zh: bool) -> Option<&'static str> {
    macro_rules! bundle {
        ($($name:literal),*) => {match slug {
            $($name=> Some(if zh {include_str!(concat!("../../../../content/docs/pages/zh-CN/",$name,".md"))} else {include_str!(concat!("../../../../content/docs/pages/en/",$name,".md"))})),*,
            _=>None
        }}
    }
    bundle!(
        "quick-start",
        "api-keys",
        "api-patterns",
        "architecture",
        "best_practices",
        "cdms",
        "constellation_altitudes",
        "events",
        "launch_cola",
        "objects",
        "operators",
        "stargaze",
        "starlink_cola_conops",
        "trajectories"
    )
}
fn linked(path: &str) -> bool {
    matches!(
        path,
        "/launches" | "/reentry" | "/statistics" | "/browse?regime=LEO"
    ) || resolve(path).is_ok()
}
fn markdown(source: &str) -> String {
    let mut out = String::new();
    let events = Parser::new_ext(source, Options::ENABLE_TABLES).map(|event| match event {
        Event::Html(t) | Event::InlineHtml(t) => Event::Text(t),
        Event::Start(Tag::Link {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Link {
            link_type,
            dest_url: if linked(&dest_url) {
                dest_url
            } else {
                "/docs".into()
            },
            title,
            id,
        }),
        Event::Start(Tag::Image { .. }) | Event::End(pulldown_cmark::TagEnd::Image) => {
            Event::Text("".into())
        }
        e => e,
    });
    html::push_html(&mut out, events);
    out
}
enum Topic<'a> {
    Index,
    Section(&'a Section),
    Page(&'a Section, &'a Article),
    Method(&'a Section, &'a Endpoint),
}
fn resolve(path: &str) -> Api<Topic<'static>> {
    if path == "/docs" {
        return Ok(Topic::Index);
    }
    let missing = || Failure::missing("unknown document".into());
    let rest = path.strip_prefix("/docs/").ok_or_else(missing)?;
    if rest.starts_with('/') || rest.ends_with('/') {
        return Err(missing());
    }
    let (id, slug) = rest.split_once('/').unwrap_or(("", rest));
    for section in &NAV.sections {
        if rest == section.id {
            return Ok(Topic::Section(section));
        }
        if !id.is_empty() && id != section.id {
            continue;
        }
        if id == "api"
            && let Some(e) = API.endpoints.iter().find(|e| e.slug == slug)
        {
            return Ok(Topic::Method(section, e));
        }
        if let Some(a) = section.pages.iter().find(|a| a.slug == slug) {
            return Ok(Topic::Page(section, a));
        }
    }
    Err(missing())
}

impl Page<'_> {
    fn badge(&self, extension: bool) -> String {
        if extension {
            format!("<small>{}</small>", self.t("docs.extension"))
        } else {
            String::new()
        }
    }
    fn endpoint(&self, e: &Endpoint, zh: bool, out: &mut String) {
        write!(
            out,
            "<h1>{} {}</h1><pre>{} {}</pre><p>{}</p><code>auth = {}</code>",
            e.title.label(zh),
            self.badge(e.extension),
            esc(&e.method),
            esc(&e.path),
            e.summary.label(zh),
            esc(&e.auth)
        )
        .unwrap();
        if !e.params.is_empty() || !e.body.is_empty() {
            write!(out, "<h2>{}</h2>", self.t("docs.request")).unwrap();
        }
        for f in e.params.iter().chain(&e.body) {
            write!(
                out,
                "<section><code>{} · {} · {}</code> {} {}<p>{}</p>",
                esc(&f.name),
                esc(f.r#in.as_deref().unwrap_or("body")),
                esc(&f.r#type),
                self.t(if f.required {
                    "docs.required"
                } else {
                    "docs.optional"
                }),
                self.badge(f.extension),
                f.desc.label(zh)
            )
            .unwrap();
            if let Some(v) = &f.default {
                write!(
                    out,
                    "{} <code>{}</code> ",
                    self.t("docs.default"),
                    esc(&v.to_string())
                )
                .unwrap()
            }
            if !f.values.is_empty() {
                write!(out, "<code>{}</code>", esc(&f.values.join(" | "))).unwrap()
            }
            out.push_str("</section>");
        }
        write!(out, "<h2>{}</h2>", self.t("docs.responses")).unwrap();
        for r in &e.responses {
            write!(
                out,
                "<section><h3>{} · {}</h3>",
                r.status,
                r.meaning.label(zh)
            )
            .unwrap();
            for (key, kind) in &r.fields {
                write!(out, "<p><code>{}</code> · {}</p>", esc(key), esc(kind)).unwrap()
            }
            if let Some(value) = &r.example {
                write!(
                    out,
                    "<pre>{}</pre>",
                    esc(&serde_json::to_string_pretty(value).unwrap())
                )
                .unwrap()
            }
            out.push_str("</section>");
        }
        for note in &e.notes {
            write!(out, "<p>{}</p>", note.label(zh)).unwrap()
        }
    }
    pub(super) fn documentation(&self, protected: bool) -> Api<String> {
        let topic = resolve(self.path)?;
        let zh = self.lang == "zh-CN";
        let mut out = String::from(r#"<div class="sky-wrap sky-docs">"#);
        if !zh && self.lang != "en" {
            write!(out, "<p>{}</p>", self.t("docs.fallback")).unwrap()
        }
        write!(
            out,
            r#"<nav class="sky-switch"><a href="/docs">{}</a>"#,
            self.t("docs.title")
        )
        .unwrap();
        for s in &NAV.sections {
            write!(
                out,
                r#"<a href="/docs/{}">{}</a>"#,
                esc(&s.id),
                s.title.label(zh)
            )
            .unwrap()
        }
        write!(
            out,
            r#"<a href="/feedback">{}</a>"#,
            self.t("feedback.title")
        )
        .unwrap();
        write!(
            out,
            r#"</nav><article dir="ltr" lang="{}"><aside>{}</aside>"#,
            if zh { "zh-CN" } else { "en" },
            NAV.service.label(zh)
        )
        .unwrap();
        let title = match topic {
            Topic::Index => {
                let title = self.t("docs.title");
                write!(out, "<h1>{title}</h1>").unwrap();
                for s in &NAV.sections {
                    write!(
                        out,
                        r#"<h2><a href="/docs/{}">{}</a></h2>"#,
                        esc(&s.id),
                        s.title.label(zh)
                    )
                    .unwrap();
                    if s.id == "api" {
                        write!(
                            out,
                            r#"<a href="/docs/api">{} API →</a>"#,
                            API.endpoints.len()
                        )
                        .unwrap()
                    }
                    links(s, zh, &mut out);
                }
                title
            }
            Topic::Section(s) => {
                let title = s.title.label(zh);
                write!(out, "<h1>{title}</h1>").unwrap();
                links(s, zh, &mut out);
                for g in &s.groups {
                    write!(out, "<h2>{}</h2>", g.title.label(zh)).unwrap();
                    for e in API.endpoints.iter().filter(|e| e.section == g.id) {
                        write!(out,r#"<a class="sky-doc-row" href="/docs/api/{}"><code>{} {}</code> <span>{} {}</span></a>"#,esc(&e.slug),esc(&e.method),esc(&e.path),e.title.label(zh),self.badge(e.extension)).unwrap()
                    }
                }
                title
            }
            Topic::Page(s, a) => {
                let raw = article(&a.slug, zh)
                    .ok_or_else(|| Failure::missing("missing article".into()))?;
                out += &markdown(raw);
                format!("{} · {}", a.title.label(zh), s.title.label(zh))
            }
            Topic::Method(s, e) => {
                self.endpoint(e, zh, &mut out);
                format!(
                    "{} · {} {} · {}",
                    e.title.label(zh),
                    esc(&e.method),
                    esc(&e.path),
                    s.title.label(zh)
                )
            }
        };
        out += "</article></div>";
        Ok(self.layout(out, protected).replacen(
            "<title>SpaceSafety",
            &format!("<title>{title} · SpaceSafety"),
            1,
        ))
    }
}
fn links(s: &Section, zh: bool, out: &mut String) {
    for a in &s.pages {
        write!(
            out,
            r#"<a class="sky-doc-row" href="/docs/{}/{}">{}</a>"#,
            esc(&s.id),
            esc(&a.slug),
            a.title.label(zh)
        )
        .unwrap()
    }
}
