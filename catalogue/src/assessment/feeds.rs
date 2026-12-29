//! Public, fixed inventory. Never serialize database-supplied identifiers or errors.
use super::{
    AlertClock, BTreeMap, Connection, Result, Serialize, SyncState, Time, assessment_time,
};

#[test]
fn only_latest_unambiguous_publication_failure_is_exposed() {
    use PublicationFailure::*;
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE source_fetches(source_id,status,finished_at,error);
      INSERT INTO source_fetches VALUES
      ('space-track-gp','failed','2026-12-29T04:00:00Z','storage_failed'),
      ('space-track-gp','failed','2026-12-29T01:00:00Z','snapshot_rejected'),
      ('space-track-gp','failed','2026-12-29T02:00:00Z','storage_full'),
      ('space-track-gp','failed','2026-12-29T03:00:00Z','private-text'),
      ('space-track-gp','failed','2026-12-29T05:00:00Z','storage_full'),
      ('space-track-gp','failed','2026-12-29T05:00:00Z','snapshot_rejected'),
      ('space-track-gp','ok','2026-12-29T06:00:00Z',NULL);",
    )
    .unwrap();
    let at = |h| {
        FeedCheck::read(
            &db,
            format!("2026-12-29T0{h}:00:00Z")
                .parse::<Time>()
                .unwrap()
                .timestamp_millis(),
        )
        .unwrap()
        .into_iter()
        .find(|c| c.id == "space-track-gp")
        .unwrap()
    };
    assert_eq!(at(1).publication_failure, Some(SnapshotRejected));
    assert_eq!(at(2).publication_failure, Some(StorageFull));
    assert_eq!(at(3).publication_failure, None);
    assert_eq!(at(4).publication_failure, Some(StorageFailed));
    assert_eq!(at(5).publication_failure, None);
    assert_eq!(at(6).publication_failure, None);
    assert!(at(6).failure_after_confirmation.is_none());
}

#[test]
fn confirmation_boundaries_and_recovery() {
    let db = Connection::open_in_memory().unwrap();
    let at = "2026-12-29T12:00:00Z"
        .parse::<Time>()
        .unwrap()
        .timestamp_millis();
    assert!(
        FeedCheck::read(&db, at)
            .unwrap()
            .iter()
            .all(|c| c.state == SyncState::Unconfirmed)
    );
    db.execute_batch(
        "CREATE TABLE source_fetches(source_id,status,finished_at,error);
    INSERT INTO source_fetches VALUES
    ('space-track-cdm-public','ok','2026-12-29T08:00:00Z',NULL),
    ('space-track-cdm-public','unchanged','2026-12-29T09:00:00Z',NULL),
    ('space-track-cdm-public','ok','2026-12-29T10:00:00Z','hidden'),
    ('space-track-cdm-public','ok','2026-12-29T12:01:00Z',NULL),
    ('space-track-cdm-public','failed','malformed',NULL),
    ('public-radio','failed','2026-12-29T09:00:00Z',NULL),
    ('public-radio','ok','2026-12-29T11:30:00Z',NULL),
    ('private','ok','2026-12-29T10:00:00Z',NULL);
    CREATE TABLE data_sources(id,refresh_minutes);
    INSERT INTO data_sources VALUES ('public-radio',30);",
    )
    .unwrap();
    let checks = FeedCheck::read(&db, at).unwrap();
    let c = &checks[0];
    assert_eq!(c.state, SyncState::Current);
    assert_eq!(
        c.failure_after_confirmation.unwrap().timestamp_millis(),
        at - 7200000
    );
    assert_eq!(
        super::stamps(&db, assessment_time(at).unwrap()).unwrap()[c.id],
        c.confirmed.unwrap()
    );
    let radio = checks.iter().find(|c| c.id == "public-radio").unwrap();
    assert_eq!(radio.state, SyncState::Current);
    assert!(radio.failure_after_confirmation.is_none());
    assert!(!checks.iter().any(|c| c.id == "private"));
    assert_eq!(
        FeedCheck::read(&db, at + 1).unwrap()[0].state,
        SyncState::Stale
    );
    assert!(
        FeedCheck::read(&db, at + 60000).unwrap()[0]
            .failure_after_confirmation
            .is_none()
    );
}
/// Inputs for scene identity, state propagation, warnings and observations.
/// Optional formats and re-published summaries cannot mask an input outage.
const PRIMARY: &[&str] = &[
    "public-satcat",
    "public-gp",
    "space-track-gp",
    "public-spacebook-omm",
    "space-track-cdm-public",
    "public-socrates",
    "space-track-tip",
    "celestrak-sw-csv",
    "celestrak-eop-csv",
    "public-solar",
    "public-radio",
];

