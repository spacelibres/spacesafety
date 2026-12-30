//! Read-only LEO review. Public screening distances never become probabilities.
use crate::{LeoStatus, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use spacesafety::catalogue::{Heights, SatcatEntry};
use spacesafety_gp::chrono::{DateTime, Duration, SecondsFormat, Utc};
use std::collections::{BTreeMap, BTreeSet};
mod alerts;
mod windows;
pub use windows::{CdmGap, CdmWindows};
mod debris;
pub use debris::DebrisFamily;
pub mod feeds;
pub use alerts::{AlertClock, AlertClocks, SyncState};
mod encounters;
mod keeptrack;
mod layers;
pub use encounters::{EncounterGroup, ObjectKind};
pub use keeptrack::KeepTrackSummary;
pub use layers::{
    EncounterLayer, EncounterLayers, LayerSource, ParticipantCoverage, ParticipantEpochs,
    ParticipantGroup, encounter_layer,
};
mod pod;
mod recheck;
mod reentry;
mod screening;
mod solar;
pub use reentry::{TipChange, TipEncounters, TipPreview};
pub use screening::{ScreenEvidence, ScreenStatus};
pub use solar::{SolarFlux, XraySample};
mod supplement;
pub mod sweep;
pub use pod::PodValidation;
pub use recheck::{
    CrossCheck, Estimate, Gap, InputGap, LeoPositions, OrbitComparison, OrbitGroup,
    ParticipantPositions, PositionDifference, PositionPeak, operator_inputs,
};
pub use supplement::{FitDifference, FitSummary, OperatorCoverage};
#[cfg(test)]
mod tests;
type Time = DateTime<Utc>;
const DAY: i64 = 86_400_000;
#[derive(Debug, Default, Serialize, Clone)]
pub struct Band {
    /// Disjoint 24 h feed coverage by distributor, not independent observations.
    pub recent_providers: Option<RecentProviders>,
    /// Remaining objects outside recent_including_supgp. None without feeds.
    pub epoch_gaps: Option<EpochGaps>,
    pub lower_km: u32,
    pub objects: usize,
    pub debris: usize,
    pub rocket_bodies: usize,
    pub payloads: usize,
    pub unknown: usize,
    pub recent_elements: Option<usize>,
    pub recent_supgp_only: Option<usize>,
    pub recent_including_supgp: Option<usize>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct RecentProviders {
    pub celestrak_only: usize,
    pub space_track_only: usize,
    pub spacebook_only: usize,
    pub multiple: usize,
}
impl RecentProviders {
    fn record(&mut self, source: RecentProvider) {
        match source {
            RecentProvider::CelesTrakOnly => self.celestrak_only += 1,
            RecentProvider::SpaceTrackOnly => self.space_track_only += 1,
            RecentProvider::SpacebookOnly => self.spacebook_only += 1,
            RecentProvider::Multiple => self.multiple += 1,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RecentProvider {
    CelesTrakOnly,
    SpaceTrackOnly,
    SpacebookOnly,
    Multiple,
}
#[derive(Debug, Serialize, Clone)]
pub struct Approach {
    pub kinds: [ObjectKind; 2],
    pub ids: [u32; 2],
    pub names: [String; 2],
    pub tca: Time,
    pub issued: Option<Time>,
    pub miss_km: Option<f64>,
    pub pc: Option<f64>,
    pub emergency: bool,
    pub speed_km_s: Option<f64>,
    pub reports: usize,
    pub previous: Option<Revision>,
    /// Closest retained match preferred; a raw-only comparison is explicitly marked.
    pub matching_screen: Option<Screen>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen_evidence: Option<ScreenEvidence>,
    pub cross_check: CrossCheck,
    pub fit_differences: Vec<FitDifference>,
}
#[derive(Debug, Serialize, Clone)]
pub struct Revision {
    pub issued: Time,
    pub tca: Time,
    pub miss_km: Option<f64>,
    pub pc: Option<f64>,
}
#[derive(Debug, Serialize, Clone)]
pub struct Screen {
    pub tca: Time,
    pub miss_km: f64,
    pub speed_km_s: Option<f64>,
}
#[derive(Debug, Default, Serialize)]
pub struct IdentityCheck {
    pub matched: usize,
    pub conflict: usize,
    pub unresolved: usize,
}
/// Counts refer to distinct successful element pairs, not independent observations.
#[derive(Debug, Serialize, Clone, Default)]
pub struct FitCoverage {
    pub unavailable: usize,
    pub single: usize,
    pub multiple: usize,
    pub unlisted: usize,
}
#[derive(Debug, Serialize, Clone)]
pub struct Review {
    /// All merged CDMs before truncation. None when a comparison is unavailable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen_counts: Option<BTreeMap<ScreenStatus, usize>>,
    pub fit_coverage: FitCoverage,
    pub by_kind: Vec<EncounterGroup>,
    pub events: usize,
    pub pairs: usize,
    pub emergency_events: usize,
    pub without_pc: usize,
    pub issued_over_24h_ago: usize,
    pub within_24h: usize,
    pub earliest: Option<Approach>,
    pub shortlist: Vec<Approach>,
}
#[derive(Debug, Serialize)]
pub struct Reentry {
    pub norad: u32,
    pub predicted: Time,
    pub issued: Time,
    pub window_min: Option<f64>,
    pub conflicting: bool,
    pub previous: Option<TipChange>,
    pub cdm: Option<TipEncounters>,
    pub socrates: Option<TipEncounters>,
    pub local: Option<TipEncounters>,
}
#[derive(Debug, Serialize)]
pub struct Weather {
    pub age_days: i64,
    pub stale: bool,
    pub day: String,
    pub max_kp: f64,
    pub ap: Option<f64>,
}
#[derive(Debug, Serialize)]
pub struct Assessment {
    pub cdm_windows: Option<CdmWindows>,
    pub feed_summary: feeds::FeedSummary,
    pub debris_families: Vec<DebrisFamily>,
    pub feed_checks: Vec<feeds::FeedCheck>,
    pub keeptrack_summary: Option<KeepTrackSummary>,
    pub participant_coverage: ParticipantCoverage,
    pub participant_epochs: Option<ParticipantEpochs>,
    pub participant_positions: Option<ParticipantPositions>,
    pub encounter_layers: EncounterLayers,
    pub alert_clocks: AlertClocks,
    pub recent_including_supgp: Option<usize>,
    pub recent_supgp_only: Option<usize>,
    pub local_sweep: Option<sweep::Summary>,
    pub operator_coverage: Option<OperatorCoverage>,
    pub pod_validation: Vec<PodValidation>,
    pub as_of: Time,
    pub until: Time,
    pub population: Band,
    pub bands: Vec<Band>,
    pub fetched: BTreeMap<String, Time>,
    pub recent_by_source: BTreeMap<String, usize>,
    pub identities: BTreeMap<String, IdentityCheck>,
    pub cdm: Option<Review>,
    pub socrates_within_1km: Option<Review>,
    pub tip: Option<Vec<Reentry>>,
    pub last_observed: Option<Weather>,
    pub solar_xray: Option<SolarFlux>,
}
fn iso(t: Time) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}
fn finite(x: Option<f64>) -> Option<f64> {
    x.filter(|k| k.is_finite() && *k >= 0.)
}
type Objects = BTreeMap<u32, String>;
// Match the same NORAD number and complete international designator. Sites
// may share their upstream catalogue, so do not count votes or average states.
fn identities(db: &Connection, objects: &Objects) -> Result<BTreeMap<String, IdentityCheck>> {
    use spacesafety::catalogue::fusion::complete_cospar;
    let mut out = BTreeMap::new();
    for (key, table, id, designator) in [
        (
            "space-track-satcat",
            "space_track_satcat",
            "norad_id",
            "intl_des",
        ),
        ("public-spacebook-satcat", "sb_catalogue", "norad", "intl"),
        ("discos-objects", "discos_objects", "norad_id", "cospar_id"),
        (
            "keeptrack-catalogue",
            "keeptrack_object",
            "norad_id",
            "cospar_id",
        ),
    ] {
        if !db.table_exists(None, table)? {
            continue;
        }
        let mut q=db.prepare(&format!("SELECT c.norad,c.intl,s.{designator} FROM main.{table} s JOIN main.ct_satcat c ON c.norad=s.{id} WHERE c.norad BETWEEN 1 AND 999999999"))?;
        let mut rows = q.query([])?;
        let mut states = BTreeMap::new();
        while let Some(r) = rows.next()? {
            let n: u32 = r.get(0)?;
            if !objects.contains_key(&n) {
                continue;
            }
            let a = r
                .get_ref(1)?
                .as_str_or_null()?
                .filter(|s| complete_cospar(s));
            let b = r
                .get_ref(2)?
                .as_str_or_null()?
                .filter(|s| complete_cospar(s));
            let matched = a.zip(b).map(|(x, y)| x == y);
            if states.insert(n, matched).is_some() {
                states.insert(n, None);
            }
        }
        let matched = states.values().filter(|s| **s == Some(true)).count();
        let conflict = states.values().filter(|s| **s == Some(false)).count();
        out.insert(
            key.into(),
            IdentityCheck {
                matched,
                conflict,
                unresolved: objects.len() - matched - conflict,
            },
        );
    }
    Ok(out)
}
#[derive(Debug, Default, Serialize, Clone)]
pub struct EpochGaps {
    pub over_24_to_72h: usize,
    pub over_72h: usize,
    pub unavailable: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EpochAge {
    Recent,
    Delayed,
    Old,
    Unavailable,
}

#[derive(Default)]
struct Coverage {
    sets: BTreeMap<String, BTreeSet<u32>>,
    ages: BTreeMap<u32, EpochAge>,
}
impl Coverage {
    fn provider(&self, id: u32, supplemental: bool) -> Option<RecentProvider> {
        let has = |key: &str| self.sets.get(key).is_some_and(|ids| ids.contains(&id));
        match (
            supplemental || has("gp"),
            has("space-track"),
            has("spacebook-omm"),
        ) {
            (false, false, false) => None,
            (true, false, false) => Some(RecentProvider::CelesTrakOnly),
            (false, true, false) => Some(RecentProvider::SpaceTrackOnly),
            (false, false, true) => Some(RecentProvider::SpacebookOnly),
            _ => Some(RecentProvider::Multiple),
        }
    }
    fn age(&self, id: u32, supplemental: bool) -> EpochAge {
        if supplemental {
            EpochAge::Recent
        } else {
            self.ages.get(&id).copied().unwrap_or(EpochAge::Unavailable)
        }
    }
}
impl Band {
    fn add(
        &mut self,
        kind: &str,
        age: EpochAge,
        supplemental: bool,
        provider: Option<RecentProvider>,
    ) {
        if let (Some(counts), Some(source)) = (&mut self.recent_providers, provider) {
            counts.record(source);
        }
        let recent = age == EpochAge::Recent;
        if let Some(gaps) = &mut self.epoch_gaps {
            match if supplemental { EpochAge::Recent } else { age } {
                EpochAge::Recent => {}
                EpochAge::Delayed => gaps.over_24_to_72h += 1,
                EpochAge::Old => gaps.over_72h += 1,
                EpochAge::Unavailable => gaps.unavailable += 1,
            }
        }
        if let Some(n) = &mut self.recent_supgp_only {
            *n += usize::from(supplemental && !recent);
        }
        if let Some(n) = &mut self.recent_including_supgp {
            *n += usize::from(recent || supplemental);
        }
        self.objects += 1;
        match ObjectKind::from(kind) {
            ObjectKind::Payload => self.payloads += 1,
            ObjectKind::Debris => self.debris += 1,
            ObjectKind::RocketBody => self.rocket_bodies += 1,
            _ => self.unknown += 1,
        }
        if let Some(n) = &mut self.recent_elements {
            *n += usize::from(recent)
        }
    }
}
fn coverage(db: &Connection, at: Time) -> Result<Coverage> {
    let mut result = Coverage::default();
    let debris: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='view' AND name='ct_all_gp')",
        [],
        |r| r.get(0),
    )?;
    for (table, id, source) in [
        ("space_track_omm", "norad_id", "space-track"),
        ("sb_omm", "norad", "spacebook-omm"),
        ("ct_gp", "norad", "gp"),
    ] {
        if !db.table_exists(None, table)? {
            continue;
        }
        let table = if table == "ct_gp" && debris {
            "ct_all_gp"
        } else {
            table
        };
        let mut q = db.prepare(&format!(
            "SELECT {id},epoch FROM main.{table} WHERE {id} BETWEEN 1 AND 999999999"
        ))?;
        let mut rows = q.query([])?;
        let mut set = BTreeSet::new();
        while let Some(r) = rows.next()? {
            if let Some(t) = r
                .get_ref(1)?
                .as_str_or_null()?
                .and_then(|s| s.parse::<Time>().ok())
                && t <= at
            {
                let id = r.get::<_, u32>(0)?;
                let age = if t >= at - Duration::days(1) {
                    set.insert(id);
                    EpochAge::Recent
                } else if t >= at - Duration::days(3) {
                    EpochAge::Delayed
                } else {
                    EpochAge::Old
                };
                let best = result.ages.entry(id).or_insert(age);
                *best = (*best).min(age);
            }
        }
        result.sets.insert(source.to_owned(), set);
    }
    Ok(result)
}
fn stamps(db: &Connection, at: Time) -> Result<BTreeMap<String, Time>> {
    let mut out = BTreeMap::new();
    if db.table_exists(None, "public_sync")? {
        let mut q=db.prepare("SELECT feed,received FROM public_sync WHERE received IS NOT NULL AND (feed IN ('socrates','satcat','gp','spacebook-omm') OR feed LIKE 'supgp-%')")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            if let Some(t) = Time::from_timestamp_millis(r.get(1)?)
                && t <= at
            {
                out.insert(r.get(0)?, t);
            }
        }
    }
    if db.table_exists(None, "source_fetches")? {
        let mut q=db.prepare(&format!("SELECT source_id,finished_at FROM source_fetches WHERE NOT ({}) AND source_id IN ('public-socrates','space-track-cdm-public','space-track-tip','space-track-gp','space-track-satcat','public-spacebook-satcat','discos-objects','keeptrack-catalogue') AND status IN ('ok','unchanged') AND typeof(finished_at)='text'",feeds::error_guard(db)?))?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            if let Ok(t) = r.get_ref(1)?.as_str()?.parse::<Time>()
                && t <= at
            {
                let key = r.get_ref(0)?.as_str()?;
                let key = if key == "public-socrates" {
                    "socrates"
                } else {
                    key
                };
                out.entry(key.to_owned())
                    .and_modify(|old| *old = (*old).max(t))
                    .or_insert(t);
            }
        }
    }
    Ok(out)
}
fn inventory(
    db: &Connection,
    mut add: impl FnMut(u32, &str, f64, f64),
) -> Result<(Objects, encounters::Classes)> {
    let mut objects = Objects::new();
    let mut classes = encounters::Classes::default();
    let mut q=db.prepare("SELECT norad,name,kind,center,orbit_type,decay,perigee,apogee FROM main.ct_satcat WHERE typeof(norad)='integer' AND norad BETWEEN 1 AND 999999999")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let text = |i: usize| -> rusqlite::Result<&str> {
            Ok(r.get_ref(i)?.as_str_or_null()?.unwrap_or_default())
        };
        classes.record(r.get(0)?, text(2)?);
        let Some((p, a)) = r.get::<_, Option<f64>>(6)?.zip(r.get::<_, Option<f64>>(7)?) else {
            continue;
        };
        let e = SatcatEntry {
            name: text(1)?,
            kind: text(2)?,
            center: text(3)?,
            orbit_type: text(4)?,
            decay_date: text(5)?,
            heights: Some(Heights {
                perigee_km: p,
                apogee_km: a,
            }),
        };
        if e.leo_status() != LeoStatus::Included {
            continue;
        }
        let id = r.get::<_, u32>(0)?;
        if objects
            .insert(id, e.name.chars().take(80).collect())
            .is_some()
        {
            return Err("duplicate SATCAT identity".into());
        }
        add(id, e.kind, p, a);
    }
    if objects.is_empty() {
        return Err("no LEO catalogue".into());
    }
    Ok((objects, classes))
}
fn band_index(perigee: f64, apogee: f64) -> usize {
    ((perigee + apogee) / 200.).floor() as usize
}
/// SATCAT mean altitude, [lower_km, lower_km + 100). Only public LEO identifiers.
pub fn band_members(db: &Connection, lower_km: u32) -> Result<Vec<u32>> {
    if lower_km >= 2000 || !lower_km.is_multiple_of(100) {
        return Err("invalid LEO altitude band".into());
    }
    let mut members = Vec::new();
    inventory(db, |id, _, p, a| {
        if band_index(p, a) == (lower_km / 100) as usize {
            members.push(id)
        }
    })?;
    members.sort_unstable();
    Ok(members)
}
/// Restrict public band members to one epoch class, using the same UTC as read.
pub fn band_by_age(db: &Connection, lower_km: u32, at_ms: i64, age: EpochAge) -> Result<Vec<u32>> {
    filter_band(db, lower_km, at_ms, |gp, id, extra| {
        gp.age(id, extra) == age
    })
}
/// Only public SATCAT identifiers. Multiple feeds may share upstream elements.
pub fn band_by_provider(
    db: &Connection,
    lower_km: u32,
    at_ms: i64,
    source: RecentProvider,
) -> Result<Vec<u32>> {
    filter_band(db, lower_km, at_ms, |gp, id, extra| {
        gp.provider(id, extra) == Some(source)
    })
}
fn filter_band(
    db: &Connection,
    lower_km: u32,
    at_ms: i64,
    matches: impl Fn(&Coverage, u32, bool) -> bool,
) -> Result<Vec<u32>> {
    let at = assessment_time(at_ms)?;
    let mut ids = band_members(db, lower_km)?;
    let gp = coverage(db, at)?;
    let fits = if db.table_exists(None, "ct_supgp")? {
        Some(operator_inputs(db, at)?)
    } else {
        None
    };
    if gp.sets.is_empty() && fits.is_none() {
        return Err("epoch coverage unavailable".into());
    }
    ids.retain(|&id| matches(&gp, id, fits.as_ref().is_some_and(|s| s.contains_key(&id))));
    Ok(ids)
}
fn assessment_time(at_ms: i64) -> Result<Time> {
    Time::from_timestamp_millis(at_ms)
        .filter(|_| (0..=4102444800000).contains(&at_ms))
        .ok_or_else(|| "invalid assessment time".into())
}
// Read only the public reference projection. A marker may occur in many pairs.
fn analyst_names(
    db: &Connection,
    ids: impl IntoIterator<Item = u32>,
) -> Option<BTreeMap<u32, bool>> {
    let ids: BTreeSet<_> = ids.into_iter().collect();
    let mut labels = BTreeMap::new();
    let mut stmt = db
        .prepare("SELECT name FROM main.sb_reference WHERE norad_id=?1")
        .ok()?;
    for id in ids {
        let mut rows = stmt.query([id]).ok()?;
        while let Some(row) = rows.next().ok()? {
            let Some(name) = row.get_ref(0).ok()?.as_str_or_null().ok()? else {
                continue;
            };
            if name.trim().is_empty() || name.trim().eq_ignore_ascii_case("null") {
                continue;
            }
            let analyst = spacesafety::catalogue::fusion::is_analyst_name(name);
            *labels.entry(id).or_insert(false) |= analyst;
        }
    }
    Some(labels)
}

