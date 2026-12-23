//! Create one complete, immutable selection file without touching either source database.
use super::*;
use spacesafety_catalogue::query;
use std::collections::BTreeSet;

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let [flag, out, requests @ ..] = args else {
        return Err(USAGE.into());
    };
    if flag != "--out" || out.is_empty() || out.starts_with("--") {
        return Err(USAGE.into());
    }
    let db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    let tx = db.unchecked_transaction()?;
    create(&tx, Path::new(out), requests)
}
const USAGE: &str =
    "expected catalogue-preferences --out NEW_PATH NORAD FIELD TABLE [NORAD FIELD TABLE ...]";
pub(super) fn create(db: &Connection, out: &Path, requests: &[String]) -> Result<Value> {
    if requests.is_empty() || !requests.len().is_multiple_of(3) {
        return Err(USAGE.into());
    }
    vacant(out)?;
    let temp = tempfile::NamedTempFile::new_in(out.parent().unwrap_or(Path::new(".")))?;
    let mut file = Connection::open(temp.path())?;
    let tx = file.transaction()?;
    tx.execute_batch("CREATE TABLE wide_override(id INTEGER NOT NULL,field TEXT NOT NULL,source TEXT NOT NULL,PRIMARY KEY(id,field)) WITHOUT ROWID;")?;
    let mut ids = BTreeSet::new();
    for row in requests.as_chunks::<3>().0 {
        let id = row[0].parse::<u32>()?;
        let (key, table) = (&row[1], &row[2]);
        if !(1..=999999999).contains(&id)
            || !row[0].bytes().all(|b| b.is_ascii_digit())
            || !spacesafety::catalogue::CATALOGUE_FIELDS
                .iter()
                .any(|f| f.key == key && f.projection.is_some_and(|(t, _)| t == table))
        {
            return Err("invalid NORAD or unregistered field/table combination".into());
        }
        tx.execute(
            "INSERT INTO wide_override VALUES(?,?,?)",
            rusqlite::params![id, key, format!("table:{table}")],
        )?;
        ids.insert(id);
    }
    // Validate the joint decision. Individually valid choices may split an orbit.
    for &id in &ids {
        let result = query::find_filtered(db, Some(&tx), id, &|k| k != "gp_elements")?
            .ok_or("unknown catalogue object")?;
        if result["unused_preferences"] != json!({}) {
            return Err(format!("unavailable or incompatible selection for NORAD {id}").into());
        }
    }
    tx.commit()?;
    integrity(&file)?;
    drop(file);
    temp.as_file().sync_all()?;
    vacant(out)?;
    temp.persist_noclobber(out)?;
    Ok(json!({"objects":ids.len(),"applied":requests.len()/3}))
}
