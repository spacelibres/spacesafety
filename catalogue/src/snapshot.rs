use crate::{
    LeoStatus, Result, fusion, query,
    report::{Fields, tables},
};
use rusqlite::{Connection, OpenFlags, Rows};
use serde_json::{Value, json};
use spacesafety::catalogue::{Heights, SatcatEntry, fusion::Record};
use std::{collections::BTreeMap, ops::ControlFlow, path::Path};
#[path = "scan.rs"]
mod scan;

/// Owned typed evidence from one read snapshot.
pub struct Target {
    pub object: fusion::Object,
    pub elements: Option<query::elements::Report>,
}

pub struct Catalogue(Connection);
impl Catalogue {
    /// Opens an existing catalogue without write or create permissions.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch("PRAGMA query_only=ON;PRAGMA trusted_schema=OFF;")?;
        Ok(Self(db))
    }
    /// Fetch only this NORAD, without serializing the object.
    pub fn get(&self, norad_id: u32, elements: bool) -> Result<Option<Target>> {
        Ok(
            query::resolve(&self.0, None, norad_id, &|k| elements && k == "gp_elements")?.map(
                |r| Target {
                    object: r.object,
                    elements: r.gp,
                },
            ),
        )
    }
    /// Same base evidence as the CLI, without separately configured wide overrides.
    pub fn find(&self, norad_id: u32) -> Result<Option<Value>> {
        query::find(&self.0, None, norad_id)
    }
    /// Visit objects in ascending NORAD order in one read transaction.
    pub fn visit(
        &self,
        options: Options,
        visitor: impl FnMut(Entry<'_>) -> Result<ControlFlow<()>>,
    ) -> Result<Summary> {
        scan_snapshot(&self.0, options, visitor)
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    #[default]
    All,
    Leo,
    /// Only historical zero-ID rows linked by confirmed identity.
    Linked,
}
#[derive(Default, Clone, Copy, Debug)]
pub struct Options {
    pub scope: Scope,
    pub elements: bool,
}
pub type Columns = BTreeMap<&'static str, Vec<(&'static str, &'static str)>>;
pub struct Entry<'a> {
    pub object: &'a fusion::Object,
    pub classification: Option<LeoStatus>,
    pub linked_cospar: Option<&'a str>,
    pub columns: &'a Columns,
    pub elements: Option<query::elements::Report>,
}
pub struct Summary {
    pub visited: u64,
    pub complete: bool,
    pub satcat_present: bool,
    /// Union membership before filtering. Partial when the visitor stopped.
    pub membership: BTreeMap<&'static str, u64>,
    pub satcat_only: BTreeMap<&'static str, u64>,
    pub tables: Value,
}

fn next_status(rows: &mut Rows<'_>) -> Result<Option<(u32, LeoStatus)>> {
    let Some(r) = rows.next()? else {
        return Ok(None);
    };
    let text = |i: usize| -> rusqlite::Result<&str> {
        Ok(r.get_ref(i)?
            .as_str_or_null()
            .map_err(|_| rusqlite::Error::InvalidQuery)?
            .unwrap_or_default())
    };
    let heights = r
        .get::<_, Option<f64>>(4)?
        .zip(r.get::<_, Option<f64>>(5)?)
        .map(|(perigee_km, apogee_km)| Heights {
            perigee_km,
            apogee_km,
        });
    let entry = SatcatEntry {
        center: text(1)?,
        orbit_type: text(2)?,
        decay_date: text(3)?,
        heights,
        ..Default::default()
    };
    Ok(Some((r.get(0)?, entry.leo_status())))
}