#[derive(Debug, Serialize)]
pub struct FeedSummary {
    pub total: usize,
    pub attention: usize,
    pub primary_total: usize,
    pub primary_attention: usize,
    pub primary_issues: Vec<&'static str>,
}

impl FeedCheck {
    pub fn primary(&self) -> bool {
        PRIMARY.contains(&self.id)
    }
    pub fn attention(&self) -> bool {
        self.state != SyncState::Current || self.failure_after_confirmation.is_some()
    }
}
impl FeedSummary {
    pub(super) fn collect(checks: &[FeedCheck]) -> Self {
        let primary_issues: Vec<_> = checks
            .iter()
            .filter(|c| c.primary() && c.attention())
            .map(|c| c.id)
            .collect();
        Self {
            total: checks.len(),
            attention: checks.iter().filter(|c| c.attention()).count(),
            primary_total: checks.iter().filter(|c| c.primary()).count(),
            primary_attention: primary_issues.len(),
            primary_issues,
        }
    }
}

#[test]
fn primary_and_optional_outages_are_separate() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE source_fetches(source_id,status,finished_at,error);")
        .unwrap();
    let now = "2026-12-29T12:00:00Z"
        .parse::<Time>()
        .unwrap()
        .timestamp_millis();
    let read = || FeedSummary::collect(&FeedCheck::read(&db, now).unwrap());
    assert_eq!(read().primary_attention, PRIMARY.len());
    for id in PRIMARY {
        db.execute(
            "INSERT INTO source_fetches VALUES (?1,'unchanged','2026-12-29T11:55:00Z',NULL)",
            [id],
        )
        .unwrap();
    }
    assert_eq!(read().primary_attention, 0);
    assert_eq!(read().attention, FEEDS.len() - PRIMARY.len());
    db.execute_batch(
        "INSERT INTO source_fetches VALUES
        ('public-gp','failed','2026-12-29T11:56:00Z',NULL),
        ('public-gp','failed','2026-12-29T11:57:00Z',NULL),
        ('public-solar','ok','2026-12-29T11:59:00Z','err'),
        ('public-socrates','failed','2026-12-29T12:01:00Z',NULL),
        ('private','failed','2026-12-29T11:59:00Z',NULL);",
    )
    .unwrap();
    assert_eq!(read().primary_issues, ["public-gp", "public-solar"]);
}

