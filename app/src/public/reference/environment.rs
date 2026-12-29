//! Daily Spacebook environment checks. Keep observations and a bounded
//! display-only forecast, never a second copy of either upstream archive.
use super::*;
use spacesafety_gp::chrono::{DateTime, NaiveDateTime};

pub(super) fn refresh(db: &mut Connection, source: Source, lease: &Lease) -> Result<Value> {
    let response =
        source
            .client()
            .stream(source.url(), &Validators::default(), source.limit(), |r| {
                let mut bytes = Vec::new();
                let batch = book_archive::checked(db, source, r, &mut bytes)?;
                Ok((batch, bytes))
            })?;
    publish(db, source, lease, response)
}
fn publish(
    db: &mut Connection,
    source: Source,
    lease: &Lease,
    response: Response<(Batch, Vec<u8>)>,
) -> Result<Value> {
    let (batch, bytes) = response.body.ok_or("missing environment")?;
    let eop = match source {
        Source::BookExtra(Extra::Eop) => true,
        Source::BookExtra(Extra::Weather) => false,
        _ => return Err("unexpected environment".into()),
    };
    let key = source.key();
    let text = std::str::from_utf8(&bytes)?;
    let captured = DateTime::from_timestamp_millis(lease.checked).ok_or("invalid capture")?;
    let updated = NaiveDateTime::parse_from_str(
        text.lines()
            .nth(if eop { 1 } else { 2 })
            .ok_or("missing update")?
            .trim(),
        "UPDATED %Y %b %d %H:%M:%S UTC",
    )?
    .and_utc();
    if updated > captured || (captured - updated).num_hours() >= 96 {
        return Err("expired environment".into());
    }
    let data = if eop {
        Some(crate::frames::display::compact(text, captured)?)
    } else {
        None
    };
    let checksum = data
        .as_ref()
        .map(|v| format!("{:x}", Sha256::digest(v.as_bytes())));
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.execute(
        "UPDATE public_sync SET error=NULL WHERE feed=? AND checked=?",
        params![key, lease.checked],
    )? != 1
    {
        return Err("superseded environment".into());
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS reference_environment(
        source TEXT PRIMARY KEY,issued INTEGER NOT NULL,digest TEXT NOT NULL,
        projection TEXT,checksum TEXT)",
    )?;
    if tx.execute(
        "INSERT INTO reference_environment VALUES(?,?,?,?,?)
        ON CONFLICT(source) DO UPDATE SET issued=excluded.issued,digest=excluded.digest,
        projection=excluded.projection,checksum=excluded.checksum WHERE issued<=excluded.issued",
        params![key, updated.timestamp(), batch.digest, data, checksum],
    )? != 1
    {
        return Err("older environment".into());
    }
    if crate::event_import::merge_observed(&tx, eop, &bytes, lease.checked)? != batch.count {
        return Err("observation count mismatch".into());
    }
    sync::complete(
        tx,
        key,
        &lease.fetch,
        batch.count,
        &batch.digest,
        response.bytes,
        &Validators::default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_and_future_inputs_fail_closed() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        prepare(&db)?;
        let source = Source::BookExtra(Extra::Eop);
        let lease = claim(&mut db, source, now()?)?.unwrap();
        for body in [
            "VERSION 1.1\nUPDATED 2099 Jan 01 00:00:00 UTC",
            "VERSION 1.1\nEND OBSERVED",
        ] {
            let batch = Batch {
                count: 1,
                digest: "a".repeat(64),
                payload: None,
            };
            let response = Response {
                body: Some((batch, body.as_bytes().to_vec())),
                bytes: 50,
                validators: Validators::default(),
            };
            assert!(publish(&mut db, source, &lease, response).is_err());
        }
        assert!(!db.table_exists(None, "reference_environment")?);
        Ok(())
    }

    #[test]
    #[ignore = "requires fresh local Spacebook archives"]
    fn local_environment_pair() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        prepare(&db)?;
        for (feed, var) in [
            (Extra::Eop, "SS_TEST_EOP"),
            (Extra::Weather, "SS_TEST_WEATHER"),
        ] {
            let source = Source::BookExtra(feed);
            let lease = claim(&mut db, source, now()?)?.unwrap();
            let mut input = std::fs::File::open(std::env::var(var)?)?;
            let mut bytes = vec![];
            let batch = book_archive::checked(&mut db, source, &mut input, &mut bytes)?;
            let response = Response {
                bytes: bytes.len() as i64,
                body: Some((batch, bytes)),
                validators: Validators::default(),
            };
            let report = publish(&mut db, source, &lease, response)?;
            assert_eq!(report["status"], "ok");
            assert!(claim(&mut db, source, now()?)?.is_none());
        }
        let size: i64 = db.query_row(
            "SELECT sum(length(projection)) FROM reference_environment",
            [],
            |r| r.get(0),
        )?;
        assert!((1..=65536).contains(&size));
        eprintln!("EOP display bytes {size}");
        Ok(())
    }
}
