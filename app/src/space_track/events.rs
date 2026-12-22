//! Keep revisions of re-entry messages. Reference lists are complete snapshots.
use super::{
    Feed,
    cdm::{stamp, text},
    decay::{DIAGNOSTIC_LIMIT, Epoch, Issues},
    fault::{Field, Location},
};
use crate::Result;
use rusqlite::{Connection, Statement, Transaction, params};
use serde::{
    Deserializer,
    de::{Error, SeqAccess, Visitor},
};
use serde_json::Value;
use std::fmt;

#[derive(Clone, Copy)]
pub(crate) enum Dataset {
    Tip,
    Decay,
    Boxscore,
    LaunchSite,
}
impl Dataset {
    pub(crate) fn insert_sql(self) -> &'static str {
        match self{
            Dataset::Tip|Dataset::Boxscore=>"INSERT INTO temp.st_stage VALUES(?,?,?,?,?,?,?,?,?,?,?)",
            Dataset::Decay=>"INSERT INTO temp.st_stage VALUES(?,?,?,?,?,?,?,?,?)
                ON CONFLICT(norad_id,msg_epoch) DO UPDATE SET
                decay_epoch=excluded.decay_epoch,name=excluded.name,intldes=excluded.intldes,
                country=excluded.country,rcs_size=excluded.rcs_size,source=excluded.source,msg_type=excluded.msg_type
                WHERE (st_stage.msg_type IS NOT 'Historical' OR excluded.msg_type='Historical')
                AND (st_stage.decay_epoch='' OR excluded.decay_epoch<>'' OR excluded.msg_type IS NOT st_stage.msg_type)",
            Dataset::LaunchSite=>"INSERT INTO temp.st_stage VALUES(?,?)",
        }
    }
    pub(crate) fn archive_row(self, row: Value, stmt: &mut Statement) -> Result<()> {
        Record(row).write(self, stmt)
    }
    pub fn for_feed(feed: Feed) -> Result<Self> {
        Ok(match feed {
            Feed::Tip => Self::Tip,
            Feed::Decay => Self::Decay,
            Feed::Boxscore => Self::Boxscore,
            Feed::LaunchSite => Self::LaunchSite,
            _ => return Err("not an event or reference feed".into()),
        })
    }
    pub fn metadata(self) -> (&'static str, &'static str, usize) {
        match self {
            Self::Tip => (include_str!("tip.sql"), "space_track_tip", 1),
            Self::Decay => (include_str!("decay.sql"), "space_track_decay", 1),
            Self::Boxscore => (include_str!("boxscore.sql"), "space_track_boxscore", 50),
            Self::LaunchSite => (include_str!("launch_site.sql"), "launch_site", 20),
        }
    }
    pub fn read<'de, D: Deserializer<'de>>(self, db: &Connection, parser: D) -> Result<usize>
    where
        D::Error: 'static,
    {
        // A visitor that returns Ok early makes serde expect a closing bracket.
        // Preserve the first failure even if the batch contains more records.
        let mut failure = None;
        let result = parser.deserialize_seq(Rows {
            db,
            kind: self,
            failure: &mut failure,
        });
        if let Some(err) = failure {
            return Err(err);
        }
        Ok(result?)
    }
    pub fn publish(self, tx: &Transaction, count: usize) -> Result<usize> {
        let (schema, table, _) = self.metadata();
        tx.execute_batch(schema)?;
        match self {
            Self::Tip => {
                tx.execute(
                    "INSERT INTO space_track_tip
                SELECT * FROM temp.st_stage WHERE true
                ON CONFLICT(norad_id,msg_epoch,decay_epoch) DO UPDATE SET
                window_min=excluded.window_min,rev=excluded.rev,direction=excluded.direction,
                lat_deg=excluded.lat_deg,lon_deg=excluded.lon_deg,incl_deg=excluded.incl_deg,
                high_interest=excluded.high_interest,tip_id=excluded.tip_id
                WHERE (window_min,rev,direction,lat_deg,lon_deg,incl_deg,high_interest,tip_id)
                IS NOT (excluded.window_min,excluded.rev,excluded.direction,excluded.lat_deg,
                    excluded.lon_deg,excluded.incl_deg,excluded.high_interest,excluded.tip_id)",
                    [],
                )?;
            }
            Self::Decay => {
                // The legacy key has no message type. A confirmed decay has priority.
                tx.execute("INSERT INTO space_track_decay
                SELECT * FROM temp.st_stage WHERE true
                ON CONFLICT(norad_id,msg_epoch) DO UPDATE SET
                decay_epoch=excluded.decay_epoch,name=excluded.name,intldes=excluded.intldes,
                country=excluded.country,rcs_size=excluded.rcs_size,source=excluded.source,msg_type=excluded.msg_type
                WHERE (space_track_decay.msg_type IS NOT 'Historical' OR excluded.msg_type='Historical')
                AND (space_track_decay.decay_epoch='' OR excluded.decay_epoch<>'' OR excluded.msg_type IS NOT space_track_decay.msg_type)
                AND (decay_epoch,name,intldes,country,rcs_size,source,msg_type) IS NOT
                (excluded.decay_epoch,excluded.name,excluded.intldes,excluded.country,
                excluded.rcs_size,excluded.source,excluded.msg_type)",[])?;
            }
            Self::Boxscore | Self::LaunchSite => {
                let old: i64 =
                    tx.query_row(&format!("SELECT count(*) FROM main.{table}"), [], |r| {
                        r.get(0)
                    })?;
                if i64::try_from(count)? * 10 < old * 9 {
                    return Err("incomplete reference list".into());
                }
                tx.execute(&format!("DELETE FROM main.{table}"), [])?;
                if tx.execute(
                    &format!("INSERT INTO main.{table} SELECT * FROM temp.st_stage"),
                    [],
                )? != count
                {
                    return Err("reference count mismatch".into());
                }
            }
        }
        Ok(count)
    }
}
struct Rows<'a> {
    db: &'a Connection,
    kind: Dataset,
    failure: &'a mut Option<Box<dyn std::error::Error>>,
}
impl<'de> Visitor<'de> for Rows<'_> {
    type Value = usize;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Space-Track array")
    }
    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let sql = self.kind.insert_sql();
        let mut stmt = self.db.prepare(sql).map_err(Error::custom)?;
        let mut ordinal = 0;
        while let Some(row) = seq.next_element::<Value>()? {
            ordinal += 1;
            let record = Record(row);
            if let Err(err) = record.write(self.kind, &mut stmt) {
                *self.failure = Some(if err.is::<rusqlite::Error>() {
                    err
                } else {
                    let field = record.failed_field(self.kind);
                    let issues =
                        matches!(self.kind, Dataset::Decay).then(|| record.scan(&field, &mut seq));
                    let mut location = Location::new(ordinal, field);
                    location.decay_issues = issues;
                    location.into()
                });
                return Err(Error::custom("invalid event record"));
            }
        }
        let count: i64 = self
            .db
            .query_row("SELECT count(*) FROM temp.st_stage", [], |r| r.get(0))
            .map_err(Error::custom)?;
        usize::try_from(count).map_err(Error::custom)
    }
}
struct Record(Value);
impl Record {
    fn failed_field(&self, kind: Dataset) -> Field {
        if matches!(kind, Dataset::Decay | Dataset::Tip) {
            if !self.integer("NORAD_CAT_ID").is_ok_and(|id| id > 0) {
                return Field::NoradCatId;
            }
            if !matches!(stamp(&self.0["MSG_EPOCH"]), Ok(Some(_))) {
                return Field::MsgEpoch;
            }
            if matches!(kind, Dataset::Decay) {
                if let Err(field) = Epoch::parse(&self.0) {
                    return field;
                }
            } else if !matches!(stamp(&self.0["DECAY_EPOCH"]), Ok(Some(_))) {
                return Field::DecayEpoch;
            }
            if matches!(kind, Dataset::Tip) && self.measure("WINDOW", 0., f64::MAX).is_err() {
                return Field::Window;
            }
            if matches!(kind, Dataset::Decay) && self.required("MSG_TYPE").is_err() {
                return Field::MsgType;
            }
        }
        Field::EventRecord
    }
    fn field(&self, k: &str) -> Result<Option<String>> {
        text(&self.0[k])
    }
    fn required(&self, k: &str) -> Result<String> {
        self.field(k)?.ok_or_else(|| "missing field".into())
    }
    fn integer(&self, k: &str) -> Result<u32> {
        Ok(self.required(k)?.parse()?)
    }
    fn measure(&self, key: &str, lo: f64, hi: f64) -> Result<Option<f64>> {
        let v = self.field(key)?.map(|s| crate::number(&s)).transpose()?;
        if v.is_some_and(|x| !(lo..=hi).contains(&x)) {
            return Err("invalid measurement".into());
        }
        Ok(v)
    }
    fn write(&self, kind: Dataset, stmt: &mut Statement) -> Result<()> {
        match kind {
            Dataset::LaunchSite => {
                stmt.execute(params![
                    self.required("SITE_CODE")?,
                    self.required("LAUNCH_SITE")?
                ])?;
            }
            Dataset::Boxscore => {
                let count = |k| self.integer(k);
                stmt.execute(params![
                    self.required("COUNTRY")?,
                    self.field("SPADOC_CD")?,
                    count("ORBITAL_PAYLOAD_COUNT")?,
                    count("ORBITAL_ROCKET_BODY_COUNT")?,
                    count("ORBITAL_DEBRIS_COUNT")?,
                    count("ORBITAL_TOTAL_COUNT")?,
                    count("DECAYED_PAYLOAD_COUNT")?,
                    count("DECAYED_ROCKET_BODY_COUNT")?,
                    count("DECAYED_DEBRIS_COUNT")?,
                    count("DECAYED_TOTAL_COUNT")?,
                    count("COUNTRY_TOTAL")?
                ])?;
            }
            Dataset::Decay => self.decay(Some(stmt))?,
            Dataset::Tip => {
                let (id, msg) = self.key()?;
                let decay = stamp(&self.0["DECAY_EPOCH"])?.ok_or("missing reentry time")?;
                let high = match self.field("HIGH_INTEREST")?.as_deref() {
                    Some("Y") => true,
                    Some("N") | None => false,
                    _ => return Err("invalid flag".into()),
                };
                let rev = self.field("REV")?.map(|s| s.parse::<u32>()).transpose()?;
                let lon = self
                    .measure("LON", -180., 360.)?
                    .map(|x| if x > 180. { x - 360. } else { x });
                stmt.execute(params![
                    id,
                    msg,
                    decay,
                    self.measure("WINDOW", 0., f64::MAX)?,
                    rev,
                    self.field("DIRECTION")?,
                    self.measure("LAT", -90., 90.)?,
                    lon,
                    self.measure("INCL", 0., 180.)?,
                    high,
                    self.field("ID")?
                ])?;
            }
        }
        Ok(())
    }
    fn key(&self) -> Result<(u32, String)> {
        let id = self.integer("NORAD_CAT_ID")?;
        if id == 0 {
            return Err("invalid NORAD".into());
        }
        let msg = stamp(&self.0["MSG_EPOCH"])?.ok_or("missing message time")?;
        Ok((id, msg))
    }
    fn decay(&self, stmt: Option<&mut Statement>) -> Result<()> {
        let (id, msg) = self.key()?;
        let fields = params![
            id,
            msg,
            Epoch::parse(&self.0)
                .map_err(|_| "invalid reentry time")?
                .stored(),
            self.field("OBJECT_NAME")?,
            self.field("INTLDES")?,
            self.field("COUNTRY")?,
            self.field("RCS_SIZE")?,
            self.field("SOURCE")?,
            self.required("MSG_TYPE")?
        ];
        if let Some(stmt) = stmt {
            stmt.execute(fields)?;
        }
        Ok(())
    }
    // After the first error no more rows are staged. The transport byte limit still applies.
    fn scan<'de>(&self, first: &Field, seq: &mut impl SeqAccess<'de>) -> Issues {
        let mut issues = Issues::default();
        issues.scanned = 1;
        issues.reject(first, &self.0);
        while issues.scanned < DIAGNOSTIC_LIMIT {
            match seq.next_element::<Value>() {
                Ok(Some(row)) => {
                    issues.scanned += 1;
                    let next = Record(row);
                    if next.decay(None).is_err() {
                        issues.reject(&next.failed_field(Dataset::Decay), &next.0);
                    }
                }
                Ok(None) => {
                    issues.array_end = true;
                    break;
                }
                Err(_) => break,
            }
        }
        issues
    }
}
