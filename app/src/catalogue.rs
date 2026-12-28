//! Stream validated rows to a private SQLite TEMP table. Publish only after EOF.
use crate::{Result, number, public::Source, utc::timestamp};
use csv::{StringRecord, Trim};
use rusqlite::{Connection, Transaction, params};
use std::io::{BufRead, BufReader, Read};
const SATCAT: &str = "OBJECT_NAME,OBJECT_ID,NORAD_CAT_ID,OBJECT_TYPE,OPS_STATUS_CODE,OWNER,LAUNCH_DATE,LAUNCH_SITE,DECAY_DATE,PERIOD,INCLINATION,APOGEE,PERIGEE,RCS,DATA_STATUS_CODE,ORBIT_CENTER,ORBIT_TYPE";
const GP: &str = "OBJECT_NAME,OBJECT_ID,EPOCH,MEAN_MOTION,ECCENTRICITY,INCLINATION,RA_OF_ASC_NODE,ARG_OF_PERICENTER,MEAN_ANOMALY,EPHEMERIS_TYPE,CLASSIFICATION_TYPE,NORAD_CAT_ID,ELEMENT_SET_NO,REV_AT_EPOCH,BSTAR,MEAN_MOTION_DOT,MEAN_MOTION_DDOT";
const SOCRATES: &str = "NORAD_CAT_ID_1,OBJECT_NAME_1,DSE_1,NORAD_CAT_ID_2,OBJECT_NAME_2,DSE_2,TCA,TCA_RANGE,TCA_RELATIVE_SPEED,MAX_PROB,DILUTION";

#[cfg(test)]
pub(crate) fn assert_identity_index(db: &Connection, table: &str, column: &str) -> Result<()> {
    assert!(
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_index_list(?1) i JOIN pragma_index_info(i.name) c
        WHERE i.[unique]=0 AND i.partial=1 AND c.seqno=0 AND c.name=?2)",
            [table, column],
            |row| row.get::<_, bool>(0)
        )?,
        "missing reverse lookup index on {table}.{column}"
    );
    Ok(())
}

impl Source {
    pub fn table(self) -> Result<&'static str> {
        match self {
            Self::Satcat => Ok("ct_satcat"),
            Self::Gp => Ok("ct_gp"),
            Self::Supplement(_) => Ok("ct_supgp"),
            Self::Debris(g) => Ok(g.table()),
            Self::BookCat => Ok("sb_catalogue"),
            Self::BookOmm => Ok("sb_omm"),
            Self::Manifest => Ok("sl_index"),
            Self::Socrates => Ok("socrates_event"),
            _ => Err("not a catalogue source".into()),
        }
    }
    fn header(self) -> Result<&'static str> {
        match self {
            Self::Satcat => Ok(SATCAT),
            Self::Gp | Self::Debris(_) => Ok(GP),
            Self::Supplement(_) => Ok(crate::public::supplement::HEADER),
            Self::Socrates => Ok(SOCRATES),
            _ => Err("not a CSV feed".into()),
        }
    }
    pub fn min_rows(self) -> usize {
        match self {
            Self::Satcat | Self::BookCat => 60000,
            Self::BookOmm => 28000,
            Self::Gp | Self::Manifest => 8000,
            Self::Debris(_) => 50,
            Self::Supplement(f) if f.key == "supgp-starlink" => 8000,
            Self::Supplement(f) if f.key == "supgp-oneweb" => 500,
            Self::Socrates => 50000,
            _ => 1,
        }
    }
}

