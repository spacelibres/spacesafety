//! Classify the merged encounter once, regardless of NORAD ordering.
use super::{BTreeMap, Serialize};

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectKind {
    Payload,
    Debris,
    RocketBody,
    #[default]
    Unknown,
}
impl From<&str> for ObjectKind {
    fn from(value: &str) -> Self {
        match value {
            "PAY" => Self::Payload,
            "DEB" => Self::Debris,
            "R/B" => Self::RocketBody,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct EncounterGroup {
    /// Unordered pair in canonical kind order. Does not imply activity.
    pub kinds: [ObjectKind; 2],
    pub events: usize,
}

pub(super) fn groups(pairs: impl Iterator<Item = [ObjectKind; 2]>) -> Vec<EncounterGroup> {
    let mut counts = BTreeMap::new();
    for mut kinds in pairs {
        kinds.sort_unstable();
        *counts.entry(kinds).or_insert(0usize) += 1;
    }
    counts
        .into_iter()
        .map(|(kinds, events)| EncounterGroup { kinds, events })
        .collect()
}

#[derive(Default)]
pub(super) struct Classes(BTreeMap<u32, ObjectKind>);
impl Classes {
    pub(super) fn record(&mut self, id: u32, kind: &str) {
        self.0
            .entry(id)
            .and_modify(|v| *v = ObjectKind::Unknown)
            .or_insert_with(|| kind.into());
    }
    pub(super) fn pair(&self, ids: [u32; 2]) -> [ObjectKind; 2] {
        ids.map(|id| self.0.get(&id).copied().unwrap_or_default())
    }
}
