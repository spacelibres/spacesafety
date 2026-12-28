use super::{Record, Result, audit::Audit};
use crate::public::Hashed;
use rusqlite::{Connection, params};
use serde::{
    Deserializer,
    de::{Error, SeqAccess, Visitor},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fmt,
    io::{BufReader, Read},
};

#[derive(Debug)]
pub(super) struct Duplicate;
impl fmt::Display for Duplicate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("conflicting KeepTrack rows for same identity")
    }
}
impl std::error::Error for Duplicate {}

struct Objects<'a> {
    duplicate: &'a mut bool,
    db: &'a Connection,
    archive: bool,
}
impl<'de> Visitor<'de> for Objects<'_> {
    type Value = (i64, i64, Audit);
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("KeepTrack object array")
    }
    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut insert = self
            .db
            .prepare(
                "INSERT INTO temp.kt_stage(k,norad,cospar,item,fingerprint) VALUES(?,?,?,?,?)
            ON CONFLICT(k) DO UPDATE SET k=excluded.k WHERE fingerprint=excluded.fingerprint",
            )
            .map_err(Error::custom)?;
        let mut pending = self
            .db
            .prepare("INSERT INTO temp.kt_unlinked(k,item) VALUES(?,?)")
            .map_err(Error::custom)?;
        let mut audit = Audit::new();
        let (mut total, mut missing) = (0, 0);
        while let Some(row) = seq.next_element::<Value>()? {
            total += 1;
            let record = Record::project(&row, None, self.archive).map_err(Error::custom)?;
            audit.observe(&row, record.has_identity().then_some(&record));
            let item = serde_json::to_string(&record).map_err(Error::custom)?;
            crate::feeds::upload::reject_ocm(&item).map_err(Error::custom)?;
            if !record.has_identity() {
                // A snapshot row locator, never an object identifier. Keep repeated rows separate.
                let mut locator = Sha256::new();
                locator.update((total as u64).to_be_bytes());
                serde_json::to_writer(&mut locator, &row).map_err(Error::custom)?;
                let key = format!("pending:{:x}", locator.finalize());
                pending.execute(params![key, item]).map_err(Error::custom)?;
                missing += 1;
                continue;
            }
            let key = if record.norad_id > 0 {
                record.norad_id.to_string()
            } else {
                record.cospar_id.clone().expect("provisional")
            };
            // Even differences in unregistered keys matter. Retain only the digest in TEMP.
            let mut digest = Sha256::new();
            serde_json::to_writer(&mut digest, &row).map_err(Error::custom)?;
            let fingerprint: [u8; 32] = digest.finalize().into();
            if insert
                .execute(params![
                    key,
                    record.norad_id,
                    record.cospar_id,
                    item,
                    fingerprint
                ])
                .map_err(Error::custom)?
                != 1
            {
                *self.duplicate = true;
                return Err(Error::custom(Duplicate));
            }
        }
        Ok((total, missing, audit))
    }
}