/// First-frame indicators and markers. Never interpret absent evidence as zero events.
#[derive(Debug, Serialize)]
pub struct ScenePreview {
    pub tip: Option<TipPreview>,
    pub tip_clock: Option<AlertClock>,
    pub last_observed: Option<Weather>,
    pub solar_xray: Option<SolarFlux>,
    /// Explicit Spacebook analyst labels among these markers. None if unavailable.
    pub spacebook_analyst_ids: Option<BTreeSet<u32>>,
    pub feed_summary: Option<feeds::FeedSummary>,
    pub as_of: Time,
    pub cdm_clock: AlertClock,
    pub cdm: Option<PreviewCounts>,
    pub marker_source: Option<MarkerSource>,
    pub marker_pairs: Vec<[u32; 2]>,
}
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MarkerSource {
    Cdm,
    Local,
}
#[derive(Debug, Serialize)]
pub struct PreviewCounts {
    pub within_24h: usize,
    pub events: usize,
    pub next_tca: Option<Time>,
    pub emergency_events: usize,
}
impl From<&Review> for PreviewCounts {
    fn from(r: &Review) -> Self {
        Self {
            within_24h: r.within_24h,
            events: r.events,
            next_tca: r.earliest.as_ref().map(|e| e.tca),
            emergency_events: r.emergency_events,
        }
    }
}

