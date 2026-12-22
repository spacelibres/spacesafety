//! Local propagation inputs only. No raw Spacebook documents, TLE lines or OCM.
use crate::{
    Result, diagnostics,
    public::{self, Source},
    schedule::Endpoint,
    store,
    utc::timestamp,
};
use rusqlite::{Connection, OpenFlags, Statement, params};
use serde::{
    Deserialize, Deserializer,
    de::{Error, SeqAccess, Visitor},
};
use serde_json::{Value, json};
use std::{
    fmt,
    io::{BufReader, Read},
};

pub(crate) const SCHEMA: &str =
    "CREATE TABLE IF NOT EXISTS sb_catalogue(norad INTEGER PRIMARY KEY,intl TEXT,decay TEXT);
CREATE TABLE IF NOT EXISTS sb_omm(norad INTEGER PRIMARY KEY,intl TEXT NOT NULL,epoch TEXT NOT NULL,
 motion REAL NOT NULL,eccentricity REAL NOT NULL,inclination REAL NOT NULL,raan REAL NOT NULL,
 argp REAL NOT NULL,anomaly REAL NOT NULL,ephemeris INTEGER NOT NULL,bstar REAL NOT NULL);";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalogue {
    norad_id: u32,
    intl_id: Option<String>,
    // Spacebook omits this key when unknown. Also check the independent CT record.
    decay_date: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
struct Omm {
    ccsds_omm_vers: String,
    center_name: String,
    ref_frame: String,
    time_system: String,
    mean_element_theory: String,
    ephemeris_type: String,
    classification_type: String,
    norad_cat_id: u32,
    object_id: String,
    epoch: String,
    mean_motion: f64,
    eccentricity: f64,
    inclination: f64,
    ra_of_asc_node: f64,
    arg_of_pericenter: f64,
    mean_anomaly: f64,
    bstar: f64,
}
fn identifier(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| b.is_ascii_graphic())
}
impl Omm {
    fn insert(self, q: &mut Statement<'_>) -> Result<()> {
        if self.ccsds_omm_vers != "3.0"
            || self.center_name != "EARTH"
            || self.ref_frame != "TEME"
            || self.time_system != "UTC"
            || self.mean_element_theory != "SGP4"
            || self.ephemeris_type != "0"
            || self.classification_type != "U"
            || self.norad_cat_id == 0
            || !identifier(&self.object_id)
            || !(0.0..1.0).contains(&self.eccentricity)
            || !(0.0..=180.0).contains(&self.inclination)
            || !(self.mean_motion > 0. && self.mean_motion <= 20.)
            || ![
                self.ra_of_asc_node,
                self.arg_of_pericenter,
                self.mean_anomaly,
            ]
            .iter()
            .all(|a| (0.0..360.0).contains(a))
            || !self.bstar.is_finite()
        {
            return Err("unsupported Spacebook OMM".into());
        }
        q.execute(params![
            self.norad_cat_id,
            self.object_id,
            timestamp(&self.epoch)?.0,
            self.mean_motion,
            self.eccentricity,
            self.inclination,
            self.ra_of_asc_node,
            self.arg_of_pericenter,
            self.mean_anomaly,
            0,
            self.bstar
        ])?;
        Ok(())
    }
}
struct Rows<'a> {
    db: &'a Connection,
    source: Source,
}
impl<'de> Visitor<'de> for Rows<'_> {
    type Value = usize;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Spacebook array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<usize, A::Error> {
        let mut count = 0;
        if self.source == Source::BookCat {
            let mut q = self
                .db
                .prepare("INSERT INTO temp.ss_incoming VALUES(?,?,?)")
                .map_err(Error::custom)?;
            while let Some(row) = seq.next_element::<Catalogue>()? {
                let intl = row.intl_id.filter(|s| !s.is_empty());
                if row.norad_id == 0 || intl.as_deref().is_some_and(|s| !identifier(s)) {
                    return Err(Error::custom("invalid identifier"));
                }
                let decay = row
                    .decay_date
                    .as_deref()
                    .map(timestamp)
                    .transpose()
                    .map_err(Error::custom)?
                    .map(|d| d.0);
                q.execute(params![row.norad_id, intl, decay])
                    .map_err(Error::custom)?;
                count += 1;
            }
        } else {
            let mut q = self
                .db
                .prepare("INSERT INTO temp.ss_incoming VALUES(?,?,?,?,?,?,?,?,?,?,?)")
                .map_err(Error::custom)?;
            while let Some(row) = seq.next_element::<Omm>()? {
                row.insert(&mut q).map_err(Error::custom)?;
                count += 1;
            }
        }
        Ok(count)
    }
}
pub(crate) fn stage(db: &mut Connection, source: Source, reader: &mut dyn Read) -> Result<usize> {
    let tx = db.transaction()?;
    let mut de = serde_json::Deserializer::from_reader(BufReader::with_capacity(65536, reader));
    let count = de.deserialize_seq(Rows { db: &tx, source })?;
    de.end()?;
    tx.commit()?;
    Ok(count)
}

pub(crate) fn available(db: &Connection) -> rusqlite::Result<bool> {
    Ok(db.table_exists(None, "ct_satcat")?
        && db.table_exists(None, "sb_catalogue")?
        && db.table_exists(None, "sb_omm")?)
}
pub fn run(args: &[String]) -> Result<()> {
    let live = match args {
        [flag] if flag == "--once" => true,
        [flag] if flag == "--status" => false,
        _ => return Err("expected sync-spacebook --status | --once".into()),
    };
    let path = diagnostics::Settings::load()?.database();
    let mut db = if live {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA cache_size=-4096;")?;
        public::prepare(&db)?;
        db.execute_batch(SCHEMA)?;
        db
    } else {
        diagnostics::open(&path)?
    };
    let mut report = json!({});
    let mut failed = false;
    for source in [Source::BookCat, Source::BookOmm] {
        let endpoint = Endpoint::Public(source);
        let plan = endpoint.plan(&db, store::now_ms()?)?;
        let result = if live && plan.status == "due" && !failed {
            public::poll(&mut db, source)?
        } else {
            Value::Null
        };
        failed |= live
            && (plan.status == "retry_later"
                || result["status"] == "failed"
                || result["status"] == "retry_later");
        let mut row = endpoint.plan(&db, store::now_ms()?)?.row(&db)?;
        row["result"] = result;
        report[source.key()] = row;
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    if failed {
        return Err("Spacebook refresh incomplete".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests;
