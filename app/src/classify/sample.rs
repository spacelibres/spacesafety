//! Only project the public snapshot. Never join private rows or fetch a missing ID.
use super::*;
use rusqlite::OptionalExtension;
use std::collections::BTreeSet;

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let ids = args
        .iter()
        .map(|s| s.parse::<u32>())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    sample(&mut db, &ids)
}
fn sample(db: &mut Connection, ids: &[u32]) -> Result<Value> {
    if !(1..=256).contains(&ids.len())
        || ids.contains(&0)
        || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
    {
        return Err("expected 1 to 256 distinct positive NORAD IDs".into());
    }
    let tx = db.transaction()?;
    let received = if tx.table_exists(None, "public_sync")? {
        tx.query_row(
            "SELECT received FROM public_sync WHERE feed='satcat'",
            [],
            |r| r.get::<_, Option<i64>>(0),
        )
        .optional()?
        .flatten()
    } else {
        None
    };
    let mut records = Vec::new();
    let mut missing = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT name,kind,center,orbit_type,decay,perigee,apogee FROM ct_satcat WHERE norad=?",
        )?;
        for &id in ids {
            let row=stmt.query_row([id],|r|{
                let text=|i|r.get::<_,Option<String>>(i).map(Option::unwrap_or_default);
                Ok(json!({"norad_id":id,"name":text(0)?,"kind":text(1)?,"center":text(2)?,"orbit_type":text(3)?,
                    "decay_date":text(4)?,"perigee_km":r.get::<_,Option<f64>>(5)?,"apogee_km":r.get::<_,Option<f64>>(6)?}))
            }).optional()?;
            match row {
                Some(r) => records.push(r),
                None => missing.push(id),
            }
        }
    }
    tx.commit()?;
    Ok(
        json!({"source":"celestrak_satcat","snapshot_received_ms":received,"records":records,"missing":missing}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_only_and_missing() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../public.sql"))?;
        db.execute_batch("INSERT INTO public_sync(feed,received,checked) VALUES('satcat',123,456);
        INSERT INTO ct_satcat(norad,name,perigee) VALUES(2,'public',0);
        CREATE TABLE space_track_satcat(norad_id,sat_name); INSERT INTO space_track_satcat VALUES(1,'secret'),(2,'secret');
        PRAGMA query_only=ON;")?;
        let data = sample(&mut db, &[1, 2])?;
        assert_eq!(data["missing"], json!([1]));
        assert_eq!(data["snapshot_received_ms"], 123);
        assert_eq!(data["records"][0]["perigee_km"], 0.);
        assert!(data["records"][0]["apogee_km"].is_null());
        assert!(!data.to_string().contains("secret"));
        for ids in [vec![], vec![0], vec![1, 1], (1..=257).collect()] {
            assert!(sample(&mut db, &ids).is_err());
        }
        Ok(())
    }
}
