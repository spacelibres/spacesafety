//! Trusted local adapter. HTTP callers must derive the operator from authentication.
use super::{norm, parse, store};
use crate::Result;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use serde_json::{Value, json};
use std::io::Read;

const MAX_FILE: usize = 4 * 1024 * 1024;

pub(crate) struct Upload<'a> {
    operator: &'a str,
    object: &'a str,
    file: &'a str,
    kind: &'a str,
    source: &'a str,
    threshold: Option<f64>,
}

pub(crate) fn detect(file: &str) -> Result<&'static str> {
    if file.is_empty() || file.len() > MAX_FILE || file.contains('\0') {
        return Err("invalid file or above 4 MiB".into());
    }
    reject_ocm(file)?;
    classify(file)
}

pub(crate) fn reject_ocm(file: &str) -> Result<()> {
    let marker = |s: &str| {
        file.as_bytes()
            .windows(s.len())
            .any(|w| w.eq_ignore_ascii_case(s.as_bytes()))
    };
    if marker("CCSDS_OCM_VERS")
        || marker("TRAJ_START")
        || marker("TRAJ_REF_FRAME")
        || marker("<ocm")
    {
        return Err("OCM storage disabled".into());
    }
    Ok(())
}

fn classify(file: &str) -> Result<&'static str> {
    if file.contains("CCSDS_OEM_VERS") {
        return Ok("oem");
    }
    for (i, line) in file.lines().take(40).enumerate() {
        let text = line.trim();
        if text.to_ascii_lowercase().contains("jspoc ephemeris report") {
            return Ok("jspoc");
        }
        if i < 8 && matches!(text, "RTN" | "RSW" | "UVW" | "EME2000" | "J2000" | "GCRF") {
            return Ok("itc");
        }
        let first = text.split_ascii_whitespace().next().unwrap_or_default();
        if first.len() == 10 && first.as_bytes()[4] == b'/' {
            return Ok("utc");
        }
    }
    Ok("nasa")
}

impl<'a> Upload<'a> {
    pub(crate) fn parse(operator: &'a str, v: &'a Value) -> Result<Self> {
        let object = v["object_id"].as_str().ok_or("missing object_id")?;
        if object.is_empty() || operator.is_empty() {
            return Err("missing operator or object".into());
        }
        let file = v["file"].as_str().ok_or("missing file")?;
        let kind = v["upload_type"].as_str().ok_or("missing upload_type")?;
        if !matches!(kind, "candidate" | "definitive" | "hypothetical") {
            return Err("invalid upload_type".into());
        }
        let source = match v.get("state_source") {
            None => "operator_ephemeris",
            Some(s) => s.as_str().ok_or("invalid state_source")?,
        };
        if !matches!(source, "operator_ephemeris" | "spacex_optical") {
            return Err("invalid state_source".into());
        }
        let threshold = match &v["auto_relinquish_pc_threshold"] {
            Value::Null => None,
            value => Some(
                value
                    .as_f64()
                    .filter(|p| (0.0..=1.0).contains(p))
                    .ok_or("invalid Pc threshold")?,
            ),
        };
        Ok(Self {
            operator,
            object,
            file,
            kind,
            source,
            threshold,
        })
    }

    fn repeated(&self, tx: &Transaction<'_>, id: &str) -> Result<Option<Value>> {
        let found=tx.query_row("SELECT
            t.object_id=?2 AND t.operator_id=?3 AND t.state_source=?4
            AND CASE WHEN t.screened_status='candidate_to_definitive' THEN 'candidate' ELSE t.upload_type END=?5
            AND t.auto_relinquish_pc_threshold IS ?6 AND t.file_format<>'ocm'
            AND EXISTS(SELECT 1 FROM trajectory_files WHERE trajectory_id=t.id AND file_text=?7),
            (SELECT count(*) FROM screening_jobs WHERE trajectory_id=t.id)
            FROM trajectories t WHERE t.id=?1",
            params![id,self.object,self.operator,self.source,self.kind,self.threshold,self.file],
            |r|Ok((r.get::<_,bool>(0)?,r.get::<_,i64>(1)?))).optional()?;
        match found {
            None => Ok(None),
            Some((true, n)) => Ok(Some(
                json!({"id":id,"status":"existing","jobs":n,"queued":0}),
            )),
            Some(_) => Err("upload ID conflict".into()),
        }
    }

