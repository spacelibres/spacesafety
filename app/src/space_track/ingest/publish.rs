use super::{Result, store, upload, utc};
use rusqlite::{Transaction, params};
use serde_json::{Value, json};

pub(super) fn apply(tx: &Transaction, files: &str, check: bool) -> Result<Value> {
    let changed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM temp.chosen c LEFT JOIN main.objects o ON o.id=c.id WHERE o.operator_id IS NOT c.owner OR o.norad_id IS NOT c.norad)",[],|r|r.get(0))?;
    if changed {
        return Err("object ownership or NORAD changed".into());
    }
    tx.execute_batch("CREATE TEMP TABLE pending(object_id TEXT,owner TEXT,kind TEXT,epoch INTEGER,body TEXT,prior TEXT, PRIMARY KEY(object_id,kind));
        CREATE TEMP TABLE prior(object_id TEXT,kind TEXT,id TEXT,owner TEXT,epoch TEXT,PRIMARY KEY(object_id,kind));
        INSERT INTO prior SELECT t.object_id,t.state_source,t.id,t.operator_id,t.start_at FROM main.trajectories t JOIN chosen c ON c.id=t.object_id WHERE t.upload_type='catalog' AND t.state_source IN ('tle','omm');")?;
    let missing: i64 = tx.query_row(
        "SELECT count(*) FROM chosen c LEFT JOIN pairs p USING(norad) WHERE p.norad IS NULL",
        [],
        |r| r.get(0),
    )?;
    let mut select=tx.prepare(&format!("SELECT c.id,c.owner,k.kind,
        CASE k.kind WHEN 'tle' THEN p.epoch ELSE p.omm_epoch END,
        CASE k.kind WHEN 'tle' THEN (CASE WHEN p.title='' THEN '' ELSE p.title||char(10) END)||p.a||char(10)||p.b ELSE p.kvn END,
        t.id,t.owner,t.epoch,f.file_text
        FROM chosen c JOIN pairs p USING(norad) CROSS JOIN (SELECT 'tle' kind UNION ALL SELECT 'omm') k
        LEFT JOIN prior t ON t.object_id=c.id AND t.kind=k.kind LEFT JOIN {files} f ON f.trajectory_id=t.id
        WHERE k.kind='tle' OR p.kvn IS NOT NULL"))?;
    let mut rows = select.query([])?;
    let mut insert = tx.prepare("INSERT INTO pending VALUES(?1,?2,?3,?4,?5,?6)")?;
    let (mut tle, mut omm, mut stale, mut same, mut updated) = (0, 0, 0, 0, 0);
    while let Some(r) = rows.next()? {
        let owner = r.get_ref(1)?.as_str()?;
        let kind = r.get_ref(2)?.as_str()?;
        let epoch = r.get::<_, i64>(3)?;
        let body = r.get_ref(4)?.as_str()?;
        let prior = r.get::<_, Option<String>>(5)?;
        if prior.is_some() {
            if r.get_ref(6)?.as_str()? != owner {
                return Err("trajectory ownership mismatch".into());
            }
            if let Some(at) = r.get::<_, Option<String>>(7)? {
                let old = utc::timestamp(&at)?.1;
                if old > epoch {
                    stale += 1;
                    continue;
                }
                if old == epoch && r.get_ref(8)?.as_str_or_null()? == Some(body) {
                    same += 1;
                    continue;
                }
            }
            updated += 1;
        }
        if kind == "tle" {
            tle += 1
        } else {
            omm += 1
        }
        insert.execute(params![
            r.get_ref(0)?.as_str()?,
            owner,
            kind,
            epoch,
            body,
            prior
        ])?;
    }
    let count: i64 = tle + omm;
    if count > 0 && !check {
        let first = upload::reserve(tx, "trajectories", count)?;
        let now = store::utc(tx, store::now_ms()?)?;
        let mut jobs=tx.prepare("SELECT object_id,owner,kind,epoch,body,prior FROM pending ORDER BY object_id,kind DESC")?;
        let mut rows = jobs.query([])?;
        let mut save=tx.prepare("INSERT INTO main.trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,seq,has_covariance)
            VALUES(?1,?2,?3,'catalog',?4,?4,?5,?5,1,?6,?6,?7,0)
            ON CONFLICT(id) DO UPDATE SET file_format=excluded.file_format,start_at=excluded.start_at,end_at=excluded.end_at,point_count=1,uploaded_at=excluded.uploaded_at,seq=excluded.seq,has_covariance=0
            WHERE upload_type='catalog' AND operator_id=excluded.operator_id AND object_id=excluded.object_id AND state_source=excluded.state_source")?;
        let mut put=tx.prepare(&format!("INSERT INTO {files}(trajectory_id,file_text) VALUES(?1,?2) ON CONFLICT(trajectory_id) DO UPDATE SET file_text=excluded.file_text"))?;
        let mut seq = first;
        while let Some(r) = rows.next()? {
            let id = match r.get::<_, Option<String>>(5)? {
                Some(id) => id,
                None => store::uuid(tx)?,
            };
            let at = store::utc(tx, r.get(3)?)?;
            if save.execute(params![
                id,
                r.get_ref(0)?.as_str()?,
                r.get_ref(1)?.as_str()?,
                r.get_ref(2)?.as_str()?,
                at,
                now,
                seq
            ])? != 1
                || put.execute(params![id, r.get_ref(4)?.as_str()?])? != 1
            {
                return Err("trajectory write failed".into());
            }
            seq += 1;
        }
    }
    Ok(
        json!({"status":if check{"preview"}else{"applied"},"tle":tle,"omm":omm,"created":count-updated,"updated":updated,"unchanged":same,"older":stale,"missing_tle":missing}),
    )
}
