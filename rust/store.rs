use crate::{Result, weather};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use spaceenv::flux::{CelestrakFile, FluxQualifier};

pub fn import(sw: &str, eop: &str) -> Result<Value> {
    let path = std::env::var_os("SPACE_SAFETY_DB")
        .ok_or("set SPACE_SAFETY_DB explicitly to an existing SQLite database")?;
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(std::time::Duration::from_secs(3))?;
    apply(&mut db, sw, eop)
}

struct Snapshot<'a> {
    source: &'a str,
    digest: String,
    last: &'a str,
}
impl<'a> Snapshot<'a> {
    fn new(source: &'a str, data: &str, last: &'a str) -> Self {
        Self {
            source,
            digest: format!("{:x}", Sha256::digest(data.as_bytes())),
            last,
        }
    }
    fn changed(&self, tx: &Transaction) -> Result<bool> {
        let saved: Option<(String, String)> = tx
            .query_row(
                "SELECT sha256,last_observed FROM environment_snapshot WHERE source=?",
                [self.source],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((hash, latest)) = saved {
            if self.last < latest.as_str() {
                return Err(
                    format!("{} snapshot older than stored observations", self.source).into(),
                );
            }
            return Ok(hash != self.digest);
        }
        Ok(true)
    }
    fn save(&self, tx: &Transaction, count: usize) -> Result<()> {
        if count == 0 {
            return Err("no usable observations".into());
        }
        tx.execute("INSERT INTO environment_snapshot (source,sha256,last_observed,imported_utc,observations)
             VALUES (?1,?2,?3,datetime('now'),?4)
             ON CONFLICT(source) DO UPDATE SET sha256=excluded.sha256,last_observed=excluded.last_observed,
             imported_utc=excluded.imported_utc,observations=excluded.observations",params![self.source,self.digest,self.last,i64::try_from(count)?])?;
        Ok(())
    }
}
fn apply(db: &mut Connection, sw: &str, eop: &str) -> Result<Value> {
    let mut summary = weather::overview(sw, eop)?;
    let weather = Snapshot::new(
        "CelesTrak SW CSV",
        sw,
        summary["weather"]["last_flux_observed_utc"]
            .as_str()
            .ok_or("missing SW date")?,
    );
    let orientation = Snapshot::new(
        "CelesTrak EOP CSV",
        eop,
        summary["eop"]["last_observed_utc"]
            .as_str()
            .ok_or("missing EOP date")?,
    );
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(include_str!("environment.sql"))?;
    let mut nw = 0;
    let mut ne = 0;
    if weather.changed(&tx)? {
        nw = write_weather(&tx, sw)?;
        weather.save(&tx, nw)?;
    }
    if orientation.changed(&tx)? {
        ne = write_eop(&tx, eop)?;
        orientation.save(&tx, ne)?;
    }
    tx.commit()?;
    summary["import"] = json!({"weather_processed":nw,"eop_processed":ne,"weather_sha256":weather.digest,"eop_sha256":orientation.digest});
    Ok(summary)
}

fn write_weather(tx: &Transaction, sw: &str) -> Result<usize> {
    let mut daily=tx.prepare("INSERT INTO space_weather (day,bsrn,nd,kp_sum,ap_avg,cp,c9,isn,f107_obs,f107_ctr81,f107_adj_ctr81,kp_json)
        VALUES(?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(day) DO UPDATE SET
        bsrn=excluded.bsrn,nd=excluded.nd,kp_sum=excluded.kp_sum,ap_avg=excluded.ap_avg,
        cp=excluded.cp,c9=excluded.c9,isn=excluded.isn,f107_obs=excluded.f107_obs,f107_ctr81=excluded.f107_ctr81,
        f107_adj_ctr81=excluded.f107_adj_ctr81,kp_json=excluded.kp_json")?;
    let mut driver=tx.prepare("INSERT INTO environment_driver (day,ap_json,adjusted_sfu,trailing81_sfu,adjusted_trailing81_sfu,flux_quality)
        VALUES (?,?,?,?,?,'OBS') ON CONFLICT(day) DO UPDATE SET ap_json=excluded.ap_json,
        adjusted_sfu=excluded.adjusted_sfu,trailing81_sfu=excluded.trailing81_sfu,
        adjusted_trailing81_sfu=excluded.adjusted_trailing81_sfu")?;
    let parsed = CelestrakFile::parse(sw)?;
    let mut lines = sw.lines().filter(|s| !s.trim().is_empty()).skip(1);
    let mut count = 0;
    for r in parsed.records() {
        let line = lines.next().ok_or("missing SW record")?;
        if r.qualifier != FluxQualifier::Observed {
            continue;
        }
        let date = weather::iso(r.date);
        let col: Vec<_> = line.split(',').map(str::trim).collect();
        if col.len() != 31 || col[0] != date || col[26] != "OBS" {
            return Err("misaligned SW record".into());
        }
        let integer = |i: usize| {
            if col[i].is_empty() {
                Ok(None)
            } else {
                col[i].parse::<i64>().map(Some)
            }
        };
        let cp = if col[21].is_empty() {
            None
        } else {
            Some(crate::number(col[21])?)
        };
        let kp = integer(11)?.ok_or("missing Kp sum")?;
        let ap = r.ap_daily.ok_or("missing daily Ap")?;
        if !(0..=720).contains(&kp)
            || ap > 400.
            || r.f107_observed_sfu.is_none()
            || r.ap_3h.iter().any(|x| x.is_none_or(|v| v > 400.))
            || r.kp_tenths.contains(&None)
        {
            return Err(format!("incomplete or invalid observation {date}").into());
        }
        daily.execute(params![
            date,
            integer(1)?,
            integer(2)?,
            kp,
            ap,
            cp,
            integer(22)?,
            integer(23)?,
            r.f107_observed_sfu,
            r.observed_center81_sfu,
            r.adjusted_center81_sfu,
            serde_json::to_string(&r.kp_tenths)?
        ])?;
        driver.execute(params![
            date,
            serde_json::to_string(&r.ap_3h)?,
            r.f107_adjusted_sfu,
            r.observed_last81_sfu,
            r.adjusted_last81_sfu
        ])?;
        count += 1;
    }
    Ok(count)
}

fn write_eop(tx: &Transaction, text: &str) -> Result<usize> {
    let mut stmt=tx.prepare("INSERT INTO earth_orientation (mjd,x_arcsec,y_arcsec,ut1_utc_s,lod_s,dpsi_arcsec,deps_arcsec,dx_arcsec,dy_arcsec,dat_s)
        VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(mjd) DO UPDATE SET
        x_arcsec=excluded.x_arcsec,y_arcsec=excluded.y_arcsec,ut1_utc_s=excluded.ut1_utc_s,lod_s=excluded.lod_s,
        dpsi_arcsec=excluded.dpsi_arcsec,deps_arcsec=excluded.deps_arcsec,dx_arcsec=excluded.dx_arcsec,dy_arcsec=excluded.dy_arcsec,dat_s=excluded.dat_s")?;
    let mut count = 0;
    for line in text.lines().skip(1) {
        let c: Vec<_> = line.split(',').collect();
        if c.last() != Some(&"O") {
            continue;
        }
        let v = c[2..10]
            .iter()
            .map(|s| crate::number(s))
            .collect::<Result<Vec<_>>>()?;
        stmt.execute(params![
            c[1].parse::<i64>()?,
            v[0],
            v[1],
            v[2],
            v[3],
            v[4],
            v[5],
            v[6],
            v[7],
            c[10].parse::<i64>()?
        ])?;
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather::tests::csv;
    const EOP: &str = "DATE,MJD,X,Y,UT1-UTC,LOD,DPSI,DEPS,DX,DY,DAT,DATA_TYPE\n2021-01-01,59215,0,0,0,0,0,0,0,0,37,O\n2021-01-02,59216,1,1,1,1,1,1,1,1,37,P";
    #[test]
    fn idempotent_observed_only() {
        let mut db = Connection::open_in_memory().unwrap();
        let s = csv()
            .replace("190,199,OBS", "190,199,PRD")
            .replace("189,199,OBS", "189,199,INT");
        let r = apply(&mut db, &s, EOP).unwrap();
        assert_eq!(r["import"]["weather_processed"], 79);
        assert_eq!(r["import"]["eop_processed"], 1);
        let before = db.total_changes();
        let repeat = apply(&mut db, &s, EOP).unwrap();
        assert_eq!(repeat["import"]["weather_processed"], 0);
        assert_eq!(db.total_changes(), before);
        assert!(apply(&mut db, &s.replace("188,199,OBS", "188,199,PRD"), EOP).is_err());
    }
    #[test]
    fn failed_second_source_rolls_back_first() {
        let mut db = Connection::open_in_memory().unwrap();
        apply(&mut db, &csv(), EOP).unwrap();
        let updated = csv().replace("150,199,OBS", "151,199,OBS");
        db.execute_batch("CREATE TRIGGER fail BEFORE UPDATE ON earth_orientation BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
        assert!(apply(&mut db, &updated, &EOP.replace("37,O", "38,O")).is_err());
        let get = |db: &Connection| {
            db.query_row(
                "SELECT f107_obs FROM space_weather WHERE day='2024-03-01'",
                [],
                |r| r.get::<_, f64>(0),
            )
            .unwrap()
        };
        assert_eq!(get(&db), 150.);
        db.execute_batch("DROP TRIGGER fail").unwrap();
        apply(&mut db, &updated, EOP).unwrap();
        assert_eq!(get(&db), 151.);
    }
}
