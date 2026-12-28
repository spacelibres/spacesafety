//! CelesTrak operator-derived elements. No ephemeris files or OCM archives.
use super::{Source, open, poll, prepare};
use crate::Result;
use rusqlite::{Transaction, params};
use serde_json::json;
use spacesafety_gp::{MeanElements, Orbit};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Feed {
    pub key: &'static str,
    pub code: &'static str,
    pub url: &'static str,
}
macro_rules! feeds {
    ($($name:literal=>$code:literal),*) => {
        pub const FEEDS:&[Feed]=&[$(Feed{key:concat!("supgp-",$name),code:$code,url:concat!("https://celestrak.org/NORAD/elements/supplemental/sup-gp.php?SOURCE=",$code,"&FORMAT=CSV")}),*];
    };
}
feeds!("starlink"=>"SpaceX-E","oneweb"=>"OneWeb-E","iridium"=>"Iridium-E","planet"=>"Planet-E","kuiper"=>"Kuiper-E","ast"=>"AST-E","css"=>"CSS-E","eumetsat"=>"EUMETSAT-E","iss"=>"ISS-E");
pub(crate) const HEADER: &str = "OBJECT_NAME,OBJECT_ID,EPOCH,MEAN_MOTION,ECCENTRICITY,INCLINATION,RA_OF_ASC_NODE,ARG_OF_PERICENTER,MEAN_ANOMALY,EPHEMERIS_TYPE,CLASSIFICATION_TYPE,NORAD_CAT_ID,ELEMENT_SET_NO,REV_AT_EPOCH,BSTAR,MEAN_MOTION_DOT,MEAN_MOTION_DDOT,RMS,DATA_SOURCE";

pub(crate) fn put(
    feed: Feed,
    stmt: &mut rusqlite::Statement<'_>,
    row: &csv::StringRecord,
) -> Result<()> {
    if !row[18].eq_ignore_ascii_case(feed.code) {
        return Err("unexpected SupGP source".into());
    }
    let epoch = crate::utc::timestamp(&row[2])?.0;
    let e = MeanElements {
        norad_id: row[11].parse()?,
        epoch: epoch.parse()?,
        mean_motion_rev_per_day: row[3].parse()?,
        eccentricity: row[4].parse()?,
        inclination_deg: row[5].parse()?,
        raan_deg: row[6].parse()?,
        arg_perigee_deg: row[7].parse()?,
        mean_anomaly_deg: row[8].parse()?,
        ephemeris_type: row[9].parse()?,
        bstar: row[14].parse()?,
    };
    let rms = if row[17].is_empty() {
        None
    } else {
        Some(crate::number(&row[17])?)
    };
    if e.ephemeris_type != 0
        || !(1..=999999999).contains(&e.norad_id)
        || rms.is_some_and(|v| v < 0.)
        || Orbit::from_gp(&e).is_err()
    {
        return Err("invalid SupGP elements".into());
    }
    stmt.execute(params![
        feed.key,
        i64::try_from(e.norad_id)?,
        &row[1],
        epoch,
        e.mean_motion_rev_per_day,
        e.eccentricity,
        e.inclination_deg,
        e.raan_deg,
        e.arg_perigee_deg,
        e.mean_anomaly_deg,
        e.ephemeris_type,
        e.bstar,
        rms
    ])?;
    Ok(())
}
pub(crate) fn publish(tx: &Transaction<'_>, feed: Feed, count: usize) -> Result<()> {
    let (n, old): (i64, Option<String>) = tx.query_row(
        "SELECT count(*),max(epoch) FROM main.ct_supgp WHERE feed=?",
        [feed.key],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let (rows, new): (i64, String) = tx.query_row(
        "SELECT count(*),max(epoch) FROM temp.ss_incoming WHERE feed=?",
        [feed.key],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if count == 0
        || rows != i64::try_from(count)?
        || rows * 10 < n * 9
        || old.is_some_and(|t| t.trim_end_matches('Z') > new.trim_end_matches('Z'))
    {
        return Err("inconsistent, reduced or older SupGP snapshot".into());
    }
    tx.execute("DELETE FROM main.ct_supgp WHERE feed=?", [feed.key])?;
    if tx.execute(
        "INSERT INTO main.ct_supgp SELECT * FROM temp.ss_incoming WHERE feed=?",
        [feed.key],
    )? != count
    {
        return Err("SupGP count mismatch".into());
    }
    Ok(())
}

pub(crate) fn run(args: &[String]) -> Result<()> {
    let looping = matches!(args,[s] if s=="--loop");
    let feeds: Vec<_> = FEEDS
        .iter()
        .copied()
        .filter(|f| looping || matches!(args,[s] if s=="--once" || s==f.key))
        .collect();
    if feeds.is_empty() {
        return Err("expected sync-supgp --once | --loop | supgp-<group>".into());
    }
    loop {
        let mut failed = false;
        {
            let mut db = open()?;
            prepare(&db)?;
            for &feed in &feeds {
                let result = poll(&mut db, Source::Supplement(feed))?;
                failed |= matches!(result["status"].as_str(), Some("failed" | "retry_later"));
                println!("{}", json!({"feed":feed.key,"result":result}));
            }
        }
        if !looping {
            return if failed {
                Err("SupGP refresh incomplete".into())
            } else {
                Ok(())
            };
        }
        std::thread::sleep(std::time::Duration::from_secs(6 * 3600));
    }
}
#[cfg(test)]
#[test]
fn snapshot_isolation() -> Result<()> {
    use crate::catalogue;
    let mut db = rusqlite::Connection::open_in_memory()?;
    prepare(&db)?;
    let source = Source::Supplement(FEEDS[0]);
    let row = "TEST,2020-001A,2026-01-01T00:00:00.000000,15.5,.0002,51,7,25,35,0,C,123456,1,1,-.001,0,0,0.11,SpaceX-E\n";
    let mut put = |rows: &str| -> Result<()> {
        let body = format!("{HEADER}\n{rows}");
        let n = catalogue::stage(&mut db, source, &mut body.as_bytes())?;
        let tx = db.transaction()?;
        catalogue::publish(&tx, source, n, None)?;
        tx.commit()?;
        Ok(())
    };
    put(&format!("{row}{}", row.replace("00:00:00", "06:00:00")))?;
    assert!(put(row).is_err());
    assert!(put(&row.replace("SpaceX-E", "Planet-E")).is_err());
    assert!(put(row.trim_end()).is_err());
    assert!(put(&row.replace(",15.5,", ",NaN,")).is_err());
    assert!(put(&row.repeat(2)).is_err());
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM ct_supgp WHERE norad=123456",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        2
    );
    Ok(())
}
