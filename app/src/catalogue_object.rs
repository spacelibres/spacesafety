use crate::{Result, diagnostics, wide_build};
use serde_json::Value;
#[cfg(test)]
use {rusqlite::Connection, serde_json::json};
pub(crate) mod coverage;
use spacesafety_catalogue::query;
#[cfg(feature = "http")]
pub(crate) mod search;
pub(crate) fn source(provider: &str, key: &str, details: bool) -> Result<Value> {
    let db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    query::source::lookup_source(&db, provider, key, details)
}
use query::lookup;
#[cfg(feature = "http")]
pub(crate) use query::{find, find_filtered};
#[cfg(feature = "http")]
use spacesafety_catalogue::report;
pub(crate) fn run(args: &[String]) -> Result<Value> {
    let [raw] = args else {
        return Err("expected catalogue-object NORAD".into());
    };
    if !raw.bytes().all(|c| c.is_ascii_digit()) {
        return Err("invalid NORAD number".into());
    }
    let db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    let wide = preferences()?;
    lookup(&db, wide.as_ref(), raw.parse()?)
}

pub(crate) fn preferences() -> Result<Option<rusqlite::Connection>> {
    if let Some(p) = std::env::var_os("SPACE_SAFETY_PREFERENCES_DB") {
        let db = diagnostics::open(std::path::Path::new(&p))?;
        if !db.table_exists(Some("main"), "wide_override")? {
            return Err("missing wide_override".into());
        }
        return Ok(Some(db));
    }
    let path = wide_build::path();
    let wide = if path.try_exists()? || std::env::var_os("SPACE_SAFETY_WIDE_DB").is_some() {
        Some(diagnostics::open(&path)?)
    } else {
        None
    };
    Ok(wide)
}
#[cfg(test)]
mod tests;
