//! Identified low-orbit debris in published CelesTrak groups.
//! Launch prefixes alone never establish membership or an ESA event link.
use super::{
    BTreeSet, Connection, Objects, ParticipantCoverage, ParticipantGroup, Result, Serialize,
};

#[derive(Debug, Serialize)]
pub struct DebrisFamily {
    pub source: &'static str,
    pub name: &'static str,
    pub launch: &'static str,
    pub objects: usize,
    pub participants: Option<usize>,
    pub shared: Option<usize>,
    #[serde(skip)]
    pub ids: Vec<u32>,
    #[serde(skip)]
    pub participant_ids: Option<Vec<u32>>,
    #[serde(skip)]
    pub shared_ids: Option<Vec<u32>>,
}

pub(super) fn read(
    db: &Connection,
    leo: &Objects,
    coverage: &ParticipantCoverage,
) -> Result<Vec<DebrisFamily>> {
    let mut result = Vec::new();
    if !db
        .prepare("SELECT * FROM main.ct_satcat LIMIT 0")?
        .column_names()
        .contains(&"intl")
    {
        return Ok(result);
    }
    let members = coverage.ids(ParticipantGroup::Distinct);
    let shared = coverage.ids(ParticipantGroup::Shared);
    for (table, source, name, launch) in [
        (
            "ct_fengyun",
            "public-fengyun-1c-debris",
            "FENGYUN 1C",
            "1999-025",
        ),
        (
            "ct_iridium",
            "public-iridium-33-debris",
            "IRIDIUM 33",
            "1997-051",
        ),
        (
            "ct_cosmos",
            "public-cosmos-2251-debris",
            "COSMOS 2251",
            "1993-036",
        ),
    ] {
        if !db.table_exists(None, table)? {
            continue;
        }
        let mut q=db.prepare(&format!("SELECT d.norad,d.intl FROM main.{table} d JOIN main.ct_satcat s ON s.norad=d.norad AND s.intl=d.intl COLLATE BINARY WHERE s.kind='DEB' AND typeof(d.norad)='integer' AND d.norad BETWEEN 1 AND 999999999 AND typeof(d.intl)='text'"))?;
        let mut rows = q.query([])?;
        let mut ids = BTreeSet::new();
        while let Some(r) = rows.next()? {
            let id = r.get(0)?;
            if leo.contains_key(&id)
                && r.get_ref(1)?
                    .as_str()?
                    .strip_prefix(launch)
                    .is_some_and(|piece| {
                        (1..=3).contains(&piece.len())
                            && piece.bytes().all(|b| b.is_ascii_uppercase())
                    })
            {
                ids.insert(id);
            }
        }
        let ids: Vec<_> = ids.into_iter().collect();
        if ids.is_empty() {
            continue;
        }
        let intersect = |list: &Vec<u32>| {
            ids.iter()
                .copied()
                .filter(|id| list.binary_search(id).is_ok())
                .collect::<Vec<_>>()
        };
        let participant_ids = members.as_ref().map(intersect);
        let shared_ids = shared.as_ref().map(intersect);
        result.push(DebrisFamily {
            source,
            name,
            launch,
            objects: ids.len(),
            participants: participant_ids.as_ref().map(Vec::len),
            shared: shared_ids.as_ref().map(Vec::len),
            ids,
            participant_ids,
            shared_ids,
        });
    }
    Ok(result)
}
