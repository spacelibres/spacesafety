//! Deletion is opt-in. Preserve referenced records and every historical OCM.
use super::*;
use sha2::{Digest, Sha256};

pub(super) fn digest(db: &Connection, id: &str) -> Result<[u8; 32]> {
    let mut q=db.prepare("SELECT file_text FROM trajectory_files WHERE trajectory_id=? AND length(CAST(file_text AS BLOB)) BETWEEN 1 AND 4194304")?;
    let mut rows = q.query([id])?;
    let bytes = rows
        .next()?
        .ok_or("missing original")?
        .get_ref(0)?
        .as_str()?
        .as_bytes();
    Ok(Sha256::digest(bytes).into())
}

pub(super) fn prepare(
    db: &Connection,
    plan: &mut Plan,
    pinned: &mut HashSet<String>,
) -> Result<()> {
    let mut refs=db.prepare("SELECT trajectory_id FROM catalog UNION ALL SELECT trajectory_id FROM itc_origins
        UNION ALL SELECT trajectory1_id FROM cdms UNION ALL SELECT trajectory2_id FROM cdms
        UNION ALL SELECT trajectory_id FROM screening_jobs UNION ALL SELECT against_trajectory_id FROM screening_jobs WHERE against_trajectory_id IS NOT NULL")?;
    for id in refs.query_map([], |r| r.get::<_, String>(0))? {
        pinned.insert(id?);
    }
    if db.table_exists(None, "master_element_set")? {
        let mut master = db.prepare("SELECT trajectory_id FROM master_element_set")?;
        for id in master.query_map([], |r| r.get::<_, String>(0))? {
            pinned.insert(id?);
        }
    }
    let mut groups = db.prepare(
        "SELECT operator_id,object_name,
        count(*)=count(norad_id) AND min(norad_id)>0 AND min(norad_id)=max(norad_id)
        AND min(alive)=1 AND max(alive)=1 AND min(hard_body_radius)=max(hard_body_radius)
        AND min(maneuverability)=max(maneuverability) AND count(julianday(created_at))=count(*)
        FROM objects GROUP BY operator_id,object_name HAVING count(*)>1",
    )?;
    let mut rows = groups.query([])?;
    let mut members=db.prepare("SELECT id FROM objects WHERE operator_id=? AND object_name=? ORDER BY julianday(created_at),id")?;
    let mut conflict = db.prepare(
        "SELECT EXISTS(
        SELECT 1 FROM catalog c JOIN objects o ON o.id=c.object_id
        WHERE o.operator_id=?1 AND o.object_name=?2 GROUP BY c.state_source HAVING count(*)>1
        ) OR EXISTS(
        SELECT 1 FROM trajectories t JOIN objects o ON o.id=t.object_id
        LEFT JOIN itc_origins i ON i.trajectory_id=t.id
        WHERE o.operator_id=?1 AND o.object_name=?2 AND
          (t.operator_id<>o.operator_id OR i.norad_id<>o.norad_id)
        )",
    )?;
    let mut used=db.prepare("SELECT EXISTS(SELECT 1 FROM events WHERE object1_id=?1 OR object2_id=?1)
        OR EXISTS(SELECT 1 FROM cdms WHERE object1_id=?1 OR object2_id=?1)
        OR EXISTS(SELECT 1 FROM trajectories t WHERE t.object_id=?1 AND
          (t.file_format='ocm' OR t.companion_id IS NOT NULL OR t.screened_status<>'not_screened' OR t.screened_at IS NOT NULL
          OR EXISTS(SELECT 1 FROM trajectories c WHERE c.companion_id=t.id)
          OR EXISTS(SELECT 1 FROM screening_jobs j WHERE j.trajectory_id=t.id OR j.against_trajectory_id=t.id)
          OR EXISTS(SELECT 1 FROM cdms c WHERE c.trajectory1_id=t.id OR c.trajectory2_id=t.id)))
        OR EXISTS(SELECT 1 FROM catalog c LEFT JOIN trajectories t ON c.trajectory_id=t.id
          WHERE c.object_id=?1 AND (t.id IS NULL OR t.object_id<>?1 OR c.state_source<>t.state_source))")?;
    while let Some(r) = rows.next()? {
        let owner = r.get_ref(0)?.as_str()?;
        let name = r.get_ref(1)?.as_str()?;
        if !r.get::<_, bool>(2)?
            || name.trim().is_empty()
            || conflict.query_row([owner, name], |r| r.get::<_, bool>(0))?
        {
            plan.skip("object_conflict");
            continue;
        }
        let ids = members
            .query_map([owner, name], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in &ids[1..] {
            if used.query_row([id], |r| r.get::<_, bool>(0))? {
                plan.skip("referenced_object");
                continue;
            }
            plan.merges.insert(id.clone(), ids[0].clone());
        }
    }
    Ok(())
}