    fn submit(&self, db: &mut Connection, apply: Option<&str>, now: i64) -> Result<Value> {
        let tx = db.transaction_with_behavior(if apply.is_some() {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        })?;
        let result = self.submit_in(&tx, apply, now)?;
        if apply.is_some() {
            tx.commit()?;
        }
        Ok(result)
    }

    pub(crate) fn submit_in(
        &self,
        tx: &Transaction<'_>,
        apply: Option<&str>,
        now: i64,
    ) -> Result<Value> {
        let owner: String = tx
            .query_row(
                "SELECT operator_id FROM objects WHERE id=?1",
                [self.object],
                |r| r.get(0),
            )
            .optional()?
            .ok_or("object not found")?;
        if owner != self.operator {
            return Err("operator does not own object".into());
        }
        let format = detect(self.file)?;
        let id = if let Some(id) = apply {
            let bytes = id.as_bytes();
            if bytes.len() != 36
                || bytes[14] != b'4'
                || !b"89ab".contains(&bytes[19])
                || bytes.iter().enumerate().any(|(i, b)| {
                    if matches!(i, 8 | 13 | 18 | 23) {
                        *b != b'-'
                    } else {
                        !b.is_ascii_hexdigit() || b.is_ascii_uppercase()
                    }
                })
            {
                return Err("expected lowercase UUID v4".into());
            }
            if let Some(existing) = self.repeated(tx, id)? {
                return Ok(existing);
            }
            id.to_owned()
        } else {
            store::uuid(tx)?
        };
        let (states, used_eop) = parse::decode_mode(tx, format, self.file, true)?;
        let start = states[0].epoch_ms;
        let end = states.last().unwrap().epoch_ms;
        if !(42_000..=21 * 86_400_000).contains(&(end - start)) || end < now - 86_400_000 {
            return Err("invalid or expired trajectory window".into());
        }
        if states
            .iter()
            .any(|s| norm(s.state.r) < 6478.137 || norm(s.state.v) > 70.)
        {
            return Err("outside screening domain".into());
        }
        let points = states.len() as i64;
        let cov = states
            .iter()
            .filter(|s| s.position_covariance_km2.is_some())
            .count() as i64;
        let at = store::utc(tx, now)?;
        if self.kind != "hypothetical" {
            let conflict:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM trajectories WHERE object_id=?1 AND state_source=?2
                AND upload_type IN ('candidate','definitive') AND (julianday(uploaded_at) IS NULL OR julianday(uploaded_at)>julianday(?3)))
                OR EXISTS(SELECT 1 FROM catalog c LEFT JOIN trajectories t ON t.id=c.trajectory_id
                    WHERE c.object_id=?1 AND c.state_source=?2 AND (t.id IS NULL OR t.operator_id<>?4
                    OR t.object_id<>?1 OR t.state_source<>?2 OR t.upload_type NOT IN ('candidate','definitive')))",
                params![self.object,self.source,at,self.operator],|r|r.get(0))?;
            if conflict {
                return Err("newer or inconsistent reference".into());
            }
        }
        let write = apply.is_some();
        let (jobs, preliminary) = partners(tx, self.object, None, &at)?;
        if self.kind == "candidate" && self.threshold.is_some() && preliminary > 0 {
            return Err("automatic promotion requires full partner coverage; preliminary-only references present".into());
        }
        if write {
            let seq = reserve(tx, "trajectories", 1)?;
            tx.execute("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,
                uploaded_at,created_at,auto_relinquish_pc_threshold,seq,has_covariance)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10,?11,?12,?13)",
                params![id,self.object,self.operator,self.kind,self.source,format,store::utc(tx,start)?,store::utc(tx,end)?,points,at,self.threshold,seq,cov>0])?;
            tx.execute(
                "INSERT INTO trajectory_files(trajectory_id,file_text) VALUES(?1,?2)",
                params![id, self.file],
            )?;
            if jobs > 0 {
                let first = reserve(tx, "screening_jobs", jobs)?;
                if partners(tx, self.object, Some((&id, first)), &at)? != (jobs, preliminary) {
                    return Err("catalog changed".into());
                }
            }
            if self.kind != "hypothetical" {
                tx.execute("INSERT INTO catalog(object_id,state_source,trajectory_id,updated_at) VALUES(?1,?2,?3,?4)
                    ON CONFLICT(object_id,state_source) DO UPDATE SET trajectory_id=excluded.trajectory_id,updated_at=excluded.updated_at",
                    params![self.object,self.source,id,at])?;
            }
        }
        Ok(
            json!({"status":if write{"created"}else{"preview"},"id":id,"jobs":jobs,"preliminary_only":preliminary,"queued":if write{jobs}else{0},
            "format":format,"points":points,"without_usable_covariance":points-cov,"used_observed_eop":used_eop}),
        )
    }
}

