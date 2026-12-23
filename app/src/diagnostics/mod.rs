//! Local diagnostics use a read-only snapshot. Never run schema setup or refresh.
use crate::{Result, store};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
pub(crate) mod budget;
mod health;
mod inventory;
#[cfg(test)]
mod tests;
#[derive(Default)]
pub(crate) struct Settings {
    file: String,
    #[cfg(windows)]
    vault_keys: std::collections::BTreeSet<&'static str>,
    temporary: std::collections::BTreeMap<&'static str, String>,
}
impl Settings {
    pub(crate) fn load() -> Result<Self> {
        match fs::read_to_string(".env.local") {
            Ok(s) => Ok(Self {
                file: s,
                ..Self::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    pub(crate) fn get(&self, key: &str) -> Option<String> {
        self.temporary
            .get(key)
            .cloned()
            .or_else(|| std::env::var(key).ok())
            .or_else(|| self.file_value(key).map(str::to_owned))
            .filter(|v| !v.is_empty())
    }
    fn file_value(&self, key: &str) -> Option<&str> {
        self.file
            .trim_start_matches('\u{feff}')
            .lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .map(|(_, v)| v.trim().trim_matches(['"', char::from(39)]))
    }
    pub(crate) fn temporary(&mut self, key: &'static str, value: String) {
        self.temporary.insert(key, value);
    }
    #[cfg(windows)]
    pub(crate) fn set_vault_value(&mut self, key: &'static str, value: String) {
        self.temporary(key, value);
        self.vault_keys.insert(key);
    }
    pub(crate) fn origin(&self, key: &str) -> &'static str {
        #[cfg(windows)]
        if self.vault_keys.contains(key) {
            return "windows_vault";
        }
        if self.temporary.contains_key(key) {
            return "temporary";
        }
        match (std::env::var(key).ok(), self.file_value(key)) {
            (Some(v), _) if !v.trim().is_empty() => "process",
            (Some(_), Some(v)) if !v.trim().is_empty() => "empty_process_shadows_file",
            (Some(_), _) => "empty_process",
            (None, Some(v)) if !v.trim().is_empty() => "file",
            (None, Some(_)) => "empty_file",
            _ => "missing",
        }
    }
    pub(crate) fn database(&self) -> PathBuf {
        if let Some(p) = self.get("SPACE_SAFETY_BASE_DB") {
            return p.into();
        }
        if let Some(dir) = self.get("SPACE_SAFETY_DATA_DIR") {
            return Path::new(&dir).join("spacesafety-base.sqlite");
        }
        if let Some(p) = self.get("SPACE_SAFETY_DB") {
            return p.into();
        }
        let current = PathBuf::from("data/spacesafety.sqlite");
        if !current.exists() && Path::new("data/catalogue.sqlite").is_file() {
            return "data/catalogue.sqlite".into();
        }
        current
    }
}
pub(crate) fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    db.execute_batch("PRAGMA query_only=ON;PRAGMA trusted_schema=OFF;")?;
    Ok(db)
}
fn count(db: &Connection, table: &str) -> Result<Option<i64>> {
    if !db.table_exists(None, table)? {
        return Ok(None);
    }
    Ok(Some(db.query_row(
        &format!("SELECT count(*) FROM {table}"),
        [],
        |r| r.get(0),
    )?))
}
#[derive(Default)]
struct Options<'a> {
    json: bool,
    verbose: bool,
    domain: Option<&'a str>,
}
impl<'a> Options<'a> {
    fn parse(health: bool, args: &'a [String]) -> Result<Self> {
        let mut out = Self::default();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            match arg.as_str(){
                "--json"=>out.json=true,
                "--verbose" if health=>out.verbose=true,
                "--domain" if !health&&out.domain.is_none()=>out.domain=Some(it.next().ok_or("missing domain")?),
                _=>return Err("expected data-health [--verbose] [--json] or data-inventory [--domain ID] [--json]".into())
            }
        }
        Ok(out)
    }
}
fn show(v: &Value) -> String {
    match v {
        Value::Null => "—".into(),
        Value::String(s) => s.clone(),
        _ => v.to_string(),
    }
}
pub fn run(cmd: &str, args: &[String]) -> Result<()> {
    let health = cmd == "data-health";
    let opts = Options::parse(health, args)?;
    let settings = Settings::load()?;
    let mut db = open(&settings.database())?;
    let tx = db.transaction()?;
    let now = store::now_ms()?;
    let report = if health {
        health::report(&tx, now, &settings)?
    } else {
        inventory::report(&tx, now, opts.domain)?
    };
    tx.commit()?;
    if opts.json {
        println!("{}", serde_json::to_string_pretty(&report)?)
    } else if health {
        health::print(&report, opts.verbose)
    } else {
        inventory::print(&report)
    }
    if !health && report["failed"] == true {
        return Err("inventory has missing or invalid data".into());
    }
    Ok(())
}
