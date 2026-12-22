//! Validate our generated palette format and its consumers without a browser.
use super::*;
use regex::Regex;
use std::{collections::BTreeSet, sync::LazyLock};
#[cfg(test)]
mod tests;

const PALETTES: [&str; 6] = [
    "01-electric-orbit",
    "02-aurora-jump",
    "03-nebula-spectrum",
    "04-solar-storm",
    "05-deep-space-oasis",
    "06-acid-future",
];
type Tokens = BTreeMap<String, String>;
static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").unwrap());
static HEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)#[0-9a-f]{3,8}\b|0x[0-9a-f]{6}\b").unwrap());
static DECL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[\s{;])(--[A-Za-z0-9_-]+)\s*:\s*([^;{}]+)").unwrap());
static USE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"var\(\s*(--[A-Za-z0-9_-]+)"#).unwrap());
static BLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\[data-theme="(dark|light)"\]\s*\{([^{}]*)\}"#).unwrap());

pub(super) fn source(path: &str, text: &str) -> Result<()> {
    let web =
        path.starts_with("app/src/http/web/") && (path.ends_with(".rs") || path.ends_with(".js"));
    let scene = path.starts_with("src/components/cesium/")
        && (path.ends_with(".ts") || path.ends_with(".tsx"));
    if (web || scene) && HEX.is_match(text) {
        return Err(format!("literal UI colour in {path}").into());
    }
    Ok(())
}
fn definitions(css: &str) -> Result<Tokens> {
    let mut out = Tokens::new();
    for c in DECL.captures_iter(css) {
        let name = &c[1];
        let value = c[2].trim();
        if value.is_empty() || out.insert(name.into(), value.into()).is_some() {
            return Err(format!("empty or duplicate token {name}").into());
        }
    }
    Ok(out)
}
fn resolve<'a>(defs: &'a Tokens, key: &str) -> Result<&'a str> {
    let mut next = key;
    for _ in 0..=defs.len() {
        let val = defs
            .get(next)
            .ok_or_else(|| format!("undefined token {next}"))?;
        if let Some(alias) = val.strip_prefix("var(").and_then(|s| s.strip_suffix(')')) {
            next = alias.trim()
        } else {
            return Ok(val);
        }
    }
    Err(format!("cyclic token {key}").into())
}
fn validate(
    css: &str,
    shared: &Tokens,
    uses: &BTreeSet<String>,
    expected: &mut Option<BTreeSet<String>>,
) -> Result<()> {
    let css = COMMENT.replace_all(css, "");
    let mut themes = BTreeSet::new();
    for block in BLOCK.captures_iter(&css) {
        let theme = &block[1];
        if !themes.insert(theme.to_owned()) {
            return Err(format!("duplicate theme {theme}").into());
        }
        let mut defs = definitions(&block[2])?;
        let keys = defs.keys().cloned().collect::<BTreeSet<_>>();
        if let Some(first) = expected {
            if let Some(name) = first.symmetric_difference(&keys).next() {
                return Err(format!("{theme} inconsistent token {name}").into());
            }
        } else {
            *expected = Some(keys)
        }
        for (name, val) in shared {
            if defs.insert(name.clone(), val.clone()).is_some() {
                return Err(format!("ambiguous token {name}").into());
            }
        }
        for key in uses.iter().chain(defs.keys()) {
            resolve(&defs, key)?;
        }
        for cap in USE.captures_iter(&block[2]) {
            resolve(&defs, &cap[1])?;
        }
        let ink = resolve(&defs, "--navy")?;
        let accent = resolve(&defs, "--color-primary")?;
        if ink.eq_ignore_ascii_case(accent) {
            return Err(format!("{theme} monochrome wordmark").into());
        }
        resolve(&defs, "--color-planet")?;
    }
    if themes.len() != 2 {
        return Err("missing dark or light palette".into());
    }
    Ok(())
}
fn monochrome(svg: &str, ink: &str) -> Result<()> {
    let paint = Regex::new(r#"(?:fill|stroke)\s*=\s*["']([^"']+)["']"#)?;
    let visible = svg.split_once("</defs>").map_or(svg, |(_, body)| body);
    let mut painted = false;
    for c in paint.captures_iter(visible) {
        if &c[1] == "none" {
            continue;
        }
        if !c[1].eq_ignore_ascii_case(ink) {
            return Err(format!("unexpected icon ink, expected {ink}").into());
        }
        painted = true;
    }
    if !painted {
        return Err("empty icon".into());
    }
    Ok(())
}
fn brand(shell: &str, icon: &str, style: &str) -> Result<()> {
    let block = shell
        .split_once(r#"className="sidebar-brand""#)
        .and_then(|(_, s)| s.split_once("</div>"))
        .ok_or("missing sidebar brand")?
        .0;
    if !block.contains("LOGO_MARKS.icon")
        || block.contains("LOGO_MARKS.horizontal")
        || block.contains("LOGO_MARKS.stacked")
    {
        return Err("invalid navigation logo".into());
    }
    if !icon.contains(r#"stroke="var(--color-planet)""#)
        || !icon.contains(r#"fill="var(--color-primary)""#)
    {
        return Err("unthemed Rust icon".into());
    }
    let compact: String = style.split_whitespace().collect();
    for (selector, name) in [
        (".sky-wordmark{", "--navy"),
        (".sky-wordmark>span:last-child{", "--color-primary"),
    ] {
        let rule = compact
            .split_once(selector)
            .and_then(|(_, s)| s.split_once('}'))
            .ok_or("missing wordmark rule")?
            .0;
        if !rule.split(';').any(|d| d == format!("color:var({name})")) {
            return Err(format!("expected {name} on {selector}").into());
        }
    }
    Ok(())
}
impl Repo<'_> {
    pub(super) fn vi(&self) -> Result<()> {
        self.read("src/lib/vi/palette.ts")?;
        let css = format!(
            "{}\n{}",
            self.read("src/app/globals.css")?,
            self.read("src/app/sky.css")?
        );
        let css = COMMENT.replace_all(&css, "");
        if HEX.is_match(&css) {
            return Err("literal CSS colour outside VI".into());
        }
        let icon = self.read("app/src/http/web/icon.svg")?;
        brand(&self.read("src/components/Shell.tsx")?, &icon, &css)?;
        for (name, ink) in [
            ("black", "#000000"),
            ("white", "#ffffff"),
            ("navy", "#002044"),
        ] {
            monochrome(&self.read(&format!("public/vi/icon-{name}.svg"))?, ink)?;
        }
        for theme in ["dark", "light"] {
            let svg = self.read(&format!("public/vi/icon-primary-{theme}.svg"))?;
            if !svg.contains(r#"data-color-role="planet""#) {
                return Err(format!("missing planet on {theme} icon").into());
            }
        }
        let common = definitions(&css)?;
        let mut used: BTreeSet<_> = USE
            .captures_iter(&css)
            .chain(USE.captures_iter(&icon))
            .map(|c| c[1].to_owned())
            .collect();
        let bridge = "app/src/http/web/replay/bridge.js";
        let js = self.read(bridge)?;
        source(bridge, &js)?;
        for c in Regex::new(r#"color\("(--[a-z0-9-]+)"\)"#)?.captures_iter(&js) {
            used.insert(c[1].to_owned());
        }
        let mut expected = None;
        for id in PALETTES {
            let path = if id == PALETTES[0] {
                "src/app/vi-tokens.css".into()
            } else {
                format!("app/src/http/web/{id}.css")
            };
            validate(&self.read(&path)?, &common, &used, &mut expected)
                .map_err(|e| format!("{id}: {e}"))?;
        }
        println!(
            "VI OK · 6 palettes × 2 modes · {} consumer tokens · icon masters and wordmark",
            used.len()
        );
        Ok(())
    }
}
