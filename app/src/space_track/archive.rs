//! Explicit snapshots only. The normal scheduler never writes an archive.
use super::{Endpoint, Feed, Lease, Session, Settings, catalogue, cdm};
use crate::{
    Result,
    archive_capture::{Capture, Checked, Schema, latest},
    archive_dedupe::regular,
    store,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, BufWriter, Read, Write},
    path::Path,
    time::Duration,
};

impl Feed {
    fn ext(self) -> &'static str {
        if self == Self::Gp { "tle" } else { "json" }
    }
    pub(super) fn limit(self) -> u64 {
        (match self {
            Self::Gp => 64,
            Self::Tip => 16,
            Self::Decay | Self::Satcat => 80,
            Self::Boxscore | Self::LaunchSite => 2,
            Self::Cdm => 8,
        }) * 1024
            * 1024
    }
}

pub(super) fn prepare(db: &Connection, root: &Path, feed: Feed) -> Result<Capture> {
    let prior:Option<String>=db.query_row("SELECT sha256 FROM source_fetches WHERE source_id=? AND path IS NOT NULL AND sha256 IS NOT NULL AND status IN ('ok','unchanged') ORDER BY seq DESC LIMIT 1",[feed.id()],|r|r.get(0)).optional()?;
    Capture::new(root, feed.id(), feed.ext(), feed.limit(), prior.as_deref())
}

pub(super) fn checked<T>(
    input: &mut dyn Read,
    out: &mut dyn Write,
    parse: impl FnOnce(&mut dyn Read) -> Result<T>,
) -> Result<T> {
    let mut writer = BufWriter::with_capacity(65536, out);
    let value = parse(&mut Checked::new(Schema::Track, input, &mut writer))?;
    writer.flush()?;
    Ok(value)
}

// Only pairs already matched to the parsed GP elements can be archived.
fn three_lines(db: &Connection, out: &mut Capture) -> Result<(String, usize)> {
    let mut stmt =
        db.prepare("SELECT name,line1,line2 FROM temp.st_stage WHERE line1<>'' ORDER BY norad_id")?;
    let mut rows = stmt.query([])?;
    let mut hash = Sha256::new();
    let mut writer = BufWriter::with_capacity(65536, out);
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        crate::feeds::upload::reject_ocm(&name)?;
        if name.len() > 500 || name.chars().any(char::is_control) {
            return Err("invalid GP title".into());
        }
        let record = format!(
            "0 {name}\n{}\n{}\n",
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?
        );
        hash.update(record.as_bytes());
        writer.write_all(record.as_bytes())?;
        count += 1;
    }
    writer.flush()?;
    if count < 8000 {
        return Err("insufficient GP pairs".into());
    }
    Ok((format!("{:x}", hash.finalize()), count))
}

pub(super) struct Snapshot<'a> {
    pub feed: Feed,
    pub lease: &'a Lease,
    pub capture: Option<Capture>,
    pub bytes: i64,
    pub digest: &'a str,
}
impl Snapshot<'_> {
    pub fn publish(
        mut self,
        db: &mut Connection,
        replace: impl FnOnce(&Transaction, &str) -> Result<usize>,
    ) -> Result<Value> {
        let (hash, archived) = match (&mut self.capture, self.feed) {
            (Some(c), Feed::Gp) => {
                let (hash, n) = three_lines(db, c)?;
                (hash, Some(n))
            }
            _ => (self.digest.to_owned(), None),
        };
        let mut published = None;
        let mut report = self.lease.publish(db, self.bytes, &hash, |tx, at| {
            let n = replace(tx, at)?;
            if let Some(c) = self.capture {
                published = Some(c.publish(tx, self.feed.id(), &self.lease.id, &hash)?);
            }
            Ok(n)
        })?;
        if let Some(file) = published {
            file.commit(&mut report);
            report["response_sha256"] = json!(self.digest);
            report["archive_sha256"] = json!(hash);
            report["archive_rows"] =
                archived.map_or_else(|| report["processed"].clone(), |n| json!(n));
            if let Some(n) = archived {
                report["archive_missing"] = json!(
                    report["processed"]
                        .as_u64()
                        .ok_or("missing count")?
                        .saturating_sub(n as u64)
                )
            }
        }
        Ok(report)
    }
}

