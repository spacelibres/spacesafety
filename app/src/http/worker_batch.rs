//! Bounded, read-only worker export. Never pass the token to SQLite or logs.
use super::*;
use std::io::Write;
use subtle::ConstantTimeEq;

pub(super) const PATH: &str = "/api/internal/trajectory/batch";
pub(super) fn authorize(fp: &str, headers: &hyper::HeaderMap) -> Api<()> {
    let denied = || Failure::forbidden("worker access denied");
    let pin = env::var("SPACE_SAFETY_WORKER_FINGERPRINT").map_err(|_| denied())?;
    let secret = env::var("SPACE_SAFETY_WORKER_TOKEN").map_err(|_| denied())?;
    let mut tokens = headers.get_all("x-worker-token").iter();
    let supplied = tokens.next().ok_or_else(denied)?;
    if !pin.eq_ignore_ascii_case(fp)
        || secret.trim().is_empty()
        || tokens.next().is_some()
        || !bool::from(
            Sha256::digest(secret.as_bytes()).ct_eq(&Sha256::digest(supplied.as_bytes())),
        )
    {
        return Err(denied());
    }
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestIds {
    ids: Vec<String>,
}
#[derive(serde::Serialize)]
struct Feed<'a> {
    id: &'a str,
    object_id: &'a str,
    object_name: &'a str,
    hard_body_radius_km: f64,
    state_source: &'a str,
    format: &'a str,
    has_covariance: bool,
    file: &'a str,
}

// Bound the escaped JSON too. Never send a partial array.
struct Output(Vec<u8>, usize);
impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.1 - self.0.len() {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Output {
    fn large(&self) -> Failure {
        Failure(
            413,
            "payload_too_large",
            "split trajectory batch".into(),
            json!({"max_response_bytes":self.1}),
        )
    }
    fn push(&mut self, s: &str) -> Api<()> {
        self.write_all(s.as_bytes()).map_err(|_| self.large())
    }
    fn encode(&mut self, item: impl serde::Serialize) -> Api<()> {
        serde_json::to_writer(&mut *self, &item).map_err(|_| self.large())
    }
}
pub(super) fn read(bytes: Bytes) -> Api<Reply> {
    let request: RequestIds =
        serde_json::from_slice(&bytes).map_err(|_| Failure::bad("expected ids array"))?;
    if request.ids.len() > 64
        || request
            .ids
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 128)
    {
        return Err(Failure::bad(
            "expected up to 64 nonempty IDs of at most 128 bytes each",
        ));
    }
    let mut db = database(false)?;
    let tx = db.transaction()?;
    let body = export(&tx, &request.ids, MAX_BODY)?;
    tx.commit()?;
    lists::response(body)
}
fn export(db: &Connection, ids: &[String], limit: usize) -> Api<Vec<u8>> {
    let mut out = Output(Vec::new(), limit);
    let mut lookup = db.prepare(
        "SELECT t.id,t.object_id,coalesce(o.object_name,t.object_id),
        coalesce(o.hard_body_radius,0),t.state_source,t.file_format,t.has_covariance,
        CASE WHEN length(CAST(f.file_text AS BLOB))<=?3 THEN f.file_text END,t.companion_id
        FROM trajectories t JOIN trajectory_files f ON f.trajectory_id=t.id
        LEFT JOIN objects o ON o.id=t.object_id AND o.operator_id=t.operator_id
        WHERE t.id=?1 AND (?2 IS NULL OR EXISTS(
          SELECT 1 FROM trajectories p WHERE p.id=?2 AND p.object_id=t.object_id
          AND p.operator_id=t.operator_id AND p.id<>t.id))",
    )?;
    let mut companions = Vec::new();
    out.push("{\"trajectories\":[")?;
    let mut comma = false;
    for (i, id) in ids.iter().enumerate() {
        if ids[..i].contains(id) {
            continue;
        }
        let mut rows = lookup.query(rusqlite::params![
            id,
            None::<String>,
            (limit - out.0.len()) as i64
        ])?;
        if let Some(row) = rows.next()? {
            if comma {
                out.push(",")?
            }
            comma = true;
            emit(&mut out, row)?;
            if let Some(other) = row.get::<_, Option<String>>(8)? {
                companions.push((id, other))
            }
        }
    }
    out.push("]")?;
    if !ids.is_empty() {
        out.push(",\"companions\":{")?;
        for (i, (id, other)) in companions.iter().enumerate() {
            if i > 0 {
                out.push(",")?
            }
            out.encode(id)?;
            out.push(":")?;
            let mut rows =
                lookup.query(rusqlite::params![other, id, (limit - out.0.len()) as i64])?;
            if !ids.contains(other)
                && let Some(row) = rows.next()?
            {
                emit(&mut out, row)?
            } else {
                out.push("null")?
            }
        }
        out.push("}")?;
    }
    out.push("}")?;
    Ok(out.0)
}
fn emit(out: &mut Output, row: &rusqlite::Row<'_>) -> Api<()> {
    let text = |i: usize| row.get_ref(i)?.as_str().map_err(|_| Failure::internal());
    if matches!(row.get_ref(7)?, rusqlite::types::ValueRef::Null) {
        return Err(out.large());
    }
    out.encode(Feed {
        id: text(0)?,
        object_id: text(1)?,
        object_name: text(2)?,
        hard_body_radius_km: row.get::<_, f64>(3)? / 1000.,
        state_source: text(4)?,
        format: text(5)?,
        has_covariance: row.get(6)?,
        file: text(7)?,
    })
}

#[test]
fn escaped_bytes_count_toward_limit() {
    let mut out = Output(Vec::new(), 8);
    assert_eq!(out.encode("\n\n\n\n").unwrap_err().0, 413);
    assert!(out.0.len() <= 8);
}
#[test]
#[ignore = "requires a local observed ITC snapshot"]
fn observed_worker_export() {
    let mut db = database(false).unwrap();
    let tx = db.transaction().unwrap();
    let (id,len):(String,i64)=tx.query_row("SELECT t.id,length(CAST(f.file_text AS BLOB)) FROM trajectories t JOIN trajectory_files f ON f.trajectory_id=t.id JOIN itc_origins i ON i.trajectory_id=t.id
        WHERE t.file_format='itc' AND length(CAST(f.file_text AS BLOB))>256
        ORDER BY i.epoch DESC,t.id LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    let ids = [id];
    assert_eq!(export(&tx, &ids, 256).unwrap_err().0, 413);
    let bytes = export(&tx, &ids, MAX_BODY).unwrap();
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    let item = &result["trajectories"][0];
    assert_eq!(item["id"], ids[0]);
    assert_eq!(item["file"].as_str().unwrap().len() as i64, len);
}
