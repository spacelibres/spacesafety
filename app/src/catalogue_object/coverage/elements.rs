//! Aggregate only. Reuse the exact identity checks and source reader used by lookup.
use super::super::query::elements::{Reader, Report};
use super::*;
use serde::Serialize;

#[derive(Default, Serialize)]
struct Group {
    objects: u64,
    selected: u64,
    reasons: BTreeMap<&'static str, u64>,
    #[serde(rename = "space-track")]
    track: BTreeMap<&'static str, u64>,
    spacebook: BTreeMap<&'static str, u64>,
}
impl Group {
    fn add(&mut self, r: &Report) {
        self.objects += 1;
        self.selected += u64::from(r.selected_provider.is_some());
        *self.reasons.entry(r.reason).or_default() += 1;
        *self.track.entry(r.track.state).or_default() += 1;
        *self.spacebook.entry(r.spacebook.state).or_default() += 1;
    }
}
fn audit(db: &Connection) -> Result<Value> {
    let mut reader = Reader::new(db)?;
    let mut all = Group::default();
    let mut leo = Group::default();
    scan_objects(
        db,
        Some(&mut |o, status| {
            let report = reader.read(o)?;
            all.add(&report);
            if status == LeoStatus::Included.code() {
                leo.add(&report)
            }
            Ok(())
        }),
        None,
        false,
    )?;
    Ok(json!({"all":all,"leo":leo,"satcat_present":db.table_exists(None,"ct_satcat")?}))
}
pub(crate) fn run() -> Result<Value> {
    let mut db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    let tx = db.transaction()?;
    let value = audit(&tx)?;
    tx.commit()?;
    Ok(value)
}
#[cfg(test)]
mod tests;
