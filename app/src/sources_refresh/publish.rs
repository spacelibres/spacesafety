use super::*;
fn files(split: bool) -> &'static str {
    if split {
        "orbits.trajectory_files"
    } else {
        "main.trajectory_files"
    }
}
pub(super) fn plan(tx: &Transaction, split: bool, reports: &mut Reports) -> Result<usize> {
    let mut read=tx.prepare(&format!("WITH owners AS (
      SELECT norad_id AS n,min(id) id,count(*) copies FROM main.objects WHERE norad_id IS NOT NULL GROUP BY norad_id
    ), prior AS (
      SELECT object_id,state_source,min(id) id,count(*) copies FROM main.trajectories
      WHERE upload_type='catalog' AND state_source IN ('spacebook-entity-tle','spacebook-xp-tle') GROUP BY object_id,state_source
    )
    SELECT i.n,i.source,i.epoch,i.cospar,a.cospar,a.excluded,x.copies,o.id,o.operator_id,o.alive,
        p.copies,t.id,t.operator_id,t.file_format,t.start_at,c.trajectory_id,s.epoch,s.fetched_at,
        (f.file_text=i.body OR substr(f.file_text,-140)=char(10)||i.body)
          AND s.inclination IS i.incl AND s.raan IS i.raan AND s.eccentricity IS i.ecc AND s.arg_perigee IS i.arg
          AND s.mean_anomaly IS i.anomaly AND s.mean_motion IS i.motion AND s.bstar IS i.bstar,i.captured
    FROM incoming i LEFT JOIN anchors a ON a.n=i.n
      LEFT JOIN owners x ON x.n=i.n LEFT JOIN main.objects o ON o.id=x.id
      LEFT JOIN prior p ON p.object_id=o.id AND p.state_source=i.source LEFT JOIN main.trajectories t ON t.id=p.id
      LEFT JOIN main.catalog c ON c.object_id=o.id AND c.state_source=i.source
      LEFT JOIN main.object_sources s ON s.norad_id=i.n AND s.source_id=i.source
      LEFT JOIN {} f ON f.trajectory_id=t.id ORDER BY i.n,i.source",files(split)))?;
    let mut rows = read.query([])?;
    let mut insert = tx.prepare("INSERT INTO pending_source VALUES(?,?,?,?,?,?)")?;
    let mut created = 0;
    let mut new_object = None::<(u32, String)>;
    while let Some(r) = rows.next()? {
        let text = |i: usize| -> Result<Option<&str>> { Ok(r.get_ref(i)?.as_str_or_null()?) };
        let id = r.get::<_, u32>(0)?;
        let src = r.get_ref(1)?.as_str()?;
        let report = reports.get_mut(src).ok_or("unrequested source")?;
        let obj = text(7)?;
        let prior = text(11)?;
        let owner = text(8)?.unwrap_or("catalog");
        let epoch = r.get_ref(2)?.as_str()?.parse::<DateTime<Utc>>()?;
        let time =
            |i| -> Result<Option<DateTime<Utc>>> { Ok(text(i)?.map(str::parse).transpose()?) };
        let status = if let Some(reason) = text(5)? {
            Some(reason)
        } else if text(4)?.is_none() {
            Some("unconfirmed")
        } else if text(3)? != text(4)? {
            Some("conflict")
        } else if r.get::<_, Option<i64>>(6)?.unwrap_or_default() > 1
            || r.get::<_, Option<i64>>(10)?.unwrap_or_default() > 1
        {
            Some("ambiguous")
        } else if (obj.is_some()
            && (text(8)?.is_none() || owner.trim().is_empty() || r.get::<_, i64>(9)? != 1))
            || (prior.is_some()
                && (text(12)? != Some(owner) || text(13)? != Some("tle") || text(14)?.is_none()))
            || (text(15)?.is_some() && text(15)? != prior)
        {
            Some("conflict")
        } else if [time(14)?, time(16)?]
            .into_iter()
            .flatten()
            .any(|t| t > epoch)
        {
            Some("older")
        } else if prior.is_some()
            && text(15)? == prior
            && time(14)? == Some(epoch)
            && time(16)? == Some(epoch)
            && r.get::<_, Option<bool>>(18)? == Some(true)
        {
            Some("unchanged")
        } else if time(17)? > time(19)? {
            Some("older")
        } else {
            None
        };
        if let Some(key) = status {
            let d = &mut report.decisions;
            match key {
                "unchanged" => d.unchanged += 1,
                "conflict" => d.conflict += 1,
                "unconfirmed" => d.unconfirmed += 1,
                "ambiguous" => d.ambiguous += 1,
                "decayed" => d.decayed += 1,
                "older" => d.older += 1,
                _ => return Err("unknown decision".into()),
            }
            continue;
        }
        let object = if let Some(o) = obj {
            o
        } else {
            if new_object.as_ref().is_none_or(|(n, _)| *n != id) {
                created += 1;
                new_object = Some((id, store::uuid(tx)?));
            }
            &new_object.as_ref().unwrap().1
        };
        let tid = match prior {
            Some(t) => t.to_owned(),
            None => store::uuid(tx)?,
        };
        insert.execute(params![id, src, object, owner, tid, obj.is_none()])?;
        if prior.is_none() {
            report.decisions.created += 1
        } else {
            report.decisions.updated += 1
        }
    }
    Ok(created)
}

pub(super) fn save(tx: &Transaction, split: bool, apply: bool, now: DateTime<Utc>) -> Result<i64> {
    let count: i64 = tx.query_row("SELECT count(*) FROM pending_source", [], |r| r.get(0))?;
    if count == 0 || !apply {
        return Ok(count);
    }
    let first = upload::reserve(tx, "trajectories", count)?;
    let stamp = store::utc(tx, now.timestamp_millis())?;
    let expected: i64 = tx.query_row(
        "SELECT count(DISTINCT obj) FROM pending_source WHERE create_obj",
        [],
        |r| r.get(0),
    )?;
    let created=tx.execute("INSERT INTO main.objects(id,operator_id,object_name,norad_id,hard_body_radius,maneuverability,alive,created_at,updated_at)
        SELECT DISTINCT p.obj,p.owner,a.name,p.n,a.radius,a.payload,1,?1,?1 FROM pending_source p JOIN anchors a USING(n) WHERE p.create_obj",[&stamp])?;
    if created as i64 != expected {
        return Err("incomplete object publication".into());
    }
    let written=tx.execute("INSERT INTO main.trajectories(id,object_id,operator_id,upload_type,state_source,screened_status,file_format,start_at,end_at,point_count,uploaded_at,created_at,has_covariance,seq)
        SELECT p.tid,p.obj,p.owner,'catalog',p.source,'not_screened','tle',i.epoch,i.epoch,1,?1,?1,0,?2+row_number() OVER(ORDER BY p.n,p.source)-1
        FROM pending_source p JOIN incoming i USING(n,source) WHERE 1
        ON CONFLICT(id) DO UPDATE SET start_at=excluded.start_at,end_at=excluded.end_at,point_count=1,uploaded_at=excluded.uploaded_at,has_covariance=0,seq=excluded.seq,screened_status='not_screened',screened_at=NULL
        WHERE upload_type='catalog' AND object_id=excluded.object_id AND operator_id=excluded.operator_id AND state_source=excluded.state_source AND file_format='tle'",params![stamp,first])?;
    let bodies=tx.execute(&format!("INSERT INTO {}(trajectory_id,file_text)
        SELECT p.tid,a.name||char(10)||i.body FROM pending_source p JOIN incoming i USING(n,source) JOIN anchors a USING(n) WHERE 1
        ON CONFLICT(trajectory_id) DO UPDATE SET file_text=excluded.file_text",files(split)),[])?;
    let selected=tx.execute("INSERT INTO main.catalog(object_id,state_source,trajectory_id,updated_at)
        SELECT obj,source,tid,?1 FROM pending_source WHERE 1
        ON CONFLICT(object_id,state_source) DO UPDATE SET updated_at=excluded.updated_at WHERE trajectory_id=excluded.trajectory_id",[&stamp])?;
    let ledger=tx.execute("INSERT INTO main.object_sources(norad_id,source_id,epoch,inclination,raan,eccentricity,arg_perigee,mean_anomaly,mean_motion,bstar,fetched_at)
        SELECT i.n,i.source,i.epoch,i.incl,i.raan,i.ecc,i.arg,i.anomaly,i.motion,i.bstar,i.captured FROM pending_source p JOIN incoming i USING(n,source) WHERE 1
        ON CONFLICT(norad_id,source_id) DO UPDATE SET epoch=excluded.epoch,inclination=excluded.inclination,raan=excluded.raan,eccentricity=excluded.eccentricity,
         arg_perigee=excluded.arg_perigee,mean_anomaly=excluded.mean_anomaly,mean_motion=excluded.mean_motion,bstar=excluded.bstar,fetched_at=excluded.fetched_at,
         pos_x=NULL,pos_y=NULL,pos_z=NULL,delta_km=NULL",[])?;
    if [written, bodies, selected, ledger]
        .into_iter()
        .any(|n| n as i64 != count)
    {
        return Err("incomplete source publication".into());
    }
    Ok(count)
}
