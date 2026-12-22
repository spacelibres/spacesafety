use super::Endpoint;
use crate::{Result, store, sync, transport::Validators};
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};
pub(crate) struct Lease {
    source: String,
    pub(crate) id: String,
}
pub(crate) enum Claim {
    Skip(&'static str),
    Start(Lease),
}
impl Lease {
    pub(crate) fn acquire(
        db: &mut Connection,
        endpoint: Endpoint,
        label: &str,
        kind: &str,
        key: &str,
    ) -> Result<Claim> {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ms = store::now_ms()?;
        let plan = endpoint.plan(&tx, ms)?;
        if plan.status != "due" {
            return Ok(Claim::Skip(plan.status));
        }
        let at = store::utc(&tx, ms)?;
        let source = endpoint.id();
        let format = "json";
        if matches!(endpoint, Endpoint::Track(crate::space_track::Feed::Gp)) {
            tx.execute(
                "UPDATE data_sources SET format=? WHERE id=?",
                params![format, source],
            )?;
        }
        tx.execute("INSERT INTO data_sources(id,label,kind,format,credential_env,refresh_minutes,created_at,updated_at)
            VALUES(?1,?2,?3,?7,?4,?5,?6,?6) ON CONFLICT(id) DO NOTHING",params![source,label,kind,key,plan.minutes,at,format])?;
        tx.execute("UPDATE source_fetches SET status='aborted',finished_at=?1,error='expired lease' WHERE source_id=?2 AND status='running'",params![at,source])?;
        let id = store::uuid(&tx)?;
        tx.execute("INSERT INTO source_fetches(id,source_id,started_at,seq) SELECT ?1,?2,?3,coalesce(max(seq),0)+1 FROM source_fetches",params![id,source,at])?;
        tx.execute(
            "UPDATE data_sources SET last_attempt_at=?1,updated_at=?1 WHERE id=?2",
            params![at, source],
        )?;
        tx.commit()?;
        Ok(Claim::Start(Self { source, id }))
    }

    pub(crate) fn publish(
        &self,
        db: &mut Connection,
        bytes: i64,
        digest: &str,
        replace: impl FnOnce(&rusqlite::Transaction, &str) -> Result<usize>,
    ) -> Result<Value> {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let at = store::utc(&tx, store::now_ms()?)?;
        let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM source_fetches WHERE id=? AND source_id=? AND status='running')",params![self.id,self.source],|r|r.get(0))?;
        if !valid {
            return Err("superseded".into());
        }
        let n = replace(&tx, &at)?;
        sync::complete(
            tx,
            &self.source,
            &self.id,
            n,
            digest,
            bytes,
            &Validators::default(),
        )
    }
    pub(crate) fn fail(&self, db: &mut Connection, reason: &'static str) -> Result<Value> {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let at = store::utc(&tx, store::now_ms()?)?;
        if tx.execute("UPDATE source_fetches SET status='failed',finished_at=?,error=? WHERE id=? AND status='running'",params![at,reason,self.id])?==1{
            tx.execute("UPDATE data_sources SET last_error=?,updated_at=? WHERE id=?",params![reason,at,self.source])?;
        }
        tx.commit()?;
        Ok(json!({"status":"failed","reason":reason}))
    }
}