fn id(s: &str) -> Result<i64> {
    let value = s.parse::<i64>()?;
    if !(1..=9_007_199_254_740_991).contains(&value) {
        return Err("invalid NORAD identifier".into());
    }
    Ok(value)
}
fn optional(s: &str) -> Result<Option<f64>> {
    if s.is_empty() {
        Ok(None)
    } else {
        Ok(Some(number(s)?))
    }
}
fn nonnegative(s: &str) -> Result<Option<f64>> {
    let v = optional(s)?;
    if v.is_some_and(|x| x < 0.) {
        return Err("negative distance or speed".into());
    }
    Ok(v)
}
fn name(s: &str) -> Result<&str> {
    let v = s.strip_suffix("[+]").unwrap_or(s).trim();
    if v.is_empty() {
        return Err("missing object name".into());
    }
    Ok(v)
}
pub(crate) fn manifest(line: &str) -> Result<(i64, &str)> {
    let entry = spacesafety::manifest::Entry::parse(line)?;
    Ok((entry.norad, entry.name))
}
fn put(
    source: Source,
    stmt: &mut rusqlite::Statement,
    row: &StringRecord,
    now: &str,
) -> Result<()> {
    if row[0].is_empty() {
        return Err("empty name or id".into());
    }
    match source {
        Source::Satcat => {
            stmt.execute(params![
                id(&row[2])?,
                &row[0],
                &row[1],
                &row[3],
                &row[4],
                &row[5],
                &row[6],
                &row[7],
                (!row[8].is_empty()).then_some(&row[8]),
                optional(&row[9])?,
                optional(&row[10])?,
                optional(&row[11])?,
                optional(&row[12])?,
                optional(&row[13])?,
                &row[14],
                &row[15],
                &row[16]
            ])?;
        }
        Source::Gp | Source::Debris(_) => {
            if let Source::Debris(group) = source
                && !row[1].starts_with(group.launch())
            {
                return Err("unexpected debris launch".into());
            }
            let (epoch, _) = timestamp(&row[2])?;
            let (motion, ecc, inc) = (number(&row[3])?, number(&row[4])?, number(&row[5])?);
            if motion <= 0. || !(0.0..1.0).contains(&ecc) || !(0.0..=180.0).contains(&inc) {
                return Err("invalid GP elements".into());
            }
            stmt.execute(params![
                id(&row[11])?,
                &row[0],
                &row[1],
                epoch,
                motion,
                ecc,
                inc,
                number(&row[6])?,
                number(&row[7])?,
                number(&row[8])?,
                row[9].parse::<i64>()?,
                &row[10],
                row[12].parse::<i64>()?,
                row[13].parse::<i64>()?,
                number(&row[14])?,
                number(&row[15])?,
                number(&row[16])?
            ])?;
        }
        Source::Supplement(feed) => crate::public::supplement::put(feed, stmt, row)?,
        Source::Socrates => {
            let probability = optional(&row[9])?.filter(|p| (0.0..1.0).contains(p));
            stmt.execute(params![
                id(&row[0])?,
                id(&row[3])?,
                name(&row[1])?,
                name(&row[4])?,
                optional(&row[2])?,
                optional(&row[5])?,
                timestamp(&row[6])?.0,
                nonnegative(&row[7])?,
                nonnegative(&row[8])?,
                probability,
                optional(&row[10])?,
                now
            ])?;
        }
        _ => return Err("unexpected CSV source".into()),
    }
    Ok(())
}

// All four public formats have one bounded physical line per record.
struct Lines<R> {
    reader: BufReader<R>,
    buf: Vec<u8>,
    offset: usize,
    manifest: bool,
}
impl<R: Read> Read for Lines<R> {
    fn read(&mut self, dst: &mut [u8]) -> std::io::Result<usize> {
        if self.offset == self.buf.len() {
            self.buf.clear();
            self.offset = 0;
            let n = self
                .reader
                .by_ref()
                .take(16385)
                .read_until(b'\n', &mut self.buf)?;
            if n == 0 {
                return Ok(0);
            }
            if n > 16384
                || (!self.manifest && !self.buf.ends_with(b"\n"))
                || self.buf.contains(&0)
                || self.buf.iter().filter(|&&b| b == b'"').count() % 2 != 0
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "truncated or invalid record",
                ));
            }
        }
        let n = dst.len().min(self.buf.len() - self.offset);
        dst[..n].copy_from_slice(&self.buf[self.offset..self.offset + n]);
        self.offset += n;
        Ok(n)
    }
}