pub(super) struct Snapshot {
    pub count: i64,
    pub numbered: i64,
    pub digest: String,
    pub report: Value,
}
impl Snapshot {
    pub fn read(db: &mut Connection, reader: &mut dyn Read, archive: bool) -> Result<Self> {
        // Only TEMP is accessed in this deferred transaction. The main writer stays available.
        db.execute_batch("DROP TABLE IF EXISTS temp.kt_stage;
            DROP TABLE IF EXISTS temp.kt_unlinked;
            CREATE TEMP TABLE kt_unlinked(k TEXT PRIMARY KEY, item TEXT NOT NULL);
            CREATE TEMP TABLE kt_stage(k TEXT PRIMARY KEY,norad INTEGER NOT NULL,cospar TEXT,item TEXT NOT NULL,fingerprint BLOB NOT NULL)")?;
        let tx = db.transaction()?;
        let mut hashed = Hashed {
            reader,
            hash: Sha256::new(),
        };
        let mut parser =
            serde_json::Deserializer::from_reader(BufReader::with_capacity(65536, &mut hashed));
        let mut duplicate = false;
        let parsed = (&mut parser).deserialize_seq(Objects {
            db: &tx,
            archive,
            duplicate: &mut duplicate,
        });
        if duplicate {
            return Err(Duplicate.into());
        }
        let (total, missing, audit) = parsed?;
        parser.end()?;
        let digest = format!("{:x}", hashed.hash.finalize());
        let (count, numbered): (i64, i64) = tx.query_row(
            "SELECT count(*),count(CASE WHEN norad>0 THEN 1 END) FROM temp.kt_stage",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count == 0 {
            return Err("empty catalogue".into());
        }
        let coverage = coverage(&tx, count)?;
        tx.commit()?;
        let report = json!({"total":total,"missing_id":missing,"numbered":numbered,"provisional":count-numbered,
            "duplicates":total-missing-count,"distinct":count,"coverage":coverage,"field_audit":audit});
        Ok(Self {
            count,
            numbered,
            digest,
            report,
        })
    }
}
fn coverage(db: &Connection, total: i64) -> Result<Value> {
    let fields = [
        ("tle_epoch", "tleEpoch"),
        ("name", "name"),
        ("manufacturer", "manufacturer"),
        ("bus", "bus"),
        ("shape", "shape"),
        ("launch_mass_kg", "launchMassKg"),
        ("dry_mass_kg", "dryMassKg"),
        ("length_m", "lengthM"),
        ("diameter_m", "diameterM"),
        ("span_m", "spanM"),
        ("motor", "motor"),
        ("owner", "owner"),
        ("country", "country"),
        ("launch_date", "launchDate"),
        ("source_urls", "sourceUrls"),
    ];
    let columns = fields.map(|(_, key)| {
        if key == "sourceUrls" {
            "count(CASE WHEN json_array_length(item,'$.sourceUrls')>0 THEN 1 END)".into()
        } else {
            format!("count(json_extract(item,'$.{key}'))")
        }
    });
    let sql = format!("SELECT {} FROM temp.kt_stage", columns.join(","));
    Ok(db.query_row(&sql, [], |r| {
        let mut stats = json!({});
        for (i, (field, _)) in fields.iter().enumerate() {
            let n: i64 = r.get(i)?;
            stats[field] = json!({"n":n,"pct":100.*n as f64/total as f64});
        }
        Ok(stats)
    })?)
}
const COLUMNS:&str="
    norad_id,cospar_id,name,alt_name,kt_type,launch_date,country,owner,launch_site,launch_vehicle,
    manufacturer,bus,configuration,shape,launch_mass_kg,dry_mass_kg,length_m,diameter_m,span_m,motor,
    rcs_m2,purpose,source,source_urls,tle_epoch,fetched_at,
    mass_raw,adcs,equipment,launch_pad,mission,payload,stable_date,status,transmitter_frequencies,vmag";
const VALUES:&str="json_extract(item,'$.name'),json_extract(item,'$.altName'),json_extract(item,'$.type'),
    json_extract(item,'$.launchDate'),json_extract(item,'$.country'),json_extract(item,'$.owner'),
    json_extract(item,'$.launchSite'),json_extract(item,'$.launchVehicle'),json_extract(item,'$.manufacturer'),
    json_extract(item,'$.bus'),json_extract(item,'$.configuration'),json_extract(item,'$.shape'),
    json_extract(item,'$.launchMassKg'),json_extract(item,'$.dryMassKg'),json_extract(item,'$.lengthM'),
    json_extract(item,'$.diameterM'),json_extract(item,'$.spanM'),json_extract(item,'$.motor'),
    json_extract(item,'$.rcsM2'),json_extract(item,'$.purpose'),json_extract(item,'$.source'),
    nullif(json_extract(item,'$.sourceUrls'),'[]'),json_extract(item,'$.tleEpoch'),?,
    json_extract(item,'$.massRaw'),
    json_extract(item,'$.adcs'),
    json_extract(item,'$.equipment'),
    json_extract(item,'$.launchPad'),
    json_extract(item,'$.mission'),
    json_extract(item,'$.payload'),
    json_extract(item,'$.stableDate'),
    json_extract(item,'$.status'),
    json_extract(item,'$.transmitterFrequencies'),
    json_extract(item,'$.vmag')";

pub(super) fn publish(db: &Connection, at: &str) -> Result<usize> {
    Ok(db.execute(
        &format!(
            "INSERT INTO keeptrack_object({COLUMNS})
        SELECT norad,cospar,{VALUES} FROM temp.kt_stage"
        ),
        [at],
    )?)
}

pub(super) fn publish_pending(tx: &rusqlite::Transaction, at: &str) -> Result<usize> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS keeptrack_pending AS
        SELECT CAST(NULL AS TEXT) AS source_key,* FROM keeptrack_object WHERE 0;
        CREATE UNIQUE INDEX IF NOT EXISTS kt_pending_key ON keeptrack_pending(source_key);
        DELETE FROM keeptrack_pending;",
    )?;
    Ok(tx.execute(
        &format!(
            "INSERT INTO keeptrack_pending(source_key,{COLUMNS})
        SELECT k,NULL,NULL,{VALUES} FROM temp.kt_unlinked"
        ),
        [at],
    )?)
}
