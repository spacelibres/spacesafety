//! Full Space-Track snapshots. Validate outside the main writer transaction.
use super::{
    Feed,
    events::Dataset,
    fault::{Field, Location},
};
use crate::{
    Result,
    field_audit::input::{Input, TRACK},
    public::Hashed,
};
use rusqlite::{Connection, Transaction, params};
use serde::{
    Deserializer,
    de::{Error, SeqAccess, Visitor},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use spacesafety_gp::{Elements, MeanElements, chrono::SecondsFormat};
use std::{
    fmt,
    io::{BufRead, BufReader, Read},
};

const GP: &str = "CREATE TABLE IF NOT EXISTS space_track_gp(norad_id INTEGER PRIMARY KEY,name TEXT NOT NULL,epoch TEXT NOT NULL,line1 TEXT NOT NULL,line2 TEXT NOT NULL,updated_at TEXT NOT NULL)";
const SATCAT: &str = include_str!("satcat.sql");
pub(super) struct Snapshot {
    feed: Feed,
    pub(super) count: usize,
    pub digest: String,
    pub(super) audit: Option<Input>,
}
impl Snapshot {
    pub fn read(db: &mut Connection, feed: Feed, reader: &mut dyn Read) -> Result<Self> {
        Self::read_special(db, feed, reader, false, false)
    }
    pub(super) fn read_special(
        db: &mut Connection,
        feed: Feed,
        reader: &mut dyn Read,
        export: bool,
        delta: bool,
    ) -> Result<Self> {
        let (schema, _, min) = match feed {
            Feed::Gp => (GP, "space_track_gp", 8000),
            Feed::Satcat => (SATCAT, "space_track_satcat", 60000),
            other => Dataset::for_feed(other)?.metadata(),
        };
        let create = schema
            .split(';')
            .next()
            .unwrap()
            .split_once('(')
            .ok_or("missing table columns")?
            .1;
        db.execute_batch(&format!(
            "DROP TABLE IF EXISTS temp.st_stage; DROP TABLE IF EXISTS temp.st_omm; CREATE TEMP TABLE st_stage({create}"
        ))?;
        let tx = db.transaction()?;
        let mut hashed = Hashed {
            reader,
            hash: Sha256::new(),
        };
        let mut input = BufReader::with_capacity(65536, &mut hashed);
        let mut audit = None;
        let count = if feed == Feed::Gp {
            while input
                .fill_buf()?
                .first()
                .is_some_and(u8::is_ascii_whitespace)
            {
                input.consume(1);
            }
            if input.fill_buf()?.first() == Some(&b'[') {
                super::omm::read(&tx, &mut input, export)?
            } else {
                if export {
                    return Err("expected OMM JSON".into());
                }
                read_gp(&tx, &mut input)?
            }
        } else {
            let mut parser = serde_json::Deserializer::from_reader(input);
            let n = if feed == Feed::Satcat {
                let stats = audit.insert(Input::new(TRACK));
                (&mut parser).deserialize_seq(Satcat(&tx, stats))?
            } else {
                Dataset::for_feed(feed)?.read(&tx, &mut parser)?
            };
            parser.end()?;
            n
        };
        if count < min && !(feed == Feed::Decay && delta) {
            return Err(Location::new(count, Field::SnapshotCount).into());
        }
        tx.commit()?;
        Ok(Self {
            feed,
            count,
            audit,
            digest: format!("{:x}", hashed.hash.finalize()),
        })
    }
    pub fn publish(&self, tx: &Transaction, at: &str) -> Result<usize> {
        let table = match self.feed {
            Feed::Gp => {
                tx.execute_batch(GP)?;
                if tx.query_row("SELECT coalesce((SELECT max(epoch) FROM space_track_gp)>(SELECT max(epoch) FROM temp.st_stage),0)",[],|r|r.get::<_,bool>(0))?{return Err("older GP snapshot".into())}
                "space_track_gp"
            }
            Feed::Satcat => {
                tx.execute_batch(SATCAT)?;
                crate::field_audit::input::extend_projection(
                    tx,
                    "space_track_satcat",
                    crate::field_audit::input::TRACK_EXTRA,
                )?;
                "space_track_satcat"
            }
            other => return Dataset::for_feed(other)?.publish(tx, self.count),
        };
        let before: i64 = tx.query_row(&format!("SELECT count(*) FROM main.{table}"), [], |r| {
            r.get(0)
        })?;
        if i64::try_from(self.count)? * 10 < before * 9 {
            return Err("excessive catalogue loss".into());
        }
        // Keep newer rows. updated_at tracks GP row changes, while source_fetches
        // records each successful confirmation even for an identical snapshot.
        if self.feed == Feed::Gp {
            tx.execute("DELETE FROM space_track_gp WHERE norad_id NOT IN (SELECT norad_id FROM temp.st_stage)",[])?;
            tx.execute("INSERT INTO space_track_gp SELECT norad_id,name,epoch,line1,line2,? FROM temp.st_stage WHERE true
            ON CONFLICT(norad_id) DO UPDATE SET name=excluded.name,epoch=excluded.epoch,line1=excluded.line1,line2=excluded.line2,updated_at=excluded.updated_at WHERE excluded.epoch>=space_track_gp.epoch
            AND (excluded.epoch,excluded.name,excluded.line1,excluded.line2)
            IS NOT (space_track_gp.epoch,space_track_gp.name,space_track_gp.line1,space_track_gp.line2)",[at])?;
            super::omm::publish(tx)?;
        } else {
            tx.execute("DELETE FROM space_track_satcat", [])?;
            tx.execute("INSERT INTO space_track_satcat(norad_id,intl_des,object_type,sat_name,country,launch,site,decay,period_min,inclination_deg,apogee_km,perigee_km,rcs_value,rcs_size,current,comment,comment_code,file_ref,launch_year,launch_num,launch_piece,updated_at,object_name,object_id,object_number)
                SELECT norad_id,intl_des,object_type,sat_name,country,launch,site,decay,period_min,inclination_deg,apogee_km,perigee_km,rcs_value,rcs_size,current,comment,comment_code,file_ref,launch_year,launch_num,launch_piece,?,object_name,object_id,object_number FROM temp.st_stage",[at])?;
        }
        let n: i64 = tx.query_row(&format!("SELECT count(*) FROM main.{table}"), [], |r| {
            r.get(0)
        })?;
        if usize::try_from(n)? != self.count {
            return Err("publication count mismatch".into());
        }
        if let Some(stats) = &self.audit {
            stats.save(tx, TRACK, at, self.count)?;
        }
        Ok(self.count)
    }
}
fn line(reader: &mut impl BufRead) -> Result<Option<String>> {
    let mut s = String::new();
    if reader.take(512).read_line(&mut s)? == 0 {
        return Ok(None);
    }
    if s.len() >= 512 {
        return Err("oversized TLE line".into());
    }
    Ok(Some(s.trim_end_matches(['\r', '\n']).into()))
}
fn read_gp(db: &Connection, reader: &mut impl BufRead) -> Result<usize> {
    let mut insert = db.prepare("INSERT INTO temp.st_stage VALUES(?,?,?,?,?,'')")?;
    let mut count = 0;
    while let Some(title) = line(reader)? {
        if title.trim().is_empty() {
            continue;
        }
        let fault = |field| Location::new(count + 1, field);
        let name = title
            .strip_prefix("0 ")
            .ok_or_else(|| fault(Field::Title))?
            .trim();
        crate::feeds::upload::reject_ocm(name)?;
        if name.chars().any(char::is_control) {
            return Err(fault(Field::Title).into());
        }
        let a = line(reader)?.ok_or_else(|| fault(Field::Line1))?;
        let b = line(reader)?.ok_or_else(|| fault(Field::Line2))?;
        let elements = Elements::from_tle(None, a.as_bytes(), b.as_bytes())
            .map_err(|_| fault(super::fault::tle(&a, &b)))?;
        let m = MeanElements::from(&elements);
        if m.norad_id == 0
            || !(0.0..1.0).contains(&m.eccentricity)
            || !(0.0..=180.).contains(&m.inclination_deg)
            || ![m.raan_deg, m.arg_perigee_deg, m.mean_anomaly_deg]
                .iter()
                .all(|v| (0.0..=360.).contains(v))
            || !m.mean_motion_rev_per_day.is_finite()
            || m.mean_motion_rev_per_day <= 0.
            || !m.bstar.is_finite()
            || !elements.mean_motion_dot.is_finite()
            || !elements.mean_motion_ddot.is_finite()
        {
            return Err(fault(Field::Elements).into());
        }
        let epoch = m.epoch.to_rfc3339_opts(SecondsFormat::Nanos, true);
        if let Err(e) = insert.execute(params![i64::try_from(m.norad_id)?, name, epoch, a, b]) {
            if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
                return Err(fault(Field::DuplicateId).into());
            }
            return Err(e.into());
        }
        count += 1;
    }
    Ok(count)
}
struct Satcat<'a>(&'a Connection, &'a mut Input);
#[cfg(test)]
#[test]
fn protect_newer_epochs_and_reject_large_losses() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(GP)?;
    db.execute_batch("INSERT INTO space_track_gp VALUES(1,'retain','2026','a','b',''),(2,'update','2025','a','b','');
        CREATE TEMP TABLE st_stage AS SELECT * FROM space_track_gp;
        UPDATE st_stage SET epoch='2024',name='older'")?;
    let batch = Snapshot {
        feed: Feed::Gp,
        count: 2,
        digest: String::new(),
        audit: None,
    };
    assert!(batch.publish(&db.transaction()?, "now").is_err());
    db.execute(
        "UPDATE st_stage SET epoch='2027',name='newer' WHERE norad_id=2",
        [],
    )?;
    let tx = db.transaction()?;
    batch.publish(&tx, "now")?;
    tx.commit()?;
    for (id, name) in [(1, "retain"), (2, "newer")] {
        assert_eq!(
            db.query_row(
                "SELECT name FROM space_track_gp WHERE norad_id=?",
                [id],
                |r| r.get::<_, String>(0)
            )?,
            name
        );
    }
    db.execute(
        "INSERT INTO space_track_gp VALUES(3,'extra','2023','a','b','')",
        [],
    )?;
    assert!(batch.publish(&db.transaction()?, "now").is_err());
    Ok(())
}
use super::cdm::text as scalar;
pub(crate) fn insert_satcat(row: &Value, stmt: &mut rusqlite::Statement) -> Result<()> {
    let text = |k: &str| -> Result<Option<String>> {
        let value = scalar(&row[k])?;
        if let Some(v) = &value {
            crate::feeds::upload::reject_ocm(v)?;
        }
        Ok(value)
    };
    let number = |k: &str| text(k)?.map(|v| crate::number(&v)).transpose();
    let integer = |k: &str| -> Result<Option<u32>> { Ok(text(k)?.map(|v| v.parse()).transpose()?) };
    let id = integer("NORAD_CAT_ID")?
        .filter(|i| (1..=999_999_999).contains(i))
        .ok_or("invalid id")?;
    let inc = number("INCLINATION")?;
    if inc.is_some_and(|n| !(0.0..=180.).contains(&n)) {
        return Err("invalid inclination".into());
    }
    if text("SATNAME")?.is_none() && text("INTLDES")?.is_none() {
        return Err("missing identity".into());
    }
    stmt.execute(params![
        id,
        text("INTLDES")?,
        text("OBJECT_TYPE")?,
        text("SATNAME")?,
        text("COUNTRY")?,
        text("LAUNCH")?,
        text("SITE")?,
        text("DECAY")?,
        number("PERIOD")?,
        inc,
        number("APOGEE")?,
        number("PERIGEE")?,
        number("RCSVALUE")?,
        text("RCS_SIZE")?,
        text("CURRENT")?,
        text("COMMENT")?,
        text("COMMENTCODE")?,
        text("FILE")?,
        integer("LAUNCH_YEAR")?,
        integer("LAUNCH_NUM")?,
        text("LAUNCH_PIECE")?,
        text("OBJECT_NAME")?,
        text("OBJECT_ID")?,
        text("OBJECT_NUMBER")?
    ])?;
    Ok(())
}
impl<'de> Visitor<'de> for Satcat<'_> {
    type Value = usize;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("SATCAT array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<usize, A::Error> {
        let mut insert = self
            .0
            .prepare(
                "INSERT INTO temp.st_stage VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,'')",
            )
            .map_err(Error::custom)?;
        let mut n = 0;
        while let Some(row) = seq.next_element::<Value>()? {
            insert_satcat(&row, &mut insert).map_err(Error::custom)?;
            self.1.track(&row);
            n += 1;
        }
        Ok(n)
    }
}