pub fn stage(db: &mut Connection, source: Source, reader: &mut dyn Read) -> Result<usize> {
    let table = source.table()?;
    db.execute_batch(&format!("DROP TABLE IF EXISTS temp.ss_incoming; CREATE TEMP TABLE ss_incoming AS SELECT * FROM main.{table} WHERE 0;"))?;
    if matches!(source, Source::BookCat | Source::BookOmm) {
        return crate::spacebook::stage(db, source, reader);
    }
    let now: String = db.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |r| {
        r.get(0)
    })?;
    let tx = db.transaction()?;
    let mut count = 0;
    let is_manifest = source == Source::Manifest;
    let input = Lines {
        reader: BufReader::new(reader),
        buf: Vec::new(),
        offset: 0,
        manifest: is_manifest,
    };
    if is_manifest {
        tx.execute_batch("DROP TABLE IF EXISTS temp.sl_incoming;
            CREATE TEMP TABLE sl_incoming(seq INTEGER PRIMARY KEY,norad INTEGER UNIQUE,filename TEXT NOT NULL);
            CREATE UNIQUE INDEX temp.sl_incoming_name ON ss_incoming(name)")?;
        let mut stmt = tx.prepare("INSERT INTO temp.ss_incoming VALUES (?,?)")?;
        let mut files = tx.prepare("INSERT INTO temp.sl_incoming(norad,filename) VALUES(?,?)")?;
        for line in BufReader::new(input).lines() {
            let line = line?;
            let (norad, object) = manifest(line.trim())?;
            if !spacesafety::manifest::valid_name(object) {
                return Err("invalid Starlink name".into());
            }
            stmt.execute(params![norad, object])?;
            files.execute(params![norad, line.trim()])?;
            count += 1;
        }
    } else {
        let mut csv = csv::ReaderBuilder::new().trim(Trim::All).from_reader(input);
        if !csv.headers()?.iter().eq(source.header()?.split(',')) {
            return Err("unrecognized catalogue header".into());
        }
        let width = match source {
            Source::Socrates => 12,
            Source::Supplement(_) => 13,
            _ => 17,
        };
        let mut stmt = tx.prepare(&format!(
            "INSERT INTO temp.ss_incoming VALUES ({})",
            vec!["?"; width].join(",")
        ))?;
        let mut record = StringRecord::new();
        while csv.read_record(&mut record)? {
            put(source, &mut stmt, &record, &now).map_err(|e| format!("row {}: {e}", count + 2))?;
            count += 1;
        }
    }
    if count == 0 {
        return Err("empty catalogue".into());
    }
    tx.commit()?;
    Ok(count)
}

