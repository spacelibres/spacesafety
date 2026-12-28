//! Read structured OMM snapshots only. No TLE, orbit summary or inferred values.
use super::*;
#[path = "gp_reference.rs"]
mod gp_reference;
pub use gp_reference::Conflict;
fn parameters(
    row: &rusqlite::Row<'_>,
    norad_id: u32,
    epoch: spacesafety_gp::chrono::DateTime<spacesafety_gp::chrono::Utc>,
) -> rusqlite::Result<MeanElements> {
    Ok(MeanElements {
        norad_id: norad_id.into(),
        epoch,
        mean_motion_rev_per_day: row.get(1)?,
        eccentricity: row.get(2)?,
        inclination_deg: row.get(3)?,
        raan_deg: row.get(4)?,
        arg_perigee_deg: row.get(5)?,
        mean_anomaly_deg: row.get(6)?,
        ephemeris_type: row.get(7)?,
        bstar: row.get(8)?,
    })
}
use rusqlite::Statement;
use serde::Serialize;
use spacesafety_gp::{EpochComparison, MeanElements, Orbit};

#[derive(Serialize)]
pub struct Evidence {
    pub state: &'static str,
    pub elements: Option<MeanElements>,
}
impl Evidence {
    fn reject(state: &'static str) -> Self {
        Self {
            state,
            elements: None,
        }
    }
}
#[derive(Serialize)]
pub struct Report {
    #[serde(rename = "space-track")]
    pub track: Evidence,
    pub spacebook: Evidence,
    pub selected_provider: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict: Option<Conflict>,
    pub reason: &'static str,
}
struct Source<'a> {
    statement: Option<Statement<'a>>,
    unavailable: &'static str,
    book: bool,
}
fn columns(db: &Connection, table: &str, required: &[&str]) -> Result<bool> {
    let schema = db.prepare(&format!("SELECT * FROM main.{table} LIMIT 0"))?;
    let names = schema.column_names();
    Ok(required.iter().all(|c| names.contains(c)))
}
impl<'a> Source<'a> {
    fn new(db: &'a Connection, book: bool) -> Result<Self> {
        let (table, key) = if book {
            ("sb_omm", "norad")
        } else {
            ("space_track_omm", "norad_id")
        };
        let missing = |unavailable| Self {
            statement: None,
            book,
            unavailable,
        };
        if !db.table_exists(None, table)? {
            return Ok(missing("missing_table"));
        }
        let cols = "epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar";
        let mut required = cols.split(',').collect::<Vec<_>>();
        required.push(key);
        if book {
            required.push("intl")
        }
        if !columns(db, table, &required)? {
            return Ok(missing("missing_column"));
        }
        let identity = if book {
            "intl"
        } else {
            if !db.table_exists(None, "space_track_gp")?
                || !columns(db, "space_track_gp", &["norad_id", "epoch"])?
            {
                return Ok(missing("missing_gp"));
            }
            "(SELECT CASE WHEN count(*)=1 THEN min(epoch) END FROM main.space_track_gp WHERE norad_id=?1)"
        };
        let statement = db.prepare(&format!(
            "SELECT {cols},{identity} FROM main.{table} WHERE {key}=?1 LIMIT 2"
        ))?;
        Ok(Self {
            statement: Some(statement),
            book,
            unavailable: "",
        })
    }
    fn read(&mut self, o: &fusion::Object) -> Result<Evidence> {
        let reject = |state| Ok(Evidence::reject(state));
        let Some(query) = &mut self.statement else {
            return reject(self.unavailable);
        };
        let mut rows = query.query([o.norad_id])?;
        let Some(row) = rows.next()? else {
            return reject("no_match");
        };
        let (provider, table) = if self.book {
            ("spacebook", "sb_catalogue")
        } else {
            ("space-track", "space_track_satcat")
        };
        if o.quarantine.contains_key(provider) {
            return reject("quarantined");
        }
        let Some(id) = o
            .records
            .iter()
            .find(|r| r.table == table)
            .and_then(|r| r.values.get("cospar_id"))
            .map(|s| s.trim())
            .filter(|s| fusion::complete_cospar(s))
        else {
            return reject("unconfirmed_identity");
        };
        if o.value("cospar_id") != Some(id) {
            return reject("identity_conflict");
        }
        let Ok(anchor) = row.get_ref(9)?.as_str() else {
            return reject(if self.book {
                "unconfirmed_identity"
            } else {
                "unpaired_gp"
            });
        };
        if self.book && anchor.trim() != id {
            return reject("identity_conflict");
        }
        let Ok(raw) = row.get_ref(0)?.as_str() else {
            return reject("invalid_epoch");
        };
        let Ok(epoch) =
            raw.parse::<spacesafety_gp::chrono::DateTime<spacesafety_gp::chrono::Utc>>()
        else {
            return reject("invalid_epoch");
        };
        if !self.book && anchor.parse().ok() != Some(epoch) {
            return reject("epoch_mismatch");
        }
        let Ok(e) = parameters(row, o.norad_id, epoch) else {
            return reject("invalid_elements");
        };
        if rows.next()?.is_some() {
            return reject("ambiguous");
        }
        if e.ephemeris_type != 0 {
            return reject("unsupported_ephemeris");
        }
        if Orbit::from_gp(&e).is_err() {
            return reject("invalid_elements");
        }
        Ok(Evidence {
            state: "available",
            elements: Some(e),
        })
    }
}
pub struct Reader<'a> {
    track: Source<'a>,
    book: Source<'a>,
    public: gp_reference::Public<'a>,
}
impl<'a> Reader<'a> {
    pub fn new(db: &'a Connection) -> Result<Self> {
        Ok(Self {
            track: Source::new(db, false)?,
            book: Source::new(db, true)?,
            public: gp_reference::Public::new(db),
        })
    }
    /// Read the public reference independently of provider selection.
    /// A matching reference cannot resolve a conflict by majority vote.
    pub fn public_reference(&mut self, o: &fusion::Object) -> Result<Evidence> {
        self.public.read(o)
    }
    pub fn read(&mut self, o: &fusion::Object) -> Result<Report> {
        let track = self.track.read(o)?;
        let spacebook = self.book.read(o)?;
        let (selected_provider, reason) = match (&track.elements, &spacebook.elements) {
            (None, None) => (None, "no_eligible_set"),
            _ if o.value("decay_date").is_some() => (None, "decay_reported"),
            (Some(_), None) => (Some("space-track"), "track_only"),
            (None, Some(_)) => (Some("spacebook"), "book_only"),
            (Some(a), Some(b)) => match a
                .compare_epoch(b)
                .map_err(|_| "inconsistent element pair")?
            {
                EpochComparison::Earlier => (Some("spacebook"), "book_newer"),
                EpochComparison::Later => (Some("space-track"), "track_newer"),
                EpochComparison::Identical => (Some("space-track"), "identical"),
                EpochComparison::Conflict => (None, "same_epoch_conflict"),
            },
        };
        let conflict = match (&track.elements, &spacebook.elements) {
            (Some(a), Some(b)) if reason == "same_epoch_conflict" => {
                Some(self.public.compare(o, a, b)?)
            }
            _ => None,
        };
        Ok(Report {
            conflict,
            track,
            spacebook,
            selected_provider,
            reason,
        })
    }
}
