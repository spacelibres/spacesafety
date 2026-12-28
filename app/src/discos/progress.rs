use super::*;
use crate::field_audit::input::{DISCOS, Input};

#[derive(Serialize, Deserialize)]
pub(super) struct Cursor {
    opened: i64,
    resource: usize,
    pub page: u32,
    #[serde(default)]
    ordered_objects: bool,
    #[serde(default)]
    last_object_id: Option<u64>,
    total: Option<u32>,
    expected: Option<i64>,
    resource_rows: i64,
    records: i64,
    bytes: i64,
    expanded: u64,
    hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    archive: Option<Box<archive::State>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    audit: Option<Box<Input>>,
}
impl Cursor {
    fn new(now: i64) -> Self {
        Self {
            opened: now,
            resource: 0,
            page: 1,
            ordered_objects: true,
            last_object_id: None,
            total: None,
            expected: None,
            resource_rows: 0,
            records: 0,
            bytes: 0,
            expanded: 0,
            hash: String::new(),
            archive: None,
            audit: None,
        }
    }
}
pub(super) struct Job {
    group: Group,
    source: String,
    fetch: String,
    owner: String,
    pub cursor: Cursor,
}
pub(super) enum Claim {
    Skip(&'static str),
    Work(Job),
}
impl Job {
    pub fn resource(&self) -> Result<&'static str> {
        self.group
            .paths()
            .get(self.cursor.resource)
            .copied()
            .ok_or_else(|| "bad DISCOS cursor".into())
    }
    pub fn claim(
        db: &mut Connection,
        group: Group,
        root: Option<&std::path::Path>,
    ) -> Result<Claim> {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = store::now_ms()?;
        let plan = Endpoint::Discos(group).plan(&tx, now)?;
        if plan.status != "due" {
            return Ok(Claim::Skip(plan.status));
        }
        let source = group.id();
        let destination = root.map(archive::destination).transpose()?;
        let stamp = store::utc(&tx, now)?;
        let previous = tx
            .query_row(
                "SELECT fetch,cursor FROM discos_work WHERE source=?",
                [&source],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        let mut fetch = None;
        let mut cursor = None;
        if let Some((id, state)) = previous {
            let running:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM source_fetches WHERE id=? AND source_id=? AND status='running')",params![id,source],|r|r.get(0))?;
            if let Ok(c) = serde_json::from_str::<Cursor>(&state)
                && (group != Group::Objects || c.ordered_objects)
                && c.audit.as_ref().is_none_or(|a| a.valid(DISCOS))
                && (0..86_400_000).contains(&(now.saturating_sub(c.opened)))
                && c.resource < group.paths().len()
                && (1..=MAX_PAGE).contains(&c.page)
            {
                if c.archive.as_ref().map(|a| &a.root) != destination.as_ref() {
                    return Ok(Claim::Skip("checkpoint_conflict"));
                }
                cursor = Some(c);
                if running {
                    fetch = Some(id);
                }
            } else if running {
                tx.execute("UPDATE source_fetches SET status='aborted',finished_at=?,error='expired cursor' WHERE id=?",params![stamp,id])?;
            }
        }
        if cursor.is_none() {
            tx.execute("DELETE FROM discos_archive_stage WHERE source=?", [&source])?;
            tx.execute("DELETE FROM discos_stage WHERE source=?", [&source])?;
        }
        let cursor = cursor.unwrap_or_else(|| {
            let mut c = Cursor::new(now);
            c.archive = destination.map(archive::State::new).map(Box::new);
            c
        });
        tx.execute("INSERT INTO data_sources(id,label,kind,format,credential_env,refresh_minutes,created_at,updated_at) VALUES(?1,?2,'discos','json',?3,1440,?4,?4) ON CONFLICT(id) DO NOTHING",params![source,group.name(),KEY,stamp])?;
        let fetch = if let Some(id) = fetch {
            id
        } else {
            let id = store::uuid(&tx)?;
            tx.execute("INSERT INTO source_fetches(id,source_id,started_at,seq) SELECT ?1,?2,?3,coalesce(max(seq),0)+1 FROM source_fetches",params![id,source,stamp])?;
            id
        };
        let owner = store::uuid(&tx)?;
        tx.execute("INSERT OR REPLACE INTO discos_work(source,fetch,owner,expires,cursor) VALUES(?,?,?,?,?)",params![source,fetch,owner,now+TTL,serde_json::to_string(&cursor)?])?;
        tx.execute(
            "UPDATE data_sources SET last_attempt_at=?1,updated_at=?1,last_error=NULL WHERE id=?2",
            params![stamp, source],
        )?;
        tx.commit()?;
        Ok(Claim::Work(Self {
            group,
            source,
            fetch,
            owner,
            cursor,
        }))
    }
    fn owns(&self, tx: &Transaction) -> Result<bool> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM discos_work w JOIN source_fetches f ON w.fetch=f.id
            WHERE w.source=? AND w.fetch=? AND w.owner=? AND f.status='running')",
            params![self.source, self.fetch, self.owner],
            |r| r.get(0),
        )?)
    }
    pub fn fail(
        &self,
        db: &mut Connection,
        reason: &str,
        reset: bool,
        pause: i64,
    ) -> Result<Value> {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !self.owns(&tx)? {
            return Ok(json!({"status":"failed","reason":"superseded"}));
        }
        let now = store::now_ms()?;
        let stamp = store::utc(&tx, now)?;
        if reset {
            tx.execute(
                "DELETE FROM discos_archive_stage WHERE source=?",
                [&self.source],
            )?;
            tx.execute("DELETE FROM discos_stage WHERE source=?", [&self.source])?;
            tx.execute("DELETE FROM discos_work WHERE source=?", [&self.source])?;
        } else {
            tx.execute(
                "UPDATE discos_work SET owner='',expires=0 WHERE source=?",
                [&self.source],
            )?;
        }
        if pause > 0 {
            tx.execute("INSERT INTO discos_pause(id,until_ms) VALUES(1,?) ON CONFLICT(id) DO UPDATE SET until_ms=max(until_ms,excluded.until_ms)",[now.saturating_add(pause)])?;
        }
        tx.execute(
            "UPDATE source_fetches SET status='failed',finished_at=?,error=? WHERE id=?",
            params![stamp, reason, self.fetch],
        )?;
        tx.execute(
            "UPDATE data_sources SET last_attempt_at=?1,updated_at=?1,last_error=?2 WHERE id=?3",
            params![stamp, reason, self.source],
        )?;
        tx.commit()?;
        Ok(json!({"status":"failed","reason":reason,"resume":!reset}))
    }
    pub fn accept(
        &mut self,
        db: &mut Connection,
        body: &[u8],
        bytes: i64,
        yield_now: bool,
    ) -> Result<Option<Value>> {
        self.cursor.expanded = self
            .cursor
            .expanded
            .checked_add(body.len() as u64)
            .filter(|n| *n <= 256 * 1024 * 1024)
            .ok_or("group limit")?;
        let doc: Value = serde_json::from_slice(body)?;
        let rows = doc["data"].as_array().ok_or("missing data")?;
        let meta = &doc["meta"]["pagination"];
        let resource = self.resource()?;
        let c = &mut self.cursor;
        if !doc["errors"].is_null() || rows.len() > 100 {
            return Err("invalid response".into());
        }
        if !meta["totalPages"].is_null() {
            let total = meta["totalPages"]
                .as_u64()
                .filter(|n| (1..=MAX_PAGE as u64).contains(n))
                .ok_or("invalid total")? as u32;
            if total < c.page || c.total.is_some_and(|n| n != total) {
                return Err("changed pagination".into());
            }
            c.total = Some(total);
        }
        for field in ["totalElements", "totalRecords"] {
            if !meta[field].is_null() {
                let expected = meta[field]
                    .as_i64()
                    .filter(|n| *n > 0)
                    .ok_or("invalid size")?;
                if c.expected.is_some_and(|n| n != expected) {
                    return Err("changed count".into());
                }
                c.expected = Some(expected);
            }
        }
        if (!meta["currentPage"].is_null() && meta["currentPage"].as_u64() != Some(c.page as u64))
            || rows.is_empty()
                && (c.page == 1 || c.total.is_some() || !doc["links"]["next"].is_null())
        {
            return Err("incomplete page".into());
        }
        let done = c.total == Some(c.page) || rows.is_empty();
        if resource == "objects" && (!meta["pageSize"].is_null() || c.last_object_id.is_some()) {
            if meta["pageSize"].as_u64() != Some(100)
                || (c.page > 1 && c.last_object_id.is_none())
                || (!done && c.total.is_some() && rows.len() != 100)
            {
                return Err("unexpected DISCOS page size".into());
            }
            for row in rows {
                let id = row["id"]
                    .as_str()
                    .and_then(|v| v.parse::<u64>().ok())
                    .ok_or("invalid DISCOS object id")?;
                if c.last_object_id.is_some_and(|last| id <= last) {
                    return Err("DISCOS object order changed".into());
                }
                c.last_object_id = Some(id);
            }
        }
        if c.archive.is_some() && done && !doc["links"]["next"].is_null() {
            return Err("archive has a continuation".into());
        }
        c.resource_rows += rows.len() as i64;
        if c.expected
            .is_some_and(|n| c.resource_rows > n || done && c.resource_rows != n)
        {
            return Err("incomplete count".into());
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM discos_work WHERE source=? AND owner=? AND fetch=?)",
            params![self.source, self.owner, self.fetch],
            |r| r.get::<_, bool>(0),
        )? {
            return Err("superseded".into());
        }
        let audit = if self.group == Group::Objects {
            Some(
                c.audit
                    .get_or_insert_with(|| Box::new(Input::new(DISCOS)))
                    .as_mut(),
            )
        } else {
            None
        };
        projection::stage(&tx, self.group, resource, rows, audit)?;
        if let Some(a) = &mut c.archive {
            a.stage(&tx, &self.source, resource, rows)?;
        }
        c.records += rows.len() as i64;
        c.bytes = c.bytes.checked_add(bytes).ok_or("length overflow")?;
        c.hash = format!(
            "{:x}",
            Sha256::new()
                .chain_update(&c.hash)
                .chain_update(resource)
                .chain_update(c.page.to_be_bytes())
                .chain_update(body)
                .finalize()
        );
        let now = store::now_ms()?;
        let at = store::utc(&tx, now)?;
        if done {
            if c.resource + 1 == self.group.paths().len() {
                let saved = c
                    .archive
                    .as_ref()
                    .map(|a| a.publish(&tx, &self.source, &self.fetch, c.records))
                    .transpose()?;
                let count = projection::publish(&tx, self.group, &at, c.records)?;
                let numbered = if self.group == Group::Objects {
                    c.audit
                        .as_ref()
                        .ok_or("missing object audit")?
                        .save(&tx, DISCOS, &at, count)?;
                    Some(
                        tx.query_row("SELECT count(norad_id) FROM discos_objects", [], |r| {
                            r.get::<_, i64>(0)
                        })?,
                    )
                } else {
                    None
                };
                tx.execute(
                    "DELETE FROM discos_archive_stage WHERE source=?",
                    [&self.source],
                )?;
                tx.execute("DELETE FROM discos_stage WHERE source=?", [&self.source])?;
                tx.execute("DELETE FROM discos_work WHERE source=?", [&self.source])?;
                let mut report = sync::complete(
                    tx,
                    &self.source,
                    &self.fetch,
                    count,
                    saved.as_ref().map_or(&c.hash, |(_, hash)| hash),
                    c.bytes,
                    &Validators::default(),
                )?;
                if let Some((file, hash)) = saved {
                    file.commit(&mut report);
                    report["archive_sha256"] = json!(hash);
                    report["page_chain_sha256"] = json!(c.hash);
                }
                report["received"] = json!(c.records);
                if let Some(n) = numbered {
                    report["field_audit"] = json!(c.audit);
                    report["numbered"] = json!(n);
                    report["unlinked"] = json!(c.records - n);
                }
                return Ok(Some(report));
            }
            c.resource += 1;
            c.page = 1;
            c.total = None;
            c.expected = None;
            c.resource_rows = 0;
        } else {
            if c.page >= MAX_PAGE {
                return Err("page limit".into());
            }
            c.page += 1;
        }
        let until = if yield_now { 0 } else { now + TTL };
        tx.execute(
            "UPDATE discos_work SET cursor=?,expires=?,owner=? WHERE source=?",
            params![
                serde_json::to_string(&c)?,
                until,
                if yield_now { "" } else { &self.owner },
                self.source
            ],
        )?;
        tx.execute(
            "UPDATE data_sources SET last_attempt_at=?1,updated_at=?1 WHERE id=?2",
            params![at, self.source],
        )?;
        if tx.execute(
            "UPDATE source_fetches SET bytes=?,records=? WHERE id=? AND status='running'",
            params![c.bytes, c.records, self.fetch],
        )? != 1
        {
            return Err("lost fetch".into());
        }
        tx.commit()?;
        Ok(yield_now.then(||json!({"status":"partial","staged":c.records,"next_resource":self.group.paths()[c.resource],"next_page":c.page,"wire_bytes":c.bytes})))
    }
}