/// Use the same CDM selection and ranking as read(), without cross-fit or full coverage scans.
pub fn scene_preview(db: &Connection, at_ms: i64) -> Result<ScenePreview> {
    let at = assessment_time(at_ms)?;
    let (objects, classes) = inventory(db, |_, _, _, _| {})?;
    let fetched = stamps(db, at)?;
    let cdm_clock = alerts::cdm(db, at, &fetched)?;
    let review = ranked(
        db,
        &classes,
        &objects,
        at,
        at + Duration::hours(72),
        true,
        None,
    )?
    .filter(|events| !events.is_empty() || cdm_clock.confirmed.is_some())
    .map(|v| summarize(v, at, true));
    let cdm = review.as_ref().map(PreviewCounts::from);
    // Keep optional feeds isolated. Do not read encounter layers or fit orbits for TIP here.
    let tip_clock = alerts::tip(db, at, &fetched).ok();
    let tip = reentry::read(
        db,
        at,
        at + Duration::hours(72),
        &layers::Public {
            cdm: None,
            screens: None,
        },
        None,
        None,
        fetched.contains_key("space-track-tip"),
    )
    .ok()
    .flatten()
    .map(|rows| TipPreview::from_rows(&rows, at));
    let mut marker_pairs: Vec<_> = review
        .into_iter()
        .flat_map(|r| r.shortlist)
        .map(|e| e.ids)
        .collect();
    let marker_source = if !marker_pairs.is_empty() {
        Some(MarkerSource::Cdm)
    } else if let Some(batch) = sweep::read(db, at)? {
        marker_pairs.extend(batch.map_events.into_iter().map(|e| e.approach.ids));
        (!marker_pairs.is_empty()).then_some(MarkerSource::Local)
    } else {
        None
    };
    Ok(ScenePreview {
        tip,
        tip_clock,
        last_observed: weather(db, at).ok().flatten(),
        solar_xray: SolarFlux::read(db, at_ms).ok().flatten(),
        spacebook_analyst_ids: analyst_names(db, marker_pairs.iter().flatten().copied()).map(
            |names| {
                names
                    .into_iter()
                    .filter_map(|(id, flagged)| flagged.then_some(id))
                    .collect()
            },
        ),
        feed_summary: feeds::FeedCheck::read(db, at_ms)
            .ok()
            .map(|c| feeds::FeedSummary::collect(&c)),
        as_of: at,
        cdm_clock,
        cdm,
        marker_pairs,
        marker_source,
    })
}
/// Call inside one read transaction. The time window is (as_of, as_of + 72h].
pub fn read(db: &Connection, at_ms: i64) -> Result<Assessment> {
    let at = assessment_time(at_ms)?;
    let until = at + Duration::hours(72);
    let gp = coverage(db, at)?;
    let sets = &gp.sets;
    let supplement = if db.table_exists(None, "ct_supgp")? {
        Some(operator_inputs(db, at)?)
    } else {
        None
    };
    let mut population = Band {
        recent_providers: (!sets.is_empty() || supplement.is_some()).then(RecentProviders::default),
        epoch_gaps: (!sets.is_empty() || supplement.is_some()).then(EpochGaps::default),
        recent_supgp_only: supplement.as_ref().map(|_| 0),
        recent_including_supgp: (!sets.is_empty() || supplement.is_some()).then_some(0),
        recent_elements: (!sets.is_empty()).then_some(0),
        ..Default::default()
    };
    let mut bands: Vec<_> = (0..20)
        .map(|i| Band {
            lower_km: i * 100,
            ..population.clone()
        })
        .collect();
    let (objects, classes) = inventory(db, |id, kind, p, a| {
        let recent = gp.age(id, false);
        let supplemental = supplement.as_ref().is_some_and(|s| s.contains_key(&id));
        let provider = gp.provider(id, supplemental);
        population.add(kind, recent, supplemental, provider);
        bands[band_index(p, a)].add(kind, recent, supplemental, provider);
    })?;
    let recent_supgp_only = population.recent_supgp_only;
    let recent_including_supgp = population.recent_including_supgp;
    let fetched = stamps(db, at)?;
    let public = layers::Public::read(db, &classes, &objects, at, &fetched, None)?;
    let mut encounter_layers = public.layers();
    let mut local_sweep = sweep::read(db, at)?;
    encounter_layers.local = local_sweep.as_ref().map(EncounterLayer::local);
    let participant_coverage = ParticipantCoverage::collect(&encounter_layers);
    let age = |id| gp.age(id, supplement.as_ref().is_some_and(|s| s.contains_key(&id)));
    let cdm_windows = public
        .cdm
        .as_deref()
        .map(|events| CdmWindows::collect(events, at, age));
    let participant_epochs = recent_including_supgp.and_then(|_| {
        ParticipantEpochs::collect(&participant_coverage, age, |id| {
            gp.provider(id, supplement.as_ref().is_some_and(|s| s.contains_key(&id)))
        })
    });
    let participant_positions = participant_epochs
        .as_ref()
        .and_then(|_| participant_coverage.ids(ParticipantGroup::Distinct))
        .map(|ids| ParticipantPositions::collect(db, at, ids, supplement.as_ref()))
        .transpose()?;
    let mut recent_by_source: BTreeMap<String, usize> = gp
        .sets
        .into_iter()
        .map(|(k, s)| (k, s.iter().filter(|x| objects.contains_key(*x)).count()))
        .collect();
    if let Some(fits) = supplement {
        recent_by_source.insert(
            "supgp".into(),
            fits.keys().filter(|id| objects.contains_key(*id)).count(),
        );
    }
    let tip = reentry::read(
        db,
        at,
        until,
        &public,
        local_sweep.as_ref(),
        None,
        fetched.contains_key("space-track-tip"),
    )?;
    let (mut cdm, mut screens) = public.reviews(db, at)?;
    for review in [&mut cdm, &mut screens].into_iter().flatten() {
        recheck::populate(db, review, at)?;
    }
    let operator_coverage = supplement::compare(
        db,
        at,
        &objects,
        cdm.iter_mut().chain(screens.iter_mut()).collect(),
    )?;
    if let Some(s) = &mut local_sweep {
        recheck::local(db, s, at)?;
        for event in &mut s.map_events {
            event.kinds = classes.pair(event.approach.ids);
            event.names = event
                .approach
                .ids
                .map(|id| objects.get(&id).cloned().unwrap_or_default());
        }
        s.closest_kinds = s
            .map_events
            .iter()
            .take(s.closest.len())
            .map(|e| e.kinds)
            .collect();
        s.by_kind = Some(encounters::groups(s.map_events.iter().map(|e| e.kinds)));
    }
    let feed_checks = feeds::FeedCheck::read(db, at_ms)?;
    Ok(Assessment {
        cdm_windows,
        feed_summary: feeds::FeedSummary::collect(&feed_checks),
        debris_families: debris::read(db, &objects, &participant_coverage)?,
        feed_checks,
        keeptrack_summary: keeptrack::compare(db, at, &objects, fetched.get("socrates").copied())?,
        participant_coverage,
        participant_epochs,
        participant_positions,
        encounter_layers,
        alert_clocks: AlertClocks::read(db, at, &fetched)?,
        recent_including_supgp,
        recent_supgp_only,
        local_sweep,
        operator_coverage,
        pod_validation: pod::read(db, at)?,
        as_of: at,
        until,
        population,
        bands,
        recent_by_source,
        socrates_within_1km: screens,
        tip,
        fetched,
        identities: identities(db, &objects)?,
        cdm,
        last_observed: weather(db, at)?,
        solar_xray: SolarFlux::read(db, at_ms)?,
    })
}
/// Independent source counts for one NORAD ID. Absence is not clearance.
#[derive(Debug, Serialize)]
pub struct TargetReview {
    /// Spacebook designation only. None means no usable name, false is not identity confirmation.
    pub spacebook_analyst_id: Option<bool>,
    pub orbit_comparison: OrbitComparison,
    pub tip: Option<Vec<Reentry>>,
    pub last_observed: Option<Weather>,
    pub solar_xray: Option<SolarFlux>,
    pub norad: u32,
    pub as_of: Time,
    pub until: Time,
    pub alert_clocks: AlertClocks,
    pub cdm: Option<Review>,
    pub socrates_within_1km: Option<Review>,
    pub local: Option<TargetSweep>,
}
#[derive(Debug, Serialize)]
pub struct TargetSweep {
    pub start: Time,
    pub until: Time,
    pub events: Vec<sweep::Approach>,
    /// First ten target encounters by miss distance, keyed by pair and TCA.
    pub checks: Vec<sweep::PairReview>,
}
/// Call in one read transaction. Filter before ranking, never from global shortlists.
pub fn target_review(db: &Connection, at_ms: i64, norad: u32) -> Result<TargetReview> {
    if !(1..=999999999).contains(&norad) {
        return Err("invalid NORAD".into());
    }
    let at = Time::from_timestamp_millis(at_ms)
        .filter(|_| (0..=4102444800000).contains(&at_ms))
        .ok_or("invalid assessment time")?;
    let until = at + Duration::hours(72);
    let (objects, classes) = inventory(db, |_, _, _, _| {})?;
    let fetched = stamps(db, at)?;
    let public = layers::Public::read(db, &classes, &objects, at, &fetched, Some(norad))?;
    let batch = sweep::read(db, at)?;
    let tip = reentry::read(
        db,
        at,
        until,
        &public,
        batch.as_ref(),
        Some(norad),
        fetched.contains_key("space-track-tip"),
    )?;
    let (mut cdm, mut socrates_within_1km) = public.reviews(db, at)?;
    for review in cdm.iter_mut().chain(socrates_within_1km.iter_mut()) {
        recheck::populate(db, review, at)?;
    }
    let local = if let Some(mut batch) = batch {
        // The global top ten may contain no encounters for this object.
        batch.map_events.retain(|e| e.approach.ids.contains(&norad));
        let events = batch
            .map_events
            .iter()
            .map(|e| e.approach.clone())
            .collect();
        batch.map_events.truncate(10);
        recheck::local(db, &mut batch, at)?;
        let checks = batch
            .verification
            .ok_or("missing target verification")?
            .closest;
        Some(TargetSweep {
            start: batch.start,
            until: batch.until,
            events,
            checks,
        })
    } else {
        None
    };
    Ok(TargetReview {
        spacebook_analyst_id: analyst_names(db, [norad])
            .and_then(|names| names.get(&norad).copied()),
        orbit_comparison: OrbitComparison::read(db, at_ms, norad)?,
        tip,
        last_observed: weather(db, at)?,
        solar_xray: SolarFlux::read(db, at_ms)?,
        norad,
        as_of: at,
        until,
        alert_clocks: AlertClocks::read(db, at, &fetched)?,
        cdm,
        socrates_within_1km,
        local,
    })
}
fn ranked(
    db: &Connection,
    classes: &encounters::Classes,
    objects: &Objects,
    at: Time,
    until: Time,
    cdm: bool,
    target: Option<u32>,
) -> Result<Option<Vec<Approach>>> {
    let (table, sql) = if cdm {
        (
            "space_track_cdm_public",
            "SELECT sat1_norad,sat2_norad,tca,min_range_km,created,pc,emergency,NULL FROM space_track_cdm_public WHERE tca>=? AND tca<? ORDER BY tca,cdm_id",
        )
    } else {
        (
            "socrates_event",
            "SELECT norad1,norad2,tca,min_range_km,NULL,NULL,0,rel_speed_kms FROM socrates_event WHERE tca>=? AND tca<? AND min_range_km BETWEEN 0 AND 1 AND rel_speed_kms>=1 ORDER BY tca,rowid",
        )
    };
    if !db.table_exists(None, table)? {
        return Ok(None);
    }
    let mut q = db.prepare(sql)?;
    let mut rows = q.query(params![
        iso(at - Duration::minutes(11)),
        iso(until + Duration::minutes(11))
    ])?;
    let mut groups = BTreeMap::<[u32; 2], Vec<(Time, Approach)>>::new();
    while let Some(r) = rows.next()? {
        let id = |i: usize| {
            r.get_ref(i)
                .ok()?
                .as_i64()
                .ok()
                .filter(|v| (1..=999999999).contains(v))
                .map(|v| v as u32)
        };
        let Some((x, y)) = id(0).zip(id(1)) else {
            continue;
        };
        let ids = [x.min(y), x.max(y)];
        if x == y
            || target.is_some_and(|n| !ids.contains(&n))
            || !ids.iter().any(|id| objects.contains_key(id))
        {
            continue;
        }
        let Ok(tca) = r.get_ref(2)?.as_str()?.parse::<Time>() else {
            continue;
        };
        let issued = r
            .get_ref(4)?
            .as_str_or_null()?
            .and_then(|s| s.parse::<Time>().ok());
        if issued.is_some_and(|t| t > at) {
            continue;
        }
        let mut event = Approach {
            kinds: classes.pair(ids),
            ids,
            names: ids.map(|id| objects.get(&id).cloned().unwrap_or_default()),
            tca,
            issued,
            miss_km: finite(r.get(3)?),
            pc: finite(r.get(5)?).filter(|p| *p <= 1.),
            emergency: r.get(6)?,
            speed_km_s: finite(r.get(7)?),
            reports: 1,
            previous: None,
            matching_screen: None,
            screen_evidence: None,
            cross_check: CrossCheck::default(),
            fit_differences: Vec::new(),
        };
        let group = groups.entry(ids).or_default();
        if let Some((anchor, prev)) = group.last_mut()
            && (tca - *anchor).abs() <= Duration::minutes(10)
        {
            prev.reports += 1;
            if event.issued > prev.issued
                || (event.issued == prev.issued
                    && (event.emergency, event.pc) > (prev.emergency, prev.pc))
            {
                event.reports = prev.reports;
                event.previous = prev.previous.take();
                std::mem::swap(prev, &mut event);
            }
            if let Some(issued) = event.issued
                && event.issued < prev.issued
                && prev
                    .previous
                    .as_ref()
                    .is_none_or(|old| (issued, event.pc) > (old.issued, old.pc))
            {
                prev.previous = Some(Revision {
                    issued,
                    tca: event.tca,
                    miss_km: event.miss_km,
                    pc: event.pc,
                });
            }
        } else {
            group.push((tca, event));
        }
    }
    let mut list: Vec<_> = groups
        .into_values()
        .flatten()
        .map(|(_, e)| e)
        .filter(|e| e.tca > at && e.tca <= until)
        .collect();
    list.sort_by(|a, b| {
        b.emergency
            .cmp(&a.emergency)
            .then_with(|| (a.tca > at + Duration::days(1)).cmp(&(b.tca > at + Duration::days(1))))
            .then_with(|| {
                if cdm {
                    b.pc.partial_cmp(&a.pc).unwrap()
                } else {
                    a.miss_km.partial_cmp(&b.miss_km).unwrap()
                }
            })
            .then(a.tca.cmp(&b.tca))
    });
    Ok(Some(list))
}
fn summarize(mut list: Vec<Approach>, at: Time, cdm: bool) -> Review {
    let mut result = Review {
        screen_counts: None,
        fit_coverage: FitCoverage::default(),
        by_kind: encounters::groups(list.iter().map(|e| e.kinds)),
        events: list.len(),
        earliest: list.iter().min_by_key(|e| e.tca).cloned(),
        within_24h: list
            .iter()
            .filter(|e| e.tca <= at + Duration::days(1))
            .count(),
        pairs: list.iter().map(|v| v.ids).collect::<BTreeSet<_>>().len(),
        emergency_events: list.iter().filter(|v| v.emergency).count(),
        without_pc: list.iter().filter(|v| v.pc.is_none()).count(),
        issued_over_24h_ago: list
            .iter()
            .filter(|v| {
                v.issued
                    .is_some_and(|t| at.timestamp_millis() - t.timestamp_millis() >= DAY)
            })
            .count(),
        shortlist: vec![],
    };
    list.truncate(if cdm { 100 } else { 12 });
    result.shortlist = list;
    result
}
fn weather(db: &Connection, at: Time) -> Result<Option<Weather>> {
    if !db.table_exists(None, "space_weather")? || !db.table_exists(None, "environment_driver")? {
        return Ok(None);
    }
    let row=db.query_row("SELECT day,kp_json,ap_avg FROM space_weather JOIN environment_driver USING(day) WHERE day<? AND date(day,'+0 days')=day AND flux_quality='OBS' AND length(kp_json)<256 ORDER BY day DESC LIMIT 1",[at.date_naive().to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<f64>>(2)?))).optional()?;
    let Some((day, raw, ap)) = row else {
        return Ok(None);
    };
    let Ok(kp) = serde_json::from_str::<[i32; 8]>(&raw) else {
        return Ok(None);
    };
    if kp.iter().any(|k| !(0..=90).contains(k)) {
        return Ok(None);
    }
    let Ok(date) = day.parse::<spacesafety_gp::chrono::NaiveDate>() else {
        return Ok(None);
    };
    let age_days = (at.date_naive() - date).num_days();
    Ok(Some(Weather {
        age_days,
        stale: age_days > 2,
        day,
        max_kp: f64::from(kp.into_iter().max().unwrap()) / 10.,
        ap: finite(ap).filter(|v| *v >= 0.),
    }))
}