pub(crate) fn once(root: &Path, feeds: &[Feed], path: Option<&Path>) -> Result<Value> {
    let settings = Settings::load()?;
    let session = Session::new(&settings).ok_or("Space-Track not configured")?;
    let default = settings.database();
    if path.is_none()
        && [
            "SPACE_SAFETY_DB",
            "SPACE_SAFETY_DATA_DIR",
            "SPACE_SAFETY_BASE_DB",
        ]
        .iter()
        .all(|k| settings.get(k).is_none())
    {
        return Err("set an explicit database for Space-Track".into());
    }
    let mut db =
        Connection::open_with_flags(path.unwrap_or(&default), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA cache_size=-4096; PRAGMA temp_store=FILE; PRAGMA temp.cache_size=-2048;")?;
    let mut rows = json!({});
    let mut failed = false;
    for &feed in feeds {
        let report = if failed {
            json!({"status":"skipped"})
        } else {
            session.poll_mode(&mut db, feed, false, Some(root))?
        };
        failed |= matches!(report["status"].as_str(), Some("failed" | "retry_later"));
        let mut row = Endpoint::Track(feed)
            .plan(&db, store::now_ms()?)?
            .row(&db)?;
        row["result"] = report;
        rows[feed.id()] = row;
    }
    Ok(json!({"rows":rows,"failed":failed}))
}

pub(crate) fn verify(root: &Path, feeds: &[Feed], day: Option<&str>) -> Result<Value> {
    if !regular(root, true)? {
        return Err("invalid archive root".into());
    }
    let mut db = Connection::open_in_memory()?;
    let mut rows = json!({});
    for &feed in feeds {
        let file =
            latest(&root.join(feed.id()), day, feed.ext())?.ok_or("missing Space-Track archive")?;
        let raw = File::open(&file)?;
        if raw.metadata()?.len() > feed.limit() {
            return Err("oversized archive".into());
        }
        let mut input = raw.take(feed.limit() + 1);
        let (hash, n) = match feed {
            Feed::Cdm => {
                let mut raw = Vec::new();
                checked(
                    &mut input,
                    &mut io::sink(),
                    |r| Ok(r.read_to_end(&mut raw)?),
                )?;
                let batch = cdm::Batch::parse(&raw)?;
                (format!("{:x}", Sha256::digest(&raw)), batch.len())
            }
            _ => {
                let parse = |r: &mut dyn Read| catalogue::Snapshot::read(&mut db, feed, r);
                let batch = if feed == Feed::Gp {
                    let mut prefix = [0; 2];
                    input.read_exact(&mut prefix)?;
                    if &prefix != b"0 " {
                        return Err("expected 3LE".into());
                    }
                    let mut parse = parse;
                    parse(&mut prefix.as_slice().chain(&mut input))?
                } else {
                    checked(&mut input, &mut io::sink(), parse)?
                };
                (batch.digest, batch.count)
            }
        };
        if input.limit() == 0
            || !file
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.ends_with(&format!("-{}.{}", &hash[..12], feed.ext())))
        {
            return Err("archive digest mismatch".into());
        }
        rows[feed.id()] = json!({"rows":n,"path":file,"sha256":hash});
    }
    Ok(json!({"rows":rows,"failed":false}))
}

#[cfg(test)]
#[test]
#[ignore = "requires an existing GP catalogue in SS_TEST_GP_ARCHIVE_DB"]
fn local_gp_round_trip() -> Result<()> {
    let source =
        std::env::var_os("SS_TEST_GP_ARCHIVE_DB").ok_or("missing local GP test database")?;
    let db = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; BEGIN; CREATE TEMP VIEW st_stage AS SELECT norad_id,name,line1,line2 FROM main.space_track_gp;")?;
    let total: i64 = db.query_row("SELECT count(*) FROM temp.st_stage", [], |r| r.get(0))?;
    let feed = Feed::Gp;
    let root = tempfile::tempdir()?;
    let mut pending = Capture::new(root.path(), feed.id(), feed.ext(), feed.limit(), None)?;
    let (hash, n) = three_lines(&db, &mut pending)?;
    let mut ledger = Connection::open_in_memory()?;
    ledger.execute_batch(include_str!("../ledger.sql"))?;
    let crate::schedule::lease::Claim::Start(lease) = Lease::acquire(
        &mut ledger,
        Endpoint::Track(feed),
        "GP",
        "space-track",
        super::USER,
    )?
    else {
        panic!("expected empty test ledger")
    };
    let tx = ledger.transaction()?;
    let file = pending.publish(&tx, feed.id(), &lease.id, &hash)?;
    tx.commit()?;
    file.commit(&mut json!({}));
    let result = verify(root.path(), &[feed], None)?;
    assert_eq!(result["rows"][feed.id()]["rows"], n);
    assert_eq!(result["rows"][feed.id()]["sha256"], hash);
    println!(
        "GP archive round trip: {n} / {total}, {} missing",
        total - i64::try_from(n)?
    );
    Ok(())
}