pub fn publish(
    tx: &Transaction,
    source: Source,
    count: usize,
    modified: Option<&str>,
) -> Result<()> {
    let table = source.table()?;
    if let Source::Supplement(f) = source {
        return crate::public::supplement::publish(tx, f, count);
    }
    let previous: i64 = tx.query_row(&format!("SELECT count(*) FROM main.{table}"), [], |r| {
        r.get(0)
    })?;
    let threshold = if source == Source::Socrates { 75 } else { 90 };
    if count == 0 || i64::try_from(count)? * 100 < previous * threshold {
        return Err("sharply reduced public snapshot".into());
    }
    if matches!(source, Source::Gp | Source::Debris(_) | Source::BookOmm) {
        let (old, new): (Option<String>, String) = tx.query_row(
            &format!(
                "SELECT (SELECT max(epoch) FROM main.{table}),max(epoch) FROM temp.ss_incoming"
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if old.is_some_and(|old| old.trim_end_matches('Z') > new.trim_end_matches('Z')) {
            return Err("older GP epoch".into());
        }
    }
    tx.execute(&format!("DELETE FROM main.{table}"), [])?;
    let inserted = tx.execute(
        &format!("INSERT INTO main.{table} SELECT * FROM temp.ss_incoming"),
        [],
    )?;
    if inserted != count {
        return Err("publication count mismatch".into());
    }
    if source == Source::Manifest {
        tx.execute_batch("CREATE TABLE IF NOT EXISTS sl_delivery(seq INTEGER PRIMARY KEY,norad INTEGER NOT NULL UNIQUE,filename TEXT NOT NULL);
            DELETE FROM sl_delivery")?;
        if tx.execute(
            "INSERT INTO sl_delivery SELECT seq,norad,filename FROM temp.sl_incoming",
            [],
        )? != count
        {
            return Err("manifest delivery count mismatch".into());
        }
    }
    if source == Source::Satcat {
        // Reverse identity checks must see duplicates. Never make the international ID unique.
        tx.execute_batch("CREATE INDEX IF NOT EXISTS main.ct_satcat_intl_idx ON ct_satcat(intl) WHERE intl IS NOT NULL")?;
    }
    if source == Source::Socrates {
        let now: String =
            tx.query_row("SELECT fetched_at FROM socrates_event LIMIT 1", [], |r| {
                r.get(0)
            })?;
        let rows = count.to_string();
        for (key, value) in [
            ("scope", "full"),
            ("row_count", &rows),
            ("source", source.url()),
            ("fetched_at", &now),
            ("source_last_modified", modified.unwrap_or("")),
        ] {
            tx.execute(
                "INSERT OR REPLACE INTO socrates_meta(key,value) VALUES(?,?)",
                [key, value],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROW: &str = "CALSPHERE 1,1964-063C,2026-12-21T02:30:36.745344,13.76801413,.0027837,90.2242,76.1280,89.6357,341.7122,0,U,900,999,9714,.30174E-3,.307E-5,0";
    fn db() -> Result<Connection> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("public.sql"))?;
        Ok(db)
    }
    fn load(db: &mut Connection, source: Source, text: &str) -> Result<usize> {
        let count = stage(db, source, &mut text.as_bytes())?;
        let tx = db.transaction()?;
        publish(&tx, source, count, None)?;
        tx.commit()?;
        Ok(count)
    }
    #[test]
    fn debris_requires_matching_catalogue_and_survives_active_refresh() -> Result<()> {
        let mut db = db()?;
        assert_eq!(crate::debris::relation(&db)?, "ct_gp");
        crate::debris::prepare(&db)?;
        assert_eq!(crate::debris::relation(&db)?, "ct_all_gp");
        let group = Source::Debris(crate::debris::Group::Fengyun);
        let row = ROW.replace("1964-063C", "1999-025AA");
        let csv = format!("{GP}\n{row}\n");
        load(&mut db, group, &csv)?;
        let count = |db: &Connection| {
            db.query_row("SELECT count(*) FROM ct_all_gp", [], |r| r.get::<_, i64>(0))
        };
        assert_eq!(count(&db)?, 0);
        db.execute_batch(
            "INSERT INTO ct_satcat(norad,name,intl,kind) VALUES(900,'test','1999-025AA','DEB')",
        )?;
        assert!(load(&mut db, group, &format!("{csv}{row}\n")).is_err());
        assert!(load(&mut db, group, &format!("{GP}\n{ROW}\n")).is_err());
        assert_eq!(count(&db)?, 1);
        load(&mut db, Source::Gp, &format!("{GP}\n{ROW}\n"))?;
        assert_eq!(count(&db)?, 1);
        assert_eq!(
            db.query_row("SELECT intl FROM ct_all_gp", [], |r| r.get::<_, String>(0))?,
            "1964-063C"
        );
        db.execute_batch("DELETE FROM ct_gp")?;
        assert_eq!(count(&db)?, 1);
        db.execute_batch("UPDATE ct_satcat SET intl='1999-025AB'")?;
        assert_eq!(count(&db)?, 0);
        db.execute_batch("UPDATE ct_satcat SET intl='1999-025AA',kind='PL'")?;
        assert_eq!(count(&db)?, 0);
        Ok(())
    }
    #[test]
    fn malformed_or_older_gp_never_replaces_a_good_set() -> Result<()> {
        let mut db = db()?;
        let csv = format!("{GP}\r\n{ROW}\r\n");
        load(&mut db, Source::Gp, &csv)?;
        for bad in [
            csv.trim().to_string(),
            format!("{csv}{ROW}\n"),
            csv.replace("2026-", "2025-"),
            csv.replace(".0027837", "2.0"),
            csv.replace("EPOCH", "TIME"),
            csv.replace("CALSPHERE 1", "\"oops"),
            csv.replace("90.2242", "NaN"),
        ] {
            assert!(load(&mut db, Source::Gp, &bad).is_err());
            assert_eq!(
                db.query_row("SELECT epoch FROM ct_gp WHERE norad=900", [], |r| r
                    .get::<_, String>(0))?,
                "2026-12-21T02:30:36.745344Z"
            );
        }
        Ok(())
    }
    #[test]
    fn merge_sources_keep_decayed_and_guard_against_shrinkage() -> Result<()> {
        let mut db = db()?;
        let first = format!(
            "{SATCAT}\n\"CALSPHERE, 1\",1964-063C,900,PAY,+,US,1964-10-06,AFWTR,,104.59,90.22,996,955,0.0510,,EA,ORB\n"
        );
        let all = format!(
            "{first}SPUTNIK 1,1957-001B,2,PAY,D,CIS,1957-10-04,TYMSC,1958-01-03,96.10,65.00,938,214,,,EA,IMP\n"
        );
        assert_eq!(load(&mut db, Source::Satcat, &all)?, 2);
        assert_identity_index(&db, "ct_satcat", "intl")?;
        assert!(load(&mut db, Source::Satcat, &first).is_err());
        load(&mut db, Source::Gp, &format!("{GP}\n{ROW}\n"))?;
        load(
            &mut db,
            Source::Manifest,
            "MEME_99999_STARLINK-1_012_Nominal_2345_UNCLASSIFIED.txt",
        )?;
        assert_eq!(
            db.query_row("SELECT count(*) FROM public_index", [], |r| r
                .get::<_, i64>(0))?,
            3
        );
        assert_eq!(
            db.query_row("SELECT name FROM public_index WHERE norad=900", [], |r| {
                r.get::<_, String>(0)
            })?,
            "CALSPHERE, 1"
        );
        assert_eq!(
            db.query_row("SELECT decay FROM ct_satcat WHERE norad=2", [], |r| r
                .get::<_, String>(0))?,
            "1958-01-03"
        );
        assert!(
            load(
                &mut db,
                Source::Manifest,
                "MEME_1_../X_012_Nominal_2345_UNCLASSIFIED.txt"
            )
            .is_err()
        );
        Ok(())
    }
    #[test]
    fn socrates_units_and_uncomputed_probability() -> Result<()> {
        let mut db = db()?;
        let csv = format!(
            "{SOCRATES}\n123,A [+],1,234,B,2,2026-11-07 19:18:26.039,0.006,0,1.000E+00,0\n"
        );
        load(&mut db, Source::Socrates, &csv)?;
        assert!(db.query_row("SELECT name1='A' AND max_prob IS NULL AND min_range_km=0.006 AND rel_speed_kms=0 AND tca='2026-11-07T19:18:26.039Z' FROM socrates_event",[],|r|r.get::<_,bool>(0))?);
        assert!(
            load(
                &mut db,
                Source::Socrates,
                &csv.replace("TCA_RANGE", "TCA_RELATIVE_SPEED")
            )
            .is_err()
        );
        Ok(())
    }
}

#[cfg(test)]
#[test]
#[ignore = "reads a populated local catalogue in read-only mode"]
fn replay_public_snapshots() -> Result<()> {
    use rusqlite::{OpenFlags, types::ValueRef};
    let original = Connection::open_with_flags(
        std::env::var_os("SPACE_SAFETY_DB").ok_or("provide SPACE_SAFETY_DB")?,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut dest = Connection::open("")?;
    dest.execute_batch(include_str!("public.sql"))?;
    for (source, columns, ordering) in [
        (
            Source::Satcat,
            "name,intl,norad,kind,status,owner,launch,site,decay,period,inclination,apogee,perigee,rcs,data_status,center,orbit_type",
            "norad",
        ),
        (
            Source::Gp,
            "name,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,classification,norad,element,revolution,bstar,dot,ddot",
            "norad",
        ),
        (
            Source::Socrates,
            "norad1,name1,age1_d,norad2,name2,age2_d,substr(tca,1,length(tca)-1),min_range_km,rel_speed_kms,max_prob,dilution",
            "rowid",
        ),
    ] {
        let query = format!(
            "SELECT {columns} FROM {} ORDER BY {ordering}",
            source.table()?
        );
        let encode = |conn: &Connection| -> Result<Vec<u8>> {
            let mut csv = csv::Writer::from_writer(Vec::new());
            csv.write_record(source.header()?.split(','))?;
            let mut stmt = conn.prepare(&query)?;
            let n = stmt.column_count();
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                for i in 0..n {
                    match row.get_ref(i)? {
                        ValueRef::Null => csv.write_field("")?,
                        ValueRef::Integer(x) => csv.write_field(x.to_string())?,
                        ValueRef::Real(x) => csv.write_field(x.to_string())?,
                        ValueRef::Text(t) => csv.write_field(t)?,
                        _ => return Err("unexpected binary field".into()),
                    }
                }
                csv.write_record(None::<&str>)?;
            }
            Ok(csv.into_inner()?)
        };
        let data = encode(&original)?;
        let count = stage(&mut dest, source, &mut data.as_slice())?;
        assert!(count >= source.min_rows());
        let tx = dest.transaction()?;
        publish(&tx, source, count, None)?;
        tx.commit()?;
        assert!(data == encode(&dest)?, "roundtrip mismatch {source:?}");
        println!("{source:?} {count} rows verified");
    }
    Ok(())
}