pub(crate) fn reserve(tx: &Transaction<'_>, stream: &str, n: i64) -> Result<i64> {
    let sql = match stream {
        "trajectories" => "SELECT coalesce(max(seq),0) FROM trajectories",
        "screening_jobs" => "SELECT coalesce(max(seq),0) FROM screening_jobs",
        "cdms" => "SELECT coalesce(max(seq),0) FROM cdms",
        _ => return Err("unknown stream".into()),
    };
    let floor: i64 = tx.query_row(sql, [], |r| r.get(0))?;
    let last: i64 = tx.query_row(
        "INSERT INTO stream_seq(name,value) VALUES(?1,?2+?3)
        ON CONFLICT(name) DO UPDATE SET value=max(value,?2)+?3 RETURNING value",
        params![stream, floor, n],
        |r| r.get(0),
    )?;
    if last > 9_007_199_254_740_991 || last < n {
        return Err("invalid sequence".into());
    }
    Ok(last - n + 1)
}

fn partners(
    tx: &Transaction<'_>,
    object: &str,
    write: Option<(&str, i64)>,
    at: &str,
) -> Result<(i64, i64)> {
    let mut q=tx.prepare("SELECT c.object_id,t.id,t.upload_type,t.operator_id=o.operator_id,c.state_source,t.file_format,t.point_count
        FROM catalog c LEFT JOIN trajectories t ON t.id=c.trajectory_id AND t.object_id=c.object_id AND t.state_source=c.state_source
        LEFT JOIN objects o ON o.id=c.object_id
        WHERE c.object_id<>?1 ORDER BY c.object_id,
        CASE c.state_source WHEN 'operator_ephemeris' THEN 0 WHEN 'tle' THEN 1 WHEN 'omm' THEN 1 WHEN 'spacex_optical' THEN 2 ELSE 99 END,
        (julianday(t.end_at)-julianday(t.start_at)) DESC,julianday(t.end_at) DESC,t.point_count DESC,julianday(t.uploaded_at) DESC,t.id")?;
    let mut rows = q.query([object])?;
    let mut insert=tx.prepare("INSERT INTO screening_jobs(id,trajectory_id,against_trajectory_id,created_at,seq) VALUES(?1,?2,?3,?4,?5)")?;
    let mut uuid = tx.prepare(store::UUID_SQL)?;
    let mut prior = None;
    let mut last = None;
    let mut total = 0;
    let mut n = 0;
    while let Some(row) = rows.next()? {
        let peer: String = row.get(0)?;
        if last.as_ref() != Some(&peer) {
            last = Some(peer.clone());
            total += 1;
        }
        if row.get::<_, Option<bool>>(3)? == Some(true)
            && row.get_ref(2)?.as_str_or_null()? == Some("catalog")
            && matches!(row.get_ref(4)?.as_str()?, "tle" | "omm")
            && row.get_ref(5)?.as_str()? == row.get_ref(4)?.as_str()?
            && row.get::<_, i64>(6)? == 1
        {
            continue;
        }
        if !matches!(
            row.get::<_, Option<String>>(2)?.as_deref(),
            Some("candidate" | "definitive")
        ) || row.get::<_, Option<bool>>(3)? != Some(true)
        {
            return Err("invalid catalog partner".into());
        }
        if prior.as_ref() == Some(&peer) {
            continue;
        }
        prior = Some(peer);
        if let Some((id, first)) = write {
            insert.execute(params![
                uuid.query_row([], |r| r.get::<_, String>(0))?,
                id,
                row.get_ref(1)?.as_str()?,
                at,
                first + n
            ])?;
        }
        n += 1;
    }
    Ok((n, total - n))
}

pub(crate) fn run(operator: &str, apply: Option<&str>) -> Result<Value> {
    let mut body = String::new();
    const LIMIT: u64 = 6 * MAX_FILE as u64 + 4096;
    std::io::stdin()
        .lock()
        .take(LIMIT + 1)
        .read_to_string(&mut body)?;
    if body.len() as u64 > LIMIT {
        return Err("request too large".into());
    }
    let v: Value = serde_json::from_str(&body)?;
    drop(body);
    let upload = Upload::parse(operator, &v)?;
    let mut db = store::connect(if apply.is_some() {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    })?;
    upload.submit(&mut db, apply, store::now_ms()?)
}

#[cfg(test)]
pub(crate) mod tests;
