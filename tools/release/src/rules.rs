//! Repository checks run independently of the legacy site and its dependencies.
use super::*;
use regex::Regex;
use std::{collections::BTreeSet, sync::LazyLock};
mod locales;
#[cfg(test)]
mod tests;

const REQUIRED: &[&str] = &[
    "src/lib/core/screening.ts",
    "src/lib/core/alfano.ts",
    "src/lib/core/propagator.ts",
    "src/lib/core/linalg.ts",
    "lib/lib.rs",
    "lib/propagation.rs",
    "lib/encounter.rs",
    "lib/risk.rs",
    "lib/covariance.rs",
    "app/src/main.rs",
    "catalogue/src/lib.rs",
    "catalogue/src/snapshot.rs",
    "catalogue/Cargo.toml",
    "catalogue/Cargo.lock",
    "gp/src/lib.rs",
    "mcp/main.rs",
    "tools/release/src/main.rs",
];
const ROOTS: &[&str] = &[
    "viewer",
    "src",
    "tools",
    "scripts",
    "tests",
    "proto",
    "app",
    "catalogue",
    "gp",
    "lib",
    "mcp",
    "examples",
    ".github",
];
static PYTHON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)python[0-9.]*(?:exe)?\s+(?:-c|-m|-?\s*<<|\S+\.py\b)|Command::new\(\s*"python[0-9.]*(?:exe)?""#).unwrap()
});
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}").unwrap()
});

fn ignore_rules(text: &str) -> Result<()> {
    for rule in text.lines().map(str::trim) {
        if matches!(
            rule.trim_end_matches('/'),
            "core"
                | "lib"
                | "src"
                | "app"
                | "api"
                | "db"
                | "data"
                | "tools"
                | "scripts"
                | "tests"
                | "gp"
                | "mcp"
        ) {
            return Err(format!("unanchored .gitignore rule {rule}").into());
        }
    }
    Ok(())
}
fn path_policy(path: &str) -> Result<()> {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or_default();
    if name == ".env"
        || name == ".env.local"
        || name.starts_with(".env.") && name.ends_with(".local")
        || lower.starts_with("data/ephemeris-cache/")
        || [
            ".key",
            ".pem",
            ".p12",
            ".pfx",
            ".sqlite",
            ".sqlite-wal",
            ".sqlite-shm",
            ".sqlite-journal",
        ]
        .iter()
        .any(|s| name.ends_with(s))
    {
        return Err(format!("sensitive file tracked: {path}").into());
    }
    if lower.split('/').any(|s| s == "__pycache__")
        || matches!(name.rsplit('.').next(), Some("py" | "pyc" | "pyo"))
    {
        return Err(format!("Python file: {path}").into());
    }
    Ok(())
}
fn source(path: &str) -> bool {
    path == ".gitignore"
        || matches!(
            path.rsplit('.').next(),
            Some(
                "rs" | "toml"
                    | "lock"
                    | "ts"
                    | "tsx"
                    | "js"
                    | "jsx"
                    | "mjs"
                    | "cjs"
                    | "json"
                    | "md"
                    | "css"
                    | "sql"
                    | "proto"
                    | "yml"
                    | "yaml"
                    | "txt"
                    | "sh"
                    | "ps1"
                    | "cmd"
                    | "bat"
            )
        )
}
fn inspect(path: &str, text: &str) -> Result<()> {
    vi::source(path, text)?;
    if path == ".gitignore" {
        ignore_rules(text)?
    }
    if TOKEN.is_match(text) || text.contains(concat!("-----BEGIN ", "PRIVATE KEY-----")) {
        return Err(format!("possible credential in {path}").into());
    }
    if path == "package.json" || ROOTS.contains(&path.split('/').next().unwrap_or_default()) {
        for (i, line) in text.lines().map(str::trim_start).enumerate() {
            if !["//", "/*", "*"].iter().any(|s| line.starts_with(s)) && PYTHON.is_match(line) {
                return Err(format!("Python invocation in {path}:{}", i + 1).into());
            }
        }
    }
    Ok(())
}

impl Repo<'_> {
    fn index(&self) -> Result<BTreeMap<String, String>> {
        let mut files = BTreeMap::new();
        for entry in self
            .git(&["ls-files", "--stage", "-z"])?
            .split_terminator('\0')
        {
            let (header, path) = entry.split_once('\t').ok_or("invalid index record")?;
            let fields: Vec<_> = header.split_whitespace().collect();
            let [_, oid, "0"] = fields.as_slice() else {
                return Err(format!("unmerged index: {path}").into());
            };
            path_policy(path)?;
            files.insert(path.to_owned(), oid.to_string());
        }
        for path in REQUIRED {
            if !files.contains_key(*path) || !self.0.join(path).is_file() {
                return Err(format!("missing tracked source {path}").into());
            }
        }
        if files
            .keys()
            .filter(|p| p.starts_with("src/lib/core/"))
            .count()
            < 8
        {
            return Err("incomplete legacy kernel".into());
        }
        Ok(files)
    }
    fn extra(
        &self,
        dir: &str,
        tracked: &BTreeMap<String, String>,
        web: &mut locales::Catalog,
    ) -> Result<()> {
        for entry in fs::read_dir(self.0.join(dir))? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "non-UTF8 source path")?;
            if kind.is_symlink()
                || matches!(
                    name.as_str(),
                    "node_modules" | ".git" | ".next" | "target" | "data"
                )
            {
                continue;
            }
            let path = format!("{dir}/{name}");
            if kind.is_dir() {
                if name == "__pycache__" {
                    return Err(format!("Python cache: {path}").into());
                }
                self.extra(&path, tracked, web)?;
            } else if !tracked.contains_key(&path) {
                if matches!(name.rsplit('.').next(), Some("py" | "pyc" | "pyo")) {
                    return Err(format!("Python file: {path}").into());
                }
                if kind.is_file() && source(&path) {
                    let text = self.read(&path)?;
                    inspect(&path, &text)?;
                    web.references(&path, &text)?;
                }
            }
        }
        Ok(())
    }
    pub(super) fn rules(&self) -> Result<()> {
        let files = self.index()?;
        let mut web = locales::Catalog::load(&self.read("app/src/http/web/words.json")?)?;
        ignore_rules(&self.read(".gitignore")?)?;
        self.blobs(|read| {
            for (path, oid) in &files {
                if !source(path) {
                    continue;
                }
                let staged = read(oid)?;
                inspect(path, &staged)?;
                let file = self.0.join(path);
                if !file.try_exists()? {
                    continue;
                }
                if !file.symlink_metadata()?.is_file() {
                    return Err(format!("expected regular source {path}").into());
                }
                let text = self.read(path)?;
                if text != staged {
                    inspect(path, &text)?
                }
                web.references(path, &text)?;
            }
            Ok(())
        })?;
        for dir in ROOTS {
            if self.0.join(dir).is_dir() {
                self.extra(dir, &files, &mut web)?
            }
        }
        println!(
            "repository OK · {} tracked files · 22 locales × {} keys · {} direct keys",
            files.len(),
            web.keys.len(),
            web.used.len()
        );
        Ok(())
    }
}