pub fn threshold(id: &str) -> i64 {
    if id.starts_with("space-track-cdm") {
        180
    } else if id.starts_with("space-track-gp")
        || id.starts_with("spacebook-xp")
        || matches!(id, "spacebook-omm-json" | "spacebook-omm-kvn")
    {
        300
    } else if id.starts_with("space-track-tip") {
        1560
    } else {
        match id {
            "public-radio" | "public-solar" => 10,
            "public-manifest" | "public-gp" => 240,
            "public-spacebook-omm" => 480,
            _ if id.ends_with("-debris") => 240,
            "public-socrates" => 960,
            _ => 1800,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedGroup {
    Safety,
    Orbit,
    SupGp,
    Catalogue,
    Environment,
    Population,
}

/// Public classifications only. Never expose arbitrary text from the ledger.
#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PublicationFailure {
    StorageFull,
    StorageFailed,
    SnapshotRejected,
}

/// Same-provider membership only. Never a claim of equal or independent orbits.
#[derive(Debug, Serialize)]
pub struct OrbitReference {
    pub objects: u32,
    pub json_objects: u32,
    pub shared: u32,
    pub json_received: Time,
}

#[derive(Debug, Serialize)]
pub struct FeedCheck {
    pub id: &'static str,
    pub label: &'static str,
    pub group: FeedGroup,
    pub confirmed: Option<Time>,
    pub failure_after_confirmation: Option<Time>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publication_failure: Option<PublicationFailure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orbit_reference: Option<OrbitReference>,
    pub limit_minutes: i64,
    pub state: SyncState,
}
const FEEDS: &[(&str, &str, FeedGroup)] = &[
    (
        "space-track-cdm-public",
        "Space-Track CDM",
        FeedGroup::Safety,
    ),
    ("public-socrates", "CelesTrak SOCRATES", FeedGroup::Safety),
    (
        "keeptrack-conjunctions",
        "KeepTrack SOCRATES",
        FeedGroup::Safety,
    ),
    ("space-track-tip", "Space-Track TIP", FeedGroup::Safety),
    ("space-track-decay", "Space-Track DECAY", FeedGroup::Safety),
    (
        "keeptrack-reentries",
        "KeepTrack Reentry",
        FeedGroup::Safety,
    ),
    (
        "discos-fragmentations",
        "ESA DISCOS Fragmentation",
        FeedGroup::Safety,
    ),
    ("space-track-gp", "Space-Track GP", FeedGroup::Orbit),
    ("public-gp", "CelesTrak GP", FeedGroup::Orbit),
    ("public-spacebook-omm", "Spacebook OMM", FeedGroup::Orbit),
    ("public-manifest", "Starlink Manifest", FeedGroup::Orbit),
    ("spacebook-entity-tle", "Spacebook TLE", FeedGroup::Orbit),
    ("spacebook-xp-tle", "Spacebook XP TLE", FeedGroup::Orbit),
    ("spacebook-omm-kvn", "Spacebook OMM KVN", FeedGroup::Orbit),
    ("spacebook-omm-xml", "Spacebook OMM XML", FeedGroup::Orbit),
    (
        "public-cosmos-2251-debris",
        "CelesTrak COSMOS-2251",
        FeedGroup::Orbit,
    ),
    (
        "public-fengyun-1c-debris",
        "CelesTrak FENGYUN-1C",
        FeedGroup::Orbit,
    ),
    (
        "public-iridium-33-debris",
        "CelesTrak IRIDIUM-33",
        FeedGroup::Orbit,
    ),
    ("public-supgp-ast", "SupGP AST", FeedGroup::SupGp),
    ("public-supgp-css", "SupGP CSS", FeedGroup::SupGp),
    ("public-supgp-eumetsat", "SupGP EUMETSAT", FeedGroup::SupGp),
    ("public-supgp-iridium", "SupGP IRIDIUM", FeedGroup::SupGp),
    ("public-supgp-iss", "SupGP ISS", FeedGroup::SupGp),
    ("public-supgp-kuiper", "SupGP KUIPER", FeedGroup::SupGp),
    ("public-supgp-oneweb", "SupGP ONEWEB", FeedGroup::SupGp),
    ("public-supgp-planet", "SupGP PLANET", FeedGroup::SupGp),
    ("public-supgp-starlink", "SupGP STARLINK", FeedGroup::SupGp),
    ("public-satcat", "CelesTrak SATCAT", FeedGroup::Catalogue),
    (
        "space-track-satcat",
        "Space-Track SATCAT",
        FeedGroup::Catalogue,
    ),
    ("discos-objects", "ESA DISCOS Objects", FeedGroup::Catalogue),
    (
        "keeptrack-catalogue",
        "KeepTrack Catalogue",
        FeedGroup::Catalogue,
    ),
    (
        "public-spacebook-satcat",
        "Spacebook SATCAT",
        FeedGroup::Catalogue,
    ),
    (
        "spacebook-satcat-csv",
        "Spacebook SATCAT CSV",
        FeedGroup::Catalogue,
    ),
    (
        "spacebook-satcat-details",
        "Spacebook Details",
        FeedGroup::Catalogue,
    ),
    (
        "spacebook-satcat-details-csv",
        "Spacebook Details CSV",
        FeedGroup::Catalogue,
    ),
    (
        "spacebook-satcat-supplemental",
        "Spacebook Supplemental",
        FeedGroup::Catalogue,
    ),
    ("public-solar", "GOES XRS", FeedGroup::Environment),
    ("public-radio", "SatNOGS", FeedGroup::Environment),
    ("celestrak-sw-csv", "CelesTrak SW", FeedGroup::Environment),
    ("celestrak-eop-csv", "CelesTrak EOP", FeedGroup::Environment),
    (
        "spacebook-spaceweather",
        "Spacebook SW",
        FeedGroup::Environment,
    ),
    ("spacebook-eop", "Spacebook EOP", FeedGroup::Environment),
    (
        "space-track-launch-site",
        "Space-Track Launch Site",
        FeedGroup::Population,
    ),
    (
        "space-track-boxscore",
        "Space-Track Boxscore",
        FeedGroup::Population,
    ),
    (
        "keeptrack-launches",
        "KeepTrack Launches",
        FeedGroup::Population,
    ),
    (
        "keeptrack-upcoming",
        "KeepTrack Upcoming",
        FeedGroup::Population,
    ),
    (
        "keeptrack-metrics",
        "KeepTrack Metrics",
        FeedGroup::Population,
    ),
];

pub(super) fn error_guard(db: &Connection) -> Result<&'static str> {
    Ok(
        if db
            .prepare("SELECT * FROM main.source_fetches LIMIT 0")?
            .column_names()
            .contains(&"error")
        {
            "coalesce(error,'')<>''"
        } else {
            "0"
        },
    )
}

impl FeedCheck {
    /// Latest completed checks at or before the requested instant. A snapshot alone
    /// is not evidence of a successful request. Use a read transaction for one view.
    pub fn read(db: &Connection, at_ms: i64) -> Result<Vec<Self>> {
        let at = assessment_time(at_ms)?;
        let mut checks = BTreeMap::new();
        for &(id, label, group) in FEEDS {
            checks.insert(
                id,
                Self {
                    id,
                    label,
                    group,
                    confirmed: None,
                    failure_after_confirmation: None,
                    publication_failure: None,
                    orbit_reference: None,
                    limit_minutes: threshold(id),
                    state: SyncState::Unconfirmed,
                },
            );
        }
        if db.table_exists(None, "data_sources")? {
            let q = db.prepare("SELECT * FROM main.data_sources LIMIT 0")?;
            if ["id", "refresh_minutes"]
                .iter()
                .all(|k| q.column_names().contains(k))
            {
                let mut q=db.prepare("SELECT id,refresh_minutes FROM main.data_sources WHERE id LIKE 'public-%' AND typeof(refresh_minutes)='integer'")?;
                let mut rows = q.query([])?;
                while let Some(r) = rows.next()? {
                    if let Some(c) = checks.get_mut(r.get_ref(0)?.as_str()?) {
                        let interval: i64 = r.get(1)?;
                        if (1..=525600).contains(&interval) {
                            c.limit_minutes = c.limit_minutes.max(interval);
                        }
                    }
                }
            }
        }
        if db.table_exists(None, "source_fetches")? {
            let guard = error_guard(db)?;
            let kind = if guard == "0" {
                "NULL"
            } else {
                "CASE error WHEN 'storage_full' THEN 1 WHEN 'storage_failed' THEN 2 WHEN 'snapshot_rejected' THEN 3 END"
            };
            let mut q=db.prepare(&format!("SELECT source_id,finished_at,status='failed' OR ({guard}),{kind} FROM main.source_fetches WHERE status IN ('ok','unchanged','failed') AND typeof(finished_at)='text' AND typeof(source_id)='text'"))?;
            let mut rows = q.query([])?;
            while let Some(r) = rows.next()? {
                if let Some(c) = checks.get_mut(r.get_ref(0)?.as_str()?)
                    && let Ok(t) = r.get_ref(1)?.as_str()?.parse::<Time>()
                    && t <= at
                {
                    if r.get(2)? {
                        let reason = match r.get::<_, Option<i64>>(3)? {
                            Some(1) => Some(PublicationFailure::StorageFull),
                            Some(2) => Some(PublicationFailure::StorageFailed),
                            Some(3) => Some(PublicationFailure::SnapshotRejected),
                            _ => None,
                        };
                        if c.failure_after_confirmation < Some(t) {
                            c.failure_after_confirmation = Some(t);
                            c.publication_failure = reason;
                        } else if c.failure_after_confirmation == Some(t)
                            && c.publication_failure != reason
                        {
                            // Tied conflicting records cannot establish one cause.
                            c.publication_failure = None;
                        }
                    } else {
                        c.confirmed = c.confirmed.max(Some(t));
                    }
                }
            }
        }
        if db.table_exists(None, "orbit_reference")? && db.table_exists(None, "source_fetches")? {
            let mut q=db.prepare("SELECT r.source_id,f.finished_at,r.objects,r.json_objects,r.shared,r.json_received
                FROM main.orbit_reference r JOIN main.source_fetches f ON f.id=r.fetch_id AND f.source_id=r.source_id
                WHERE f.status='ok' AND f.path IS NULL AND f.records=r.objects AND r.shared IS NOT NULL
                AND r.source_id IN ('spacebook-omm-kvn','spacebook-omm-xml','spacebook-entity-tle','spacebook-xp-tle')")?;
            let mut rows = q.query([])?;
            while let Some(r) = rows.next()? {
                if let Some(c) = checks.get_mut(r.get_ref(0)?.as_str()?)
                    && let Ok(time) = r.get_ref(1)?.as_str()?.parse::<Time>()
                    && Some(time) == c.confirmed
                    && let (Ok(objects), Ok(json_objects), Ok(shared), Ok(ms)) = (
                        r.get::<_, u32>(2),
                        r.get::<_, u32>(3),
                        r.get::<_, u32>(4),
                        r.get::<_, i64>(5),
                    )
                    && objects > 0
                    && json_objects > 0
                    && shared <= objects.min(json_objects)
                    && ms > 0
                    && let Some(json_received) = Time::from_timestamp_millis(ms)
                    && json_received <= time
                {
                    c.orbit_reference = Some(OrbitReference {
                        objects,
                        json_objects,
                        shared,
                        json_received,
                    });
                }
            }
        }
        Ok(FEEDS
            .iter()
            .map(|(id, _, _)| {
                let mut c = checks.remove(id).unwrap();
                if c.failure_after_confirmation <= c.confirmed {
                    c.failure_after_confirmation = None;
                    c.publication_failure = None;
                }
                c.state = AlertClock::new(at, c.confirmed, None, c.limit_minutes).state;
                c
            })
            .collect())
    }
}
