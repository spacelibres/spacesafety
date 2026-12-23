//! Same decision mapping for single-object reads and ordered scans.
use crate::{Result, fusion::Object};
use rusqlite::{Connection, Rows, Statement};
use std::collections::BTreeMap;
pub type Choices = BTreeMap<String, String>;

// Translate only equivalent fields. Legacy mass/HBR/area slots may mix meanings.
fn preference(key: &str, source: &str) -> Option<&'static str> {
    if let Some(table) = source.strip_prefix("table:") {
        return spacesafety::catalogue::CATALOGUE_FIELDS
            .iter()
            .find_map(|f| {
                let (t, _) = f.projection?;
                (t == table && f.key == key).then_some(t)
            });
    }
    match (source, key) {
        ("spacetrack", _) => Some("space_track_satcat"),
        ("discos", "decay_date") | ("keeptrack", "mass_kg") => None,
        ("discos", _) => Some("discos_objects"),
        ("keeptrack", _) => Some("keeptrack_object"),
        ("sbsup", _) => Some("satcat"),
        ("spacebook", "manufacturer" | "bus" | "dry_mass_kg" | "length_m") => {
            Some("object_launch_info")
        }
        ("spacebook", "ballistic_coefficient") => Some("object_physics"),
        ("spacebook", "name" | "cospar_id") => Some("sb_details"),
        _ => None,
    }
}

pub fn translate(choices: &Choices) -> Choices {
    choices
        .iter()
        .filter_map(|(key, source)| preference(key, source).map(|t| (key.clone(), t.to_owned())))
        .collect()
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PreferenceCounts {
    pub applied: u64,
    pub unused: u64,
    pub missing_object: u64,
    pub outside_scope: u64,
}
impl PreferenceCounts {
    pub(crate) fn observe(&mut self, choices: &Choices, object: &Object) {
        for key in choices.keys() {
            if object.fields.get(key.as_str()).is_some_and(|r| r.manual) {
                self.applied += 1
            } else {
                self.unused += 1
            }
        }
    }
}

pub(crate) fn statement(db: Option<&Connection>, single: bool) -> Result<Option<Statement<'_>>> {
    let Some(db) = db else { return Ok(None) };
    if !db.table_exists(Some("main"), "wide_override")? {
        return Ok(None);
    }
    let filter = if single { "WHERE id=?1" } else { "" };
    Ok(Some(db.prepare(&format!(
        "SELECT id,field,source FROM main.wide_override {filter} ORDER BY id,field"
    ))?))
}

pub(crate) struct Cursor<'a> {
    rows: Option<Rows<'a>>,
    next: Option<(u32, String, String)>,
}
impl<'a> Cursor<'a> {
    pub fn new(rows: Option<Rows<'a>>) -> Result<Self> {
        let mut input = Self { rows, next: None };
        input.advance()?;
        Ok(input)
    }
    fn advance(&mut self) -> Result<()> {
        self.next = None;
        if let Some(rows) = &mut self.rows
            && let Some(row) = rows.next()?
        {
            let id: u32 = row.get(0)?;
            let key: String = row.get(1)?;
            let source: String = row.get(2)?;
            if !(1..=999999999).contains(&id)
                || key.is_empty()
                || key.len() > 128
                || source.is_empty()
                || source.len() > 128
            {
                return Err("invalid catalogue preference".into());
            }
            self.next = Some((id, key, source));
        }
        Ok(())
    }
    fn group(&mut self, id: u32) -> Result<Choices> {
        let mut choices = Choices::new();
        while self.next.as_ref().is_some_and(|r| r.0 == id) {
            let (_, key, source) = self.next.take().unwrap();
            if choices.len() >= 512 || choices.insert(key, source).is_some() {
                return Err("duplicate or excessive catalogue preferences".into());
            }
            self.advance()?;
        }
        Ok(choices)
    }
    pub fn take(&mut self, id: u32, counts: &mut PreferenceCounts) -> Result<Choices> {
        while let Some(n) = self.next.as_ref().map(|r| r.0).filter(|&n| n < id) {
            counts.missing_object += self.group(n)?.len() as u64;
        }
        self.group(id)
    }
}
pub fn choices(wide: Option<&Connection>, id: u32) -> Result<Choices> {
    let mut q = statement(wide, true)?;
    let rows = q.as_mut().map(|s| s.query([id])).transpose()?;
    Cursor::new(rows)?.group(id)
}
#[test]
fn precise_table_mapping_covers_registry() {
    let mut keys = std::collections::BTreeSet::new();
    for f in spacesafety::catalogue::CATALOGUE_FIELDS {
        if let Some((t, _)) = f.projection {
            assert_eq!(preference(f.key, &format!("table:{t}")), Some(t));
            keys.insert(f.key);
        }
    }
    assert_eq!(keys.len(), 112);
    assert_eq!(preference("mass_kg", "table:keeptrack_object"), None);
    assert_eq!(preference("decay_date", "table:discos_objects"), None);
    assert_eq!(preference("mass_kg", "keeptrack"), None);
}
