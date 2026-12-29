//! Loopback preview. No shared API router, write switch or network fetches.
use super::*;
use std::{collections::BTreeMap, sync::LazyLock};
mod checks;
mod docs;
mod environment;
mod feedback;
mod gallery;
mod globe;
mod history;
mod launches;
mod observations;
mod operator;
mod pages;
mod population;
mod reentry;
mod replay;
mod safety;
mod scene;
mod sources;
#[cfg(test)]
mod tests;
mod trajectories;
type Words = BTreeMap<String, String>;
static LANGS: LazyLock<BTreeMap<String, Words>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("words.json")).expect("bundled translations")
});
const COLORS: [(&str, &str); 6] = [
    (
        "01-electric-orbit",
        include_str!("../../../../src/app/vi-tokens.css"),
    ),
    ("02-aurora-jump", include_str!("02-aurora-jump.css")),
    ("03-nebula-spectrum", include_str!("03-nebula-spectrum.css")),
    ("04-solar-storm", include_str!("04-solar-storm.css")),
    (
        "05-deep-space-oasis",
        include_str!("05-deep-space-oasis.css"),
    ),
    ("06-acid-future", include_str!("06-acid-future.css")),
];
fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
struct Page<'a> {
    path: &'a str,
    lang: &'a str,
    theme: &'a str,
    color: &'a str,
    q: &'a str,
    page: u32,
    year: &'a str,
    upcoming: bool,
    tracked: &'static str,
    view: &'static str,
    metric: trajectories::Metric,
    filters: operator::browse::Filters,
    comparison: operator::comparison::Options<'a>,
    population: population::Selection<'a>,
    model_source: &'a str,
    all_gp: bool,
    evidence: bool,
}
impl<'a> Page<'a> {
    fn parse(path: &'a str, args: &'a Words, cookies: &'a str) -> Api<Self> {
        let get = |k: &str| {
            args.get(k).map(String::as_str).or_else(|| {
                cookies
                    .split(';')
                    .filter_map(|s| s.trim().split_once('='))
                    .find(|(key, _)| *key == format!("ss_{k}"))
                    .map(|(_, v)| v)
            })
        };
        let lang = get("lang")
            .filter(|v| LANGS.contains_key(*v))
            .unwrap_or("zh-CN");
        let theme = get("theme")
            .filter(|v| matches!(*v, "light" | "dark"))
            .unwrap_or("dark");
        let color = get("color")
            .filter(|v| COLORS.iter().any(|(id, _)| id == v))
            .unwrap_or(COLORS[0].0);
        let q = args
            .get("q")
            .or_else(|| {
                if path == "/objects" {
                    args.get("name")
                } else {
                    None
                }
            })
            .map_or("", |v| v.trim());
        let page = args
            .get("page")
            .map_or(Some(1), |v| v.parse().ok())
            .filter(|v| (1..=100000).contains(v))
            .ok_or_else(|| Failure::bad("invalid page"))?;
        if q.len() > 256 || q.chars().any(char::is_control) {
            return Err(Failure::bad("invalid query"));
        }
        Ok(Self {
            evidence: args.get("evidence").is_some_and(|v| v == "1"),
            all_gp: match (path, args.get("scope").map(String::as_str)) {
                ("/", _) => true,
                ("/globe", Some("all")) => true,
                ("/globe", Some(v)) if v != "leo" => {
                    return Err(Failure::bad("invalid snapshot scope"));
                }
                _ => false,
            },
            tracked: match args.get("tracked").map(String::as_str) {
                Some("gp") => "gp",
                Some("1") => "1",
                _ => "",
            },
            view: if args.get("view").is_some_and(|v| v == "list") {
                "list"
            } else {
                "grid"
            },
            metric: trajectories::Metric::parse(args.get("metric")),
            filters: operator::browse::Filters::parse(path, args)?,
            comparison: operator::comparison::Options::parse(path, args)?,
            population: population::Selection::parse(path, args)?,
            model_source: if path == "/models" {
                args.get("source").map_or("", String::as_str)
            } else {
                ""
            },
            upcoming: match path {
                "/published" => args.get("upcoming").is_some_and(|v| v == "1"),
                "/screening/socrates" => args.get("upcoming").is_none_or(|v| v != "0"),
                _ => true,
            },
            path,
            year: match args.get("year").map(String::as_str) {
                Some(v) if matches!(path, "/reentry" | "/launches") && !v.is_empty() => {
                    if v.len() != 4 || !v.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(Failure::bad("invalid year"));
                    }
                    v
                }
                _ => "",
            },
            lang,
            theme,
            color,
            q,
            page,
        })
    }
    fn t(&self, k: &str) -> String {
        esc(&LANGS[self.lang][k])
    }
    fn shell(&self, content: String) -> String {
        self.layout(content, false)
    }
    fn layout(&self, content: String, protected: bool) -> String {
        let t = |k| self.t(k);
        let option = |id: &str, label: String, selected: &str| {
            format!(
                r#"<option value="{id}" {}>{label}</option>"#,
                if id == selected { "selected" } else { "" }
            )
        };
        let languages: String = LANGS
            .iter()
            .map(|(id, w)| option(id, esc(&w["name"]), self.lang))
            .collect();
        let colors: String = COLORS
            .iter()
            .map(|(id, _)| option(id, self.t(&format!("palette.{id}")), self.color))
            .collect();
        let themes: String = ["light", "dark"]
            .iter()
            .map(|id| option(id, self.t(&format!("theme.{id}")), self.theme))
            .collect();
        let home = if protected { "/screening" } else { "/" };
        let links: &[(&str, &str)] = if protected {
            &[
                ("/objects", "obj.title"),
                ("/browse", "pop.browse"),
                ("/globe", "globe.title"),
                ("/keys", "identity.keys"),
                ("/operators", "fleet.title"),
                ("/screening", "sky.local"),
                ("/conjunctions", "ops.events"),
                ("/cdms", "CDM"),
                ("/environment", "env.title"),
                ("/launches", "launch.title"),
                ("/reentry", "entry.title"),
                ("/docs", "docs.title"),
            ]
        } else {
            &[
                ("/", "sky.overview"),
                ("/catalogue", "sky.satellites"),
                ("/screening/socrates", "sky.near"),
                ("/environment", "env.title"),
                ("/launches", "launch.title"),
                ("/reentry", "entry.title"),
                ("/docs", "docs.title"),
            ]
        };
        let nav: String = links
            .iter()
            .map(|(path, key)| {
                format!(
                    r#"<a href="{path}" {}>{}</a>"#,
                    if self.path == *path
                        || (*path == "/objects" && self.path.starts_with("/objects/"))
                        || (*path == "/operators" && self.path.starts_with("/operators/"))
                    {
                        r#"aria-current="page""#
                    } else {
                        ""
                    },
                    if *key == "CDM" {
                        "CDM".to_owned()
                    } else {
                        t(key)
                    }
                )
            })
            .collect();
        format!(
            r#"<!doctype html><html lang="{}" dir="{}" data-theme="{}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>SpaceSafety</title><link rel="icon" href="/viewer/icon.svg" type="image/svg+xml">
<link rel="stylesheet" href="/globals.css"><link rel="stylesheet" href="/sky.css?v={}"><link rel="stylesheet" href="/{}.css"></head>
<body><div class="app"><header class="sky-nav"><div class="sky-wrap">
<a class="sky-logo" href="{home}"><div class="sidebar-brand"><span aria-hidden="true">{}</span></div><bdi class="sky-wordmark" dir="ltr"><span>Space</span><span>Safety</span></bdi></a>
<nav>{nav}</nav><div class="lang-picker"><select class="cs-trigger" form="prefs" name="lang" aria-label="{}">{languages}</select></div></div>
<form id="prefs" class="global-themebar"><div><span class="theme-status-dot"></span><strong>{}</strong></div>
<div class="themebar-controls"><input type="hidden" name="q" value="{}"><input type="hidden" name="page" value="{}"><input type="hidden" name="upcoming" value="{}"><input type="hidden" name="tracked" value="{}"><input type="hidden" name="view" value="{}"><input type="hidden" name="metric" value="{}"><input type="hidden" name="year" value="{}">{}
<select class="cs-trigger" name="color" aria-label="{}">{colors}</select><select class="cs-trigger" name="theme" aria-label="{}">{themes}</select><button class="cs-trigger">{}</button></div></form></header>
<main class="main"><div class="content sky-content sky-overview">{content}</div></main></div></body></html>"#,
            self.lang,
            if matches!(self.lang, "fa" | "he" | "ar") {
                "rtl"
            } else {
                "ltr"
            },
            self.theme,
            env!("CARGO_PKG_VERSION"),
            self.color,
            include_str!("icon.svg"),
            t("nav.language"),
            t("palette.global"),
            esc(self.q),
            self.page,
            u8::from(self.upcoming),
            self.tracked,
            self.view,
            self.metric.key(),
            self.year,
            self.filters.hidden()
                + &self.comparison.hidden()
                + &self.population.hidden()
                + &self.gallery_hidden()
                + if protected && self.evidence {
                    r#"<input type="hidden" name="evidence" value="1">"#
                } else {
                    ""
                }
                + if self.all_gp {
                    r#"<input type="hidden" name="scope" value="all">"#
                } else {
                    ""
                },
            t("palette.global"),
            t("theme.label"),
            t("palette.apply")
        )
    }
}
fn asset(kind: &str, data: impl Into<Bytes>) -> Reply {
    Response::builder()
        .header("content-type", kind)
        .body(Full::new(data.into()))
        .unwrap()
}
fn stylesheet(path: &str) -> Option<Reply> {
    let data = match path {
        "/globals.css" => include_str!("../../../../src/app/globals.css"),
        "/sky.css" => concat!(
            include_str!("../../../../src/app/sky.css"),
            "\n",
            include_str!("safety.css"),
            "\n",
            include_str!("scene.css")
        ),
        "/vi-tokens.css" => COLORS[0].1,
        _ => {
            COLORS
                .iter()
                .find(|(id, _)| path == format!("/{id}.css"))?
                .1
        }
    };
    Some(asset("text/css; charset=utf-8", data))
}
fn route(method: &Method, uri: &hyper::Uri, cookies: &str) -> Api<Reply> {
    if method != Method::GET {
        return Ok(Response::builder()
            .status(405)
            .header("allow", "GET")
            .body(Full::default())
            .unwrap());
    }
    let path = uri.path();
    if let Some((mime, bytes)) = replay::resource(path) {
        return Ok(asset(mime, Bytes::from_static(bytes)));
    }
    if let Some(css) = stylesheet(path) {
        return Ok(css);
    }
    if path == "/scene/catalogue" {
        let args = lists::Query::parse(uri.query().unwrap_or_default())?.0;
        let page = Page::parse("/catalogue", &args, cookies)?;
        let ids = page.catalogue_ids(&database(false)?)?;
        return Ok(asset(
            "application/json",
            serde_json::to_vec(&ids).map_err(|_| Failure::internal())?,
        ));
    }
    if path == "/scene/positions" {
        let args = lists::Query::parse(uri.query().unwrap_or_default())?.0;
        let page = Page::parse("/", &args, cookies)?;
        let mut db = database(false)?;
        let tx = db.transaction()?;
        let at = crate::store::now_ms().map_err(|_| Failure::internal())?;
        let scan = spacesafety_catalogue::assessment::LeoPositions::read(&tx, at)
            .map_err(|_| Failure::internal())?;
        let data =
            serde_json::to_vec(&page.leo_positions(&scan)).map_err(|_| Failure::internal())?;
        return Ok(asset("application/json", data));
    }
    if path == "/scene/safety" {
        let args = lists::Query::parse(uri.query().unwrap_or_default())?.0;
        let page = Page::parse("/", &args, cookies)?;
        let mut db = database(false)?;
        let tx = db.transaction()?;
        let (badge, report) = page.safety_sections(&tx, true)?;
        let data = serde_json::to_vec(&serde_json::json!({"badge":badge,"report":report}))
            .map_err(|_| Failure::internal())?;
        return Ok(asset("application/json", data));
    }
    if let Some(group) = scene::participants(path) {
        let mut db = database(false)?;
        let tx = db.transaction()?;
        let at = crate::store::now_ms().map_err(|_| Failure::internal())?;
        let ids = spacesafety_catalogue::assessment::ParticipantCoverage::read(&tx, at)
            .map_err(|_| Failure::internal())?
            .ids(group);
        return Ok(asset(
            "application/json",
            serde_json::to_vec(&ids).map_err(|_| Failure::internal())?,
        ));
    }
    if let Some(source) = scene::encounter(path) {
        let mut db = database(false)?;
        let tx = db.transaction()?;
        let at = crate::store::now_ms().map_err(|_| Failure::internal())?;
        let ids = spacesafety_catalogue::assessment::encounter_layer(&tx, at, source)
            .map_err(|_| Failure::internal())?
            .map(|layer| layer.ids);
        return Ok(asset(
            "application/json",
            serde_json::to_vec(&ids).map_err(|_| Failure::internal())?,
        ));
    }
    if let Some((lower, filter)) = scene::band(path) {
        use spacesafety_catalogue::assessment;
        let mut db = database(false)?;
        let tx = db.transaction()?;
        let ids = match filter {
            Some(scene::BandFilter::Provider(source)) => assessment::band_by_provider(
                &tx,
                lower,
                crate::store::now_ms().map_err(|_| Failure::internal())?,
                source,
            ),
            Some(scene::BandFilter::Age(age)) => assessment::band_by_age(
                &tx,
                lower,
                crate::store::now_ms().map_err(|_| Failure::internal())?,
                age,
            ),
            None => assessment::band_members(&tx, lower),
        }
        .map_err(|_| Failure::internal())?;
        return Ok(asset(
            "application/json",
            serde_json::to_vec(&ids).map_err(|_| Failure::internal())?,
        ));
    }
    match path {
        "/orbit-dawn.webp" => {
            return Ok(asset(
                "image/webp",
                Bytes::from_static(include_bytes!("../../../../public/orbit-dawn.webp")),
            ));
        }

        "/"
        | "/observations"
        | "/observations/checks"
        | "/catalogue"
        | "/screening/socrates"
        | "/reentry"
        | "/environment"
        | "/launches" => {}
        _ if launches::code(path).is_some() => {}
        _ if sources::id(path).is_some() || safety::target_id(path).is_some() => {}
        "/statistics" | "/browse" | "/models" | "/feedback" | "/globe" => {}
        _ if docs::handles(path) => {}
        _ if trajectories::id(path).is_some() => {}
        _ if replay::id(path).is_some() => {}
        _ => {
            return Ok(Response::builder()
                .status(404)
                .body(Full::default())
                .unwrap());
        }
    }
    let args = lists::Query::parse(uri.query().unwrap_or_default())?.0;
    let p = Page::parse(path, &args, cookies)?;
    if path == "/feedback" {
        return Ok(document(&p, &args, p.shell(p.feedback()), false));
    }
    if docs::handles(path) {
        return Ok(document(&p, &args, p.documentation(false)?, false));
    }
    let mut db = database(false)?;
    let tx = db.transaction()?;
    let html = p.shell(p.render(&tx)?);
    Ok(document(&p, &args, html, false))
}
fn document(p: &Page<'_>, args: &Words, html: String, protected: bool) -> Reply {
    let (prefix, extra) = if protected {
        ("__Host-", "; Secure")
    } else {
        ("", "")
    };
    let mut r = asset("text/html; charset=utf-8", html);
    for (key, value) in [("lang", p.lang), ("theme", p.theme), ("color", p.color)] {
        if args.contains_key(key) {
            r.headers_mut().append(
                "set-cookie",
                format!("{prefix}ss_{key}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age=31536000{extra}")
                    .parse()
                    .unwrap(),
            );
        }
    }
    r
}
pub(super) fn operator(
    db: &Connection,
    owner: &str,
    uri: &hyper::Uri,
    cookies: &str,
    admin: bool,
) -> Api<Reply> {
    let path = uri.path();
    if let Some((mime, bytes)) = replay::resource(path) {
        let mut reply = asset(mime, Bytes::from_static(bytes));
        protect(&mut reply);
        return Ok(reply);
    }
    if let Some(mut css) = stylesheet(path) {
        protect(&mut css);
        return Ok(css);
    }
    let args = lists::Query::parse(uri.query().unwrap_or_default())?.0;
    let prefs = cookies
        .split(';')
        .filter_map(|c| c.trim().strip_prefix("__Host-"))
        .collect::<Vec<_>>()
        .join(";");
    let p = Page::parse(path, &args, &prefs)?;
    if docs::handles(path) {
        let mut reply = document(&p, &args, p.documentation(true)?, true);
        protect(&mut reply);
        return Ok(reply);
    }
    if let Some(format) = args.get("export") {
        let mut reply = p.attachment(db, owner, format)?;
        protect(&mut reply);
        return Ok(reply);
    }
    let body = match path {
        "/keys" | "/users" => p.identities(db, owner, admin)?,
        "/feedback" => p.feedback(),
        _ => p.workspace(db, owner)?,
    };
    let mut reply = document(&p, &args, p.layout(body, true), true);
    protect(&mut reply);
    if matches!(path, "/globe" | "/models") {
        viewer_policy(&mut reply)
    }
    Ok(reply)
}
async fn handle(req: Request<Incoming>, port: u16) -> std::result::Result<WireReply, Infallible> {
    let (h, _) = req.into_parts();
    let playback =
        replay::id(h.uri.path()).is_some() || matches!(h.uri.path(), "/" | "/globe" | "/models");
    let mut reply = tokio::task::spawn_blocking(move || {
        let host = h.headers.get("host").and_then(|v| v.to_str().ok());
        if !host
            .is_some_and(|h| h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"))
        {
            return Err(Failure::forbidden("local preview only"));
        }
        if h.method == Method::GET
            && let Some(path) = h.uri.path().strip_prefix("/models/")
        {
            return gallery::file(&database(false)?, path, &h.uri);
        }
        let cookies = h
            .headers
            .get("cookie")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        route(&h.method, &h.uri, cookies).map(buffered)
    })
    .await
    .unwrap_or_else(|_| Err(Failure::internal()))
    .unwrap_or_else(|e| buffered(e.response("web")));
    protect(&mut reply);
    if playback && reply.status() == 200 {
        viewer_policy(&mut reply);
    }
    Ok(reply)
}
fn viewer_policy<B>(reply: &mut Response<B>) {
    reply.headers_mut().insert("content-security-policy",hyper::header::HeaderValue::from_static(
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; img-src 'self' data: blob:; style-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'"));
}
fn protect<B>(reply: &mut Response<B>) {
    for (key, value) in [
        ("referrer-policy", "no-referrer"),
        ("cache-control", "no-store"),
        (
            "content-security-policy",
            "default-src 'none'; img-src 'self'; style-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
        ),
        ("x-content-type-options", "nosniff"),
    ] {
        reply
            .headers_mut()
            .insert(key, hyper::header::HeaderValue::from_static(value));
    }
}
pub(crate) fn serve() -> Result<()> {
    let db =
        database(false).map_err(|_| "set SPACE_SAFETY_DB to a readable SpaceSafety database")?;
    db.prepare("SELECT norad FROM public_index LIMIT 1")?;
    drop(db);
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).max_blocking_threads(4).enable_all().build()?.block_on(async{
let port=std::env::var("SPACE_SAFETY_WEB_PORT").unwrap_or_else(|_|"3001".into()).parse::<u16>()?;
let listener=TcpListener::bind(("127.0.0.1",port)).await?;
let limit=Arc::new(Semaphore::new(24));
let port=listener.local_addr()?.port();
eprintln!("SpaceSafety http://127.0.0.1:{port}/");
loop{
let (stream,_)=tokio::select!{r=listener.accept()=>r?,_=tokio::signal::ctrl_c()=>return Ok(())};
let Ok(permit)=limit.clone().try_acquire_owned() else{continue};
tokio::spawn(async move{
let _permit=permit;
let mut builder=http1::Builder::new();
builder.timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(8)).max_buf_size(16384);
let _=timeout(Duration::from_secs(30),builder.serve_connection(TokioIo::new(stream),service_fn(move |req|handle(req,port)))).await;
});
}
})
}
