//! A short SQLite lease prevents overlapping polls. Never keep a writer lock during HTTP.
use crate::{
    Result,
    store::{self, Feed},
    transport::{Client, Response, Validators},
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

impl Feed {
    fn id(self) -> &'static str {
        match self {
            Self::Weather => "celestrak-sw-csv",
            Self::Orientation => "celestrak-eop-csv",
        }
    }
    fn url(self) -> &'static str {
        match self {
            Self::Weather => "https://celestrak.org/SpaceData/SW-Last5Years.csv",
            Self::Orientation => "https://celestrak.org/SpaceData/EOP-Last5Years.csv",
        }
    }
}

struct Lease {
    id: String,
    digest: Option<String>,
    validators: Validators,
}
enum Decision {
    Skip(&'static str),
    Fetch(Lease),
}

struct Ledger<'a>(&'a mut Connection);
impl<'a> Ledger<'a> {
    fn new(db: &'a mut Connection) -> Result<Self> {
        db.execute_batch(include_str!("environment.sql"))?;
        db.execute_batch(include_str!("ledger.sql"))?;
        Ok(Self(db))
    }

    fn begin(&mut self, feed: Feed) -> Result<Decision> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now: String = tx.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |r| {
            r.get(0)
        })?;
        tx.execute("INSERT INTO data_sources(id,label,kind,format,refresh_minutes,notes,created_at,updated_at)
            VALUES(?1,?2,'public','csv',1440,?3,?4,?4) ON CONFLICT(id) DO NOTHING",params![feed.id(),feed.label(),feed.url(),now])?;
        let enabled: bool = tx.query_row(
            "SELECT enabled FROM data_sources WHERE id=?",
            [feed.id()],
            |r| r.get(0),
        )?;
        if !enabled {
            return Ok(Decision::Skip("disabled"));
        }
        tx.execute("UPDATE source_fetches SET status='aborted',finished_at=?1,error='expired lease'
            WHERE source_id=?2 AND status='running' AND datetime(started_at)<datetime('now','-5 minutes')",params![now,feed.id()])?;
        let running: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM source_fetches WHERE source_id=? AND status='running')",
            [feed.id()],
            |r| r.get(0),
        )?;
        if running {
            return Ok(Decision::Skip("running"));
        }
        let backoff: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM data_sources WHERE id=? AND last_error IS NOT NULL
            AND datetime(last_attempt_at)>datetime('now','-15 minutes'))",
            [feed.id()],
            |r| r.get(0),
        )?;
        if backoff {
            return Ok(Decision::Skip("retry_later"));
        }
        let digest: Option<String> = tx
            .query_row(
                "SELECT sha256 FROM environment_snapshot WHERE source=?",
                [feed.label()],
                |r| r.get(0),
            )
            .optional()?;
        let last: Option<(bool, Validators)> = tx
            .query_row(
                "SELECT (julianday('now')-julianday(f.finished_at))*1440 < d.refresh_minutes,
            f.etag,f.last_modified FROM source_fetches f JOIN data_sources d ON d.id=f.source_id
            WHERE f.source_id=?1 AND f.sha256=?2 AND f.status IN ('ok','unchanged')
            ORDER BY f.finished_at DESC, f.seq DESC LIMIT 1",
                params![feed.id(), digest],
                |r| {
                    Ok((
                        r.get(0)?,
                        Validators {
                            etag: r.get(1)?,
                            modified: r.get(2)?,
                        },
                    ))
                },
            )
            .optional()?;
        if matches!(last, Some((true, _))) {
            return Ok(Decision::Skip("not_due"));
        }
        let id: String = tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
        tx.execute("INSERT INTO source_fetches(id,source_id,started_at,seq) SELECT ?1,?2,?3,coalesce(max(seq),0)+1 FROM source_fetches",params![id,feed.id(),now])?;
        tx.execute(
            "UPDATE data_sources SET last_attempt_at=?1,updated_at=?1 WHERE id=?2",
            params![now, feed.id()],
        )?;
        tx.commit()?;
        Ok(Decision::Fetch(Lease {
            id,
            digest,
            validators: last.map(|(_, v)| v).unwrap_or_default(),
        }))
    }

    fn finish(&mut self, feed: Feed, lease: &Lease, response: Response) -> Result<Value> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<String> = tx
            .query_row(
                "SELECT sha256 FROM environment_snapshot WHERE source=?",
                [feed.label()],
                |r| r.get(0),
            )
            .optional()?;
        if current != lease.digest {
            return Err("snapshot changed during download".into());
        }
        let (count, digest) = match response.body {
            Some(text) => feed.apply(&tx, &text)?,
            None => (0, current.ok_or("304 without a local snapshot")?),
        };
        complete(
            tx,
            feed.id(),
            &lease.id,
            count,
            &digest,
            response.bytes,
            &response.validators,
        )
    }

    fn poll(
        &mut self,
        feed: Feed,
        fetch: impl FnOnce(&Validators) -> Result<Response>,
    ) -> Result<Value> {
        let mut report = match self.begin(feed)? {
            Decision::Skip(reason) => json!({"status":reason,"wire_bytes":0}),
            Decision::Fetch(lease) => {
                match fetch(&lease.validators)
                    .and_then(|response| self.finish(feed, &lease, response))
                {
                    Ok(value) => value,
                    Err(err) => {
                        let tx = self.0.transaction()?;
                        let message: String = err.to_string().chars().take(300).collect();
                        if tx.execute("UPDATE source_fetches SET status='failed',error=?1,finished_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
                             WHERE id=?2 AND status='running'",params![message,lease.id])?==1{
                            tx.execute("UPDATE data_sources SET last_error=?1,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=?2",params![message,feed.id()])?;
                        }
                        tx.commit()?;
                        json!({"status":"failed","error":message})
                    }
                }
            }
        };
        report["url"] = json!(feed.url());
        let (checked, attempt, error): (Option<String>, Option<String>, Option<String>) =
            self.0.query_row(
                "SELECT last_success_at,last_attempt_at,last_error FROM data_sources WHERE id=?",
                [feed.id()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
        report["last_check_utc"] = json!(checked);
        report["last_attempt_utc"] = json!(attempt);
        report["last_error"] = json!(error);
        report["snapshot"]=self.0.query_row("SELECT last_observed,sha256,observations,
            CAST(julianday(date('now'))-julianday(last_observed) AS INTEGER) FROM environment_snapshot WHERE source=?",[feed.label()],|r|{
            let age:i64=r.get(3)?;
            Ok(json!({"last_observed_utc":r.get::<_,String>(0)?,"sha256":r.get::<_,String>(1)?,"observations":r.get::<_,i64>(2)?,"age_days":age,"stale":!(0..=2).contains(&age)}))
        }).optional()?.unwrap_or(Value::Null);
        Ok(report)
    }
}

