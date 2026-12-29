//! Complete encounter participants, independent of the presentation shortlist.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerSource {
    Cdm,
    Socrates,
    Matched,
    Local,
}

#[derive(Debug, Serialize)]
pub struct EncounterLayer {
    pub events: usize,
    pub objects: usize,
    /// Both participants in first-ranked order. Omit bulk IDs from MCP.
    #[serde(skip)]
    pub ids: Vec<u32>,
}
impl EncounterLayer {
    fn collect(pairs: impl Iterator<Item = [u32; 2]>) -> Self {
        let mut seen = BTreeSet::new();
        let mut ids = Vec::new();
        let mut events = 0;
        for pair in pairs {
            events += 1;
            ids.extend(pair.into_iter().filter(|id| seen.insert(*id)));
        }
        Self {
            events,
            objects: ids.len(),
            ids,
        }
    }
    pub(super) fn local(s: &sweep::Summary) -> Self {
        Self::collect(s.map_events.iter().map(|v| v.approach.ids))
    }
}
#[derive(Debug, Serialize)]
pub struct EncounterLayers {
    pub cdm: Option<EncounterLayer>,
    pub socrates: Option<EncounterLayer>,
    /// CDM events with at least one SOCRATES encounter in the same window.
    pub matched: Option<EncounterLayer>,
    pub local: Option<EncounterLayer>,
}

/// Thresholds count different input feeds, never repeated events or fitted orbits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParticipantGroup {
    Distinct,
    Shared,
    Triple,
}

/// NORAD membership across the available encounter windows. This is not
/// agreement on a pair, an epoch, or an independent detection.
#[derive(Debug, Serialize)]
pub struct ParticipantCoverage {
    pub sources: usize,
    pub distinct: Option<usize>,
    pub shared: Option<usize>,
    pub triple: Option<usize>,
    #[serde(skip)]
    members: BTreeMap<u32, u8>,
}

impl ParticipantCoverage {
    pub(super) fn collect(layers: &EncounterLayers) -> Self {
        let mut members = BTreeMap::<u32, u8>::new();
        let mut sources = 0;
        for (bit, layer) in [(1, &layers.cdm), (2, &layers.socrates), (4, &layers.local)] {
            if let Some(layer) = layer {
                sources += 1;
                for id in &layer.ids {
                    *members.entry(*id).or_default() |= bit;
                }
            }
        }
        let count = |n| {
            (sources >= n).then(|| {
                members
                    .values()
                    .filter(|mask| mask.count_ones() as usize >= n)
                    .count()
            })
        };
        Self {
            sources,
            distinct: (sources > 0).then_some(members.len()),
            shared: count(2),
            triple: count(3),
            members,
        }
    }

    /// Sorted unique participants. None means too few available sources.
    pub fn ids(&self, group: ParticipantGroup) -> Option<Vec<u32>> {
        let minimum = match group {
            ParticipantGroup::Distinct => 1,
            ParticipantGroup::Shared => 2,
            ParticipantGroup::Triple => 3,
        };
        (self.sources >= minimum).then(|| {
            self.members
                .iter()
                .filter_map(|(&id, &mask)| (mask.count_ones() as usize >= minimum).then_some(id))
                .collect()
        })
    }

    /// Use a single read transaction. No trajectory cross-fit is needed.
    pub fn read(db: &Connection, at_ms: i64) -> Result<Self> {
        let at = assessment_time(at_ms)?;
        let (objects, classes) = inventory(db, |_, _, _, _| {})?;
        let public = Public::read(db, &classes, &objects, at, &stamps(db, at)?, None)?;
        let mut layers = public.layers();
        layers.local = sweep::read(db, at)?.as_ref().map(EncounterLayer::local);
        Ok(Self::collect(&layers))
    }
}

pub(super) struct Public {
    pub(super) cdm: Option<Vec<Approach>>,
    pub(super) screens: Option<Vec<Approach>>,
}
impl Public {
    pub(super) fn read(
        db: &Connection,
        classes: &encounters::Classes,
        objects: &Objects,
        at: Time,
        fetched: &BTreeMap<String, Time>,
        target: Option<u32>,
    ) -> Result<Self> {
        let until = at + Duration::hours(72);
        let cdm = ranked(db, classes, objects, at, until, true, target)?
            .filter(|v| !v.is_empty() || fetched.contains_key("space-track-cdm-public"));
        let screens = ranked(db, classes, objects, at, until, false, target)?
            .filter(|v| !v.is_empty() || fetched.contains_key("socrates"));
        Ok(Self { cdm, screens })
    }
    pub(super) fn reviews(
        mut self,
        db: &Connection,
        at: Time,
    ) -> Result<(Option<Review>, Option<Review>)> {
        let counts = match (&mut self.cdm, &self.screens) {
            (Some(c), Some(s)) => Some(screening::compare(db, at, c, s)?),
            _ => None,
        };
        let cdm = self.cdm.map(|v| {
            let mut review = summarize(v, at, true);
            review.screen_counts = counts;
            review
        });
        Ok((cdm, self.screens.map(|v| summarize(v, at, false))))
    }
    fn matched(&self) -> Option<EncounterLayer> {
        let cdm = self.cdm.as_ref()?;
        let index = screening::Index::strict(self.screens.as_ref()?);
        Some(EncounterLayer::collect(
            cdm.iter()
                .filter(|e| index.nearest(e).is_some())
                .map(|e| e.ids),
        ))
    }
    pub(super) fn layers(&self) -> EncounterLayers {
        let layer = |v: &Vec<Approach>| EncounterLayer::collect(v.iter().map(|e| e.ids));
        EncounterLayers {
            cdm: self.cdm.as_ref().map(layer),
            socrates: self.screens.as_ref().map(layer),
            matched: self.matched(),
            local: None,
        }
    }
}

/// Read inside one transaction. None denotes unavailable evidence, not clearance.
pub fn encounter_layer(
    db: &Connection,
    at_ms: i64,
    source: LayerSource,
) -> Result<Option<EncounterLayer>> {
    let at = assessment_time(at_ms)?;
    if source == LayerSource::Local {
        return Ok(sweep::read(db, at)?.as_ref().map(EncounterLayer::local));
    }
    let (objects, classes) = inventory(db, |_, _, _, _| {})?;
    let data = Public::read(db, &classes, &objects, at, &stamps(db, at)?, None)?;
    Ok(match source {
        LayerSource::Matched => data.matched(),
        LayerSource::Cdm | LayerSource::Socrates => {
            let events = if source == LayerSource::Cdm {
                data.cdm
            } else {
                data.screens
            };
            events.map(|v| EncounterLayer::collect(v.into_iter().map(|e| e.ids)))
        }
        LayerSource::Local => unreachable!(),
    })
}
