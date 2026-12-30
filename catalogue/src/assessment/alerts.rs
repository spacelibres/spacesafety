//! Sync confirmation and the source's own issue time have different meanings.
use super::{BTreeMap, Connection, Duration, Result, Serialize, Time};

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    Unconfirmed,
    Stale,
    Current,
}

#[derive(Debug, Serialize)]
pub struct AlertClock {
    pub confirmed: Option<Time>,
    pub latest_issued: Option<Time>,
    pub limit_minutes: i64,
    pub state: SyncState,
}
impl AlertClock {
    pub(super) fn new(
        at: Time,
        confirmed: Option<Time>,
        latest_issued: Option<Time>,
        limit_minutes: i64,
    ) -> Self {
        let state = match confirmed {
            None => SyncState::Unconfirmed,
            Some(t) if at - t > Duration::minutes(limit_minutes) => SyncState::Stale,
            Some(_) => SyncState::Current,
        };
        Self {
            confirmed,
            latest_issued,
            limit_minutes,
            state,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AlertClocks {
    pub cdm: AlertClock,
    pub tip: AlertClock,
    pub socrates: AlertClock,
}
fn issued(db: &Connection, at: Time, table: &str, column: &str) -> Result<Option<Time>> {
    if !db.table_exists(None, table)? {
        return Ok(None);
    }
    let mut q = db.prepare(&format!(
        "SELECT {column} FROM main.{table} WHERE {column} IS NOT NULL ORDER BY {column} DESC"
    ))?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        if let Ok(s) = r.get_ref(0)?.as_str()
            && let Ok(t) = s.parse::<Time>()
            && t <= at
        {
            return Ok(Some(t));
        }
    }
    Ok(None)
}
pub(super) fn cdm(
    db: &Connection,
    at: Time,
    stamps: &BTreeMap<String, Time>,
) -> Result<AlertClock> {
    Ok(AlertClock::new(
        at,
        stamps.get("space-track-cdm-public").copied(),
        issued(db, at, "space_track_cdm_public", "created")?,
        180,
    ))
}
pub(super) fn tip(
    db: &Connection,
    at: Time,
    stamps: &BTreeMap<String, Time>,
) -> Result<AlertClock> {
    Ok(AlertClock::new(
        at,
        stamps.get("space-track-tip").copied(),
        issued(db, at, "space_track_tip", "msg_epoch")?,
        1560,
    ))
}
impl AlertClocks {
    pub(super) fn read(db: &Connection, at: Time, stamps: &BTreeMap<String, Time>) -> Result<Self> {
        let get = |k: &str| stamps.get(k).copied();
        Ok(Self {
            cdm: cdm(db, at, stamps)?,
            tip: tip(db, at, stamps)?,
            socrates: AlertClock::new(at, get("socrates"), None, 960),
        })
    }
}