pub fn run() -> Result<Value> {
    let mut db = store::open()?;
    let mut ledger = Ledger::new(&mut db)?;
    let client = Client::new();
    let mut report = json!({});
    for feed in [Feed::Weather, Feed::Orientation] {
        report[feed.id()] = ledger.poll(feed, |validators| client.fetch(feed.url(), validators))?;
    }
    Ok(report)
}

pub(crate) fn complete(
    tx: rusqlite::Transaction,
    source_id: &str,
    lease_id: &str,
    count: usize,
    digest: &str,
    bytes: i64,
    validators: &Validators,
) -> Result<Value> {
    let status = if count == 0 { "unchanged" } else { "ok" };
    if tx.execute("UPDATE source_fetches SET status=?1,bytes=?2,records=?3,sha256=?4,etag=?5,last_modified=?6,
             finished_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=?7 AND status='running'",
             params![status,bytes,i64::try_from(count)?,digest,validators.etag,validators.modified,lease_id])?!=1{
            return Err("lease expired".into())
        }
    tx.execute(
        "UPDATE data_sources SET last_success_at=strftime('%Y-%m-%dT%H:%M:%fZ','now'),
            last_error=NULL,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=?",
        [source_id],
    )?;
    tx.commit()?;
    Ok(json!({"status":status,"wire_bytes":bytes,"processed":count}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn response(data: Option<String>) -> Result<Response> {
        Ok(Response {
            bytes: data.as_ref().map_or(0, |s| s.len() as i64),
            body: data,
            validators: Validators {
                etag: Some("\"sw1\"".into()),
                modified: None,
            },
        })
    }
    fn due(ledger: &Ledger) -> Result<()> {
        ledger.0.execute(
            "UPDATE source_fetches SET finished_at=datetime('now','-2 days')",
            [],
        )?;
        Ok(())
    }
    #[test]
    fn ledger_tracks_304_and_identical_content() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        let mut l = Ledger::new(&mut db)?;
        let feed = Feed::Weather;
        let data = crate::weather::tests::csv();
        let a = l.poll(feed, |_| response(Some(data.clone())))?;
        assert_eq!(a["status"], "ok");
        assert_eq!(a["processed"], 81);
        assert_eq!(l.poll(feed, |_| panic!("not due"))?["status"], "not_due");
        due(&l)?;
        let b = l.poll(feed, |v| {
            assert_eq!(v.etag.as_deref(), Some("\"sw1\""));
            response(None)
        })?;
        assert_eq!(b["wire_bytes"], 0);
        assert_eq!(b["status"], "unchanged");
        assert_eq!(
            l.poll(feed, |_| panic!("304 advances cadence"))?["status"],
            "not_due"
        );
        due(&l)?;
        let c = l.poll(feed, |_| response(Some(data)))?;
        assert_eq!(c["status"], "unchanged");
        assert_eq!(c["processed"], 0);
        assert!(c["wire_bytes"].as_i64().unwrap() > 0);
        assert_eq!(
            l.0.query_row(
                "SELECT count(*) FROM source_fetches WHERE status='unchanged' AND bytes=0",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            1
        );
        Ok(())
    }
    #[test]
    fn malformed_response_preserves_snapshot_and_backs_off() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        let mut l = Ledger::new(&mut db)?;
        let f = Feed::Weather;
        let a = l.poll(f, |_| response(Some(crate::weather::tests::csv())))?;
        due(&l)?;
        let b = l.poll(f, |_| response(Some("<html>".into())))?;
        assert_eq!(b["status"], "failed");
        assert_eq!(b["snapshot"], a["snapshot"]);
        assert_eq!(l.poll(f, |_| panic!("backoff"))?["status"], "retry_later");
        assert_eq!(
            l.0.query_row(
                "SELECT count(*) FROM source_fetches WHERE status='failed' AND etag IS NULL",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            1
        );
        Ok(())
    }
    #[test]
    fn lease_prevents_overlap_and_recovers_from_crash() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        let mut l = Ledger::new(&mut db)?;
        let f = Feed::Weather;
        assert!(matches!(l.begin(f)?, Decision::Fetch(_)));
        assert_eq!(l.poll(f, |_| panic!("overlap"))?["status"], "running");
        l.0.execute(
            "UPDATE source_fetches SET started_at=datetime('now','-6 minutes')",
            [],
        )?;
        assert!(matches!(l.begin(f)?, Decision::Fetch(_)));
        assert_eq!(
            l.0.query_row(
                "SELECT count(*) FROM source_fetches WHERE status='aborted'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            1
        );
        l.0.execute("UPDATE data_sources SET enabled=0", [])?;
        assert_eq!(l.poll(f, |_| panic!("disabled"))?["status"], "disabled");
        Ok(())
    }
}