/// Reuses a caller's transaction when present. Returning Break stops immediately.
/// Per-source inventory is not corrected for provisional links on partial or LEO-only scans.
pub fn scan_snapshot(
    db: &Connection,
    options: Options,
    mut visitor: impl FnMut(Entry<'_>) -> Result<ControlFlow<()>>,
) -> Result<Summary> {
    let _read = db
        .is_autocommit()
        .then(|| db.unchecked_transaction())
        .transpose()?;
    if options.scope == Scope::Leo && !db.table_exists(None, "ct_satcat")? {
        return Err("LEO scan requires ct_satcat".into());
    }
    let mut reader = options
        .elements
        .then(|| query::elements::Reader::new(db))
        .transpose()?;
    let mut visited = 0;
    let mut complete = true;
    let mut inventory = json!({});
    let links = query::links::candidates(db, None)?;
    let defs = tables();
    let mut linked = 0u64;
    let mut linked_leo = 0u64;

    let mut plans = scan::plan(db, &mut inventory)?;
    let mut columns = BTreeMap::<_, Vec<_>>::new();
    for plan in &plans {
        for f in &plan.fields {
            columns
                .entry(f.key)
                .or_default()
                .push((f.provider(), f.projection.unwrap().0));
        }
    }
    let mut streams = plans
        .iter_mut()
        .map(scan::Plan::start)
        .collect::<Result<Vec<_>>>()?;
    let has_satcat = db.table_exists(None, "ct_satcat")?;
    let mut sat=db.prepare(if has_satcat{
        "SELECT norad,center,orbit_type,decay,perigee,apogee FROM main.ct_satcat WHERE typeof(norad)='integer' AND norad BETWEEN 1 AND 999999999 ORDER BY norad"
    }else{"SELECT NULL WHERE 0"})?;
    let mut sat_rows = sat.query([])?;
    let mut head = next_status(&mut sat_rows)?;

    let mut membership = BTreeMap::new();
    let mut outside = BTreeMap::new();
    let preferences = BTreeMap::new();
    let mut last = 0;
    while let Some(id) = streams
        .iter()
        .filter_map(|s| s.head.as_ref().map(|x| x.0))
        .chain(head.map(|x| x.0))
        .min()
    {
        if id <= last {
            return Err("duplicate SATCAT or unordered identifier".into());
        }
        last = id;
        let classification = if let Some((n, status)) = head
            && n == id
        {
            head = next_status(&mut sat_rows)?;
            Some(status)
        } else {
            None
        };
        let status = classification.map(LeoStatus::code).unwrap_or("no_satcat");
        let mut records = Vec::new();
        for stream in &mut streams {
            stream.collect_id(id, &mut records)?;
        }
        if records.is_empty() {
            *outside.entry(status).or_insert(0_u64) += 1;
            continue;
        }
        *membership.entry(status).or_insert(0_u64) += 1;
        if (options.scope == Scope::Linked && !links.contains_key(&id))
            || (options.scope == Scope::Leo && classification != Some(LeoStatus::Included))
        {
            continue;
        }
        let mut attached_key = None;
        let mut object = fusion::fuse(id, records, &preferences)?;
        if let Some(key) = links.get(&id) {
            let (combined, attached) =
                query::links::attach(db, object, key, &preferences, &defs["keeptrack_object"])?;
            object = combined;
            if attached {
                attached_key = Some(key.as_str());
                linked += 1;
                linked_leo += u64::from(status == LeoStatus::Included.code());
            }
        }

        if options.scope == Scope::Linked && attached_key.is_none() {
            continue;
        }
        let elements = reader.as_mut().map(|r| r.read(&object)).transpose()?;
        visited += 1;
        if visitor(Entry {
            object: &object,
            classification,
            linked_cospar: attached_key,
            columns: &columns,
            elements,
        })?
        .is_break()
        {
            complete = false;
            break;
        }
    }
    if complete
        && options.scope != Scope::Leo
        && let Some(raw) = inventory["keeptrack_object"]["unlinked_rows"].as_u64()
    {
        inventory["keeptrack_object"]["linked_by_cospar"] = json!(linked);
        inventory["keeptrack_object"]["linked_leo"] = json!(linked_leo);
        inventory["keeptrack_object"]["unlinked_rows"] =
            json!(raw.checked_sub(linked).ok_or("invalid identity count")?);
    }

    Ok(Summary {
        visited,
        complete,
        satcat_present: has_satcat,
        membership,
        satcat_only: outside,
        tables: inventory,
    })
}
