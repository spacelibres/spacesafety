//! Bounded, opt-in comparison. Do not manufacture an archive checkpoint
//! or replace the numeric JSON projection with XP or another OMM encoding.
use super::*;
use crate::schedule::download::Extra;
use std::collections::BTreeSet;

mod environment;
pub(crate) const SOURCES: [Source; 6] = [
    Source::BookExtra(Extra::Eop),
    Source::BookExtra(Extra::Weather),
    Source::BookKvn,
    Source::BookXml,
    Source::BookExtra(Extra::Tle),
    Source::BookExtra(Extra::Xp),
];

type Sample = (String, BTreeSet<u32>);
fn inspect(source: Source, reader: &mut dyn Read) -> Result<Sample> {
    match source {
        Source::BookKvn | Source::BookXml => {
            let (batch, ids) = book_archive::inspect_omm(source, reader, &mut std::io::sink())?;
            Ok((batch.digest, ids))
        }
        Source::BookExtra(feed @ (Extra::Tle | Extra::Xp)) => {
            let mut ids = BTreeSet::new();
            let (_, digest) = book_archive::visit_tle(feed, reader, |_, _, r| {
                ids.insert(r.norad_id);
                Ok(())
            })?;
            Ok((digest, ids))
        }
        _ => Err("unexpected reference source".into()),
    }
}

fn publish(
    db: &mut Connection,
    source: Source,
    lease: &Lease,
    response: Response<Sample>,
) -> Result<Value> {
    let (digest, ids) = response.body.ok_or("reference requires a body")?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let key = source.key();
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS orbit_reference(
        source_id TEXT PRIMARY KEY, fetch_id TEXT NOT NULL, objects INTEGER NOT NULL,
        json_received INTEGER,json_objects INTEGER,shared INTEGER,modified TEXT)",
    )?;
    let prior: Option<String> = tx
        .query_row(
            "SELECT modified FROM orbit_reference WHERE source_id=?",
            [key],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let modified = response.validators.modified.as_deref();
    if let Some(new) = modified {
        for old in [prior.as_deref(), lease.modified.as_deref()]
            .into_iter()
            .flatten()
        {
            if httpdate::parse_http_date(old)? > httpdate::parse_http_date(new)? {
                return Err("older Last-Modified".into());
            }
        }
    }
    if tx.execute(
        "UPDATE public_sync SET error=NULL WHERE feed=? AND checked=?",
        params![key, lease.checked],
    )? != 1
    {
        return Err("superseded reference".into());
    }
    // Compare in the transaction that records the result. An absent or
    // incomplete JSON projection is unknown, never zero common objects.
    let mut coverage = None;
    if tx.table_exists(None, "sb_omm")? {
        let baseline:Option<(i64,u32)>=tx.query_row(
        "SELECT received,rows FROM public_sync WHERE feed='spacebook-omm' AND received>0 AND rows>0",
        [],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((received, n)) = baseline {
            let mut q = tx
                .prepare("SELECT DISTINCT norad FROM sb_omm WHERE norad BETWEEN 1 AND 999999999")?;
            let mut seen = 0;
            let mut shared = 0u32;
            for id in q.query_map([], |r| r.get::<_, u32>(0))? {
                seen += 1;
                shared += u32::from(ids.contains(&id?));
            }
            if n == seen {
                coverage = Some((received, n, shared));
            }
        }
    }
    tx.execute("INSERT OR REPLACE INTO orbit_reference(source_id,fetch_id,objects,json_received,json_objects,shared,modified)
        VALUES(?,?,?,?,?,?,?)",params![key,lease.fetch,u32::try_from(ids.len())?,coverage.map(|c|c.0),coverage.map(|c|c.1),coverage.map(|c|c.2),modified])?;
    sync::complete(
        tx,
        key,
        &lease.fetch,
        ids.len(),
        &digest,
        response.bytes,
        &Validators::default(),
    )
}

pub(crate) fn poll(db: &mut Connection, source: Source) -> Result<Value> {
    if !SOURCES.contains(&source) {
        return Err("unsupported reference".into());
    }
    let Some(lease) = claim(db, source, now()?)? else {
        return Ok(json!({"status":"not_due"}));
    };
    if let Source::BookExtra(Extra::Eop | Extra::Weather) = source {
        let result = environment::refresh(db, source, &lease);
        return complete(db, source, lease, result);
    }
    let result = source
        .client()
        .stream(source.url(), &Validators::default(), source.limit(), |r| {
            inspect(source, r)
        })
        .and_then(|response| publish(db, source, &lease, response));
    complete(db, source, lease, result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_keeps_projection_and_archive_separate() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        prepare(&db)?;
        db.execute_batch(
            "CREATE TABLE sb_omm(norad INTEGER PRIMARY KEY);
          INSERT INTO sb_omm VALUES(10),(20);
          INSERT INTO public_sync(feed,checked,received,rows) VALUES('spacebook-omm',1,1000,2);
          INSERT INTO public_checkpoint VALUES('spacebook-omm-kvn',2,'archive');",
        )?;
        let source = Source::BookKvn;
        let at = now()?;
        let lease = claim(&mut db, source, at)?.unwrap();
        let response = || Response {
            body: Some(("a".repeat(64), BTreeSet::from([20, 30, 40]))),
            bytes: 80,
            validators: Validators::default(),
        };
        publish(&mut db, source, &lease, response())?;
        assert!(claim(&mut db, source, at + 1000)?.is_none());
        let read = |db: &Connection| -> Result<_> {
            Ok(
                spacesafety_catalogue::assessment::feeds::FeedCheck::read(db, now()? + 1000)?
                    .into_iter()
                    .find(|c| c.id == source.key())
                    .unwrap()
                    .orbit_reference,
            )
        };
        let r = read(&db)?.unwrap();
        assert_eq!((r.objects, r.json_objects, r.shared), (3, 2, 1));
        db.execute("UPDATE orbit_reference SET shared=4", [])?;
        assert!(read(&db)?.is_none());
        db.execute("UPDATE orbit_reference SET shared=1", [])?;
        assert!(db.query_row("SELECT objects=3 AND shared=1 AND json_objects=2 AND json_received=1000 AND path IS NULL AND records=3
            FROM orbit_reference JOIN source_fetches ON fetch_id=id",[],|r|r.get::<_,bool>(0))?);
        assert!(
            db.query_row("SELECT sha256='archive' FROM public_checkpoint", [], |r| {
                r.get::<_, bool>(0)
            })?
        );
        assert!(db.query_row("SELECT count(*)=2 FROM sb_omm", [], |r| r.get::<_, bool>(0))?);
        let stale = claim(&mut db, source, at + 86400000)?.unwrap();
        let newer = claim(&mut db, source, at + 172800000)?.unwrap();
        assert!(publish(&mut db, source, &stale, response()).is_err());
        db.execute("DELETE FROM sb_omm WHERE norad=20", [])?;
        publish(&mut db, source, &newer, response())?;
        assert!(db.query_row(
            "SELECT count(*)=1 AND shared IS NULL FROM orbit_reference",
            [],
            |r| r.get::<_, bool>(0)
        )?);
        assert!(read(&db)?.is_none());
        assert!(inspect(source, &mut &b"CCSDS_OCM_VERS = 3.0"[..]).is_err());
        assert!(poll(&mut db, Source::BookOmm).is_err());
        Ok(())
    }
}
