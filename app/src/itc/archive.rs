//! Explicit local blend imports. No network fallback or trajectory cache writes.
use super::{ArcHeader, visit};
use crate::{Result, catalogue, covariance, feeds::upload::reserve, store, utc::timestamp};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path};

#[cfg(test)]
#[path = "resources.rs"]
mod resources;

struct Delivery {
    name: String,
    norad: i64,
    filename: String,
    body: String,
    start: i64,
    end: i64,
    points: i64,
    usable: i64,
}

mod batch;
mod cached;
pub(crate) use batch::{fetch_manifest, ingest, probe_manifest};
pub(crate) use cached::run as ingest_cache;

fn local(path: &Path) -> Result<String> {
    const LIMIT: u64 = 4 * 1024 * 1024;
    if !path.symlink_metadata()?.is_file() {
        return Err("expected regular local file".into());
    }
    let mut raw = String::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut raw)?;
    if raw.len() as u64 > LIMIT {
        return Err("oversized delivery".into());
    }
    Ok(raw)
}

impl Delivery {
    fn read(dir: &Path, name: &str) -> Result<Self> {
        let suffix = name
            .strip_prefix("STARLINK-")
            .ok_or("expected STARLINK number")?;
        if suffix.is_empty() || suffix.len() > 10 || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid object name".into());
        }
        let manifest = local(&dir.join("MANIFEST.txt"))?;
        let mut selected = None;
        let mut identities = std::collections::HashSet::new();
        for line in manifest.lines().map(str::trim).filter(|s| !s.is_empty()) {
            let (id, label) = catalogue::manifest(line)?;
            if !identities.insert(id) {
                return Err("nonunique manifest NORAD".into());
            }
            if label == name && (id > 339999 || selected.replace((id, line)).is_some()) {
                return Err("ambiguous or invalid manifest identity".into());
            }
        }
        let (norad, file) = selected.ok_or("target absent from manifest")?;
        let body = local(&dir.join(format!("{name}.itc")))?;
        Self::parse(name, norad, file, body)
    }

    fn parse(name: &str, norad: i64, file: &str, body: String) -> Result<Self> {
        if crate::feeds::upload::detect(&body)? != "itc" {
            return Err("expected local ITC".into());
        }
        let ArcHeader {
            start, end, step, ..
        } = ArcHeader::parse(&mut body.lines())?;
        let points = 1 + (end - start) / (1000 * step);
        if points > 16384 {
            return Err("ITC sample limit exceeded".into());
        }
        let mut usable = 0;
        visit(
            &body,
            start,
            end,
            points,
            |_, s, frame, [a, b, c, d, e, f, _]| {
                let basis = match frame {
                    "UVW" | "RTN" | "RSW" => covariance::PositionFrame::Rtn,
                    "EME2000" | "J2000" => covariance::PositionFrame::Eme2000,
                    _ => return Err("unknown covariance frame".into()),
                };
                usable += i64::from(
                    covariance::position(s, basis, [[a, b, d], [b, c, e], [d, e, f]]).is_some(),
                );
                Ok(())
            },
        )?;
        Ok(Self {
            name: name.into(),
            norad,
            filename: file.into(),
            body,
            start,
            end,
            points,
            usable,
        })
    }

    fn import(&self, db: &mut Connection, apply: bool) -> Result<Value> {
        let tx = db.transaction_with_behavior(if apply {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        })?;
        let now_ms = store::now_ms()?;
        let now = store::utc(&tx, now_ms)?;
        let start = store::utc(&tx, self.start)?;
        let end = store::utc(&tx, self.end)?;
        let (count, owner, limit): (i64, Option<String>, Option<i64>) = tx.query_row(
            "SELECT count(*),min(id),min(max_objects) FROM operators WHERE name='Starlink'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if count > 1 {
            return Err("ambiguous Starlink operator".into());
        }
        let owner = owner.unwrap_or_else(|| "22222222-2222-4222-8222-222222222222".into());
        let (matches, object): (i64, Option<String>) = tx.query_row(
            "SELECT count(*),min(CASE WHEN object_name=?2 AND norad_id=?3 AND alive=1 THEN id END)
             FROM objects WHERE operator_id=?1 AND (object_name=?2 OR norad_id=?3)",
            params![owner, self.name, self.norad],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if matches > 1 || (matches == 1 && (object.is_none() || count == 0)) {
            return Err("operator object identity conflict".into());
        }
        let new = object.is_none();
        let oid = object.unwrap_or(store::uuid(&tx)?);
        if new
            && tx.query_row(
                "SELECT count(*) FROM objects WHERE operator_id=?1",
                [&owner],
                |r| r.get::<_, i64>(0),
            )? >= limit.unwrap_or(20000)
        {
            return Err("Starlink object limit reached".into());
        }
        let mut result = json!({"name":self.name,"norad":self.norad,"manifest":self.filename,"start":start,"end":end,"points":self.points,"usable_covariance":self.usable,"status":"preview"});
        {
            let mut q=tx.prepare("SELECT t.id,t.start_at,t.end_at,t.point_count,f.file_text=?2,i.norad_id,i.epoch,i.manifest_file
                FROM catalog c LEFT JOIN trajectories t ON t.id=c.trajectory_id AND t.object_id=c.object_id
                  AND t.operator_id=?3 AND t.file_format='itc' AND t.upload_type='definitive' AND t.state_source=c.state_source AND c.state_source='operator_ephemeris'
                LEFT JOIN trajectory_files f ON f.trajectory_id=t.id LEFT JOIN itc_origins i ON i.trajectory_id=t.id
                WHERE c.object_id=?1 AND NOT EXISTS(
                    SELECT 1 FROM trajectories g WHERE g.id=c.trajectory_id AND g.object_id=c.object_id
                    AND g.operator_id=?3 AND g.upload_type='catalog' AND g.state_source=c.state_source
                    AND g.state_source IN ('tle','omm') AND g.file_format=g.state_source AND g.point_count=1)")?;
            let mut rows = q.query(params![oid, self.body, owner])?;
            if let Some(r) = rows.next()? {
                let prev = timestamp(r.get_ref(1)?.as_str()?)?.1;
                if r.get::<_, i64>(5)? != self.norad
                    || timestamp(r.get_ref(6)?.as_str()?)?.1 != prev
                    || prev > self.start
                {
                    return Err("conflicting or older ITC delivery".into());
                }
                if prev <= now_ms
                    && now_ms <= timestamp(r.get_ref(2)?.as_str()?)?.1
                    && self.start > now_ms
                {
                    return Err("cannot displace current coverage with a future arc".into());
                }
                let same = r.get::<_, bool>(4)?;
                if same {
                    if prev != self.start
                        || timestamp(r.get_ref(2)?.as_str()?)?.1 != self.end
                        || r.get::<_, i64>(3)? != self.points
                        || r.get_ref(7)?.as_str()? != self.filename
                    {
                        return Err("ITC provenance changed".into());
                    }
                    result["status"] = json!("reused");
                    result["id"] = json!(r.get_ref(0)?.as_str()?);
                } else if prev == self.start || timestamp(r.get_ref(2)?.as_str()?)?.1 > self.end {
                    return Err("conflicting epoch or shortened coverage".into());
                }
                if rows.next()?.is_some() {
                    return Err("multiple catalogue references".into());
                }
                if same {
                    return Ok(result);
                }
            }
        }
        if !apply {
            return Ok(result);
        }
        if count == 0 {
            tx.execute("INSERT INTO operators(id,name,max_objects,created_at,updated_at) VALUES(?1,'Starlink',20000,?2,?2)",params![owner,now])?;
        }
        if new {
            tx.execute("INSERT INTO objects(id,operator_id,object_name,norad_id,hard_body_radius,maneuverability,created_at,updated_at)
             VALUES(?1,?2,?3,?4,0,1,?5,?5)",params![oid,owner,self.name,self.norad,now])?;
        }
        let id = store::uuid(&tx)?;
        let seq = reserve(&tx, "trajectories", 1)?;
        tx.execute("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,start_at,end_at,point_count,uploaded_at,created_at,seq,has_covariance)
            VALUES(?1,?2,?3,'definitive','operator_ephemeris','itc',?4,?5,?6,?7,?7,?8,?9)",params![id,oid,owner,start,end,self.points,now,seq,self.usable>0])?;
        tx.execute(
            "INSERT INTO trajectory_files(trajectory_id,file_text) VALUES(?1,?2)",
            params![id, self.body],
        )?;
        tx.execute("INSERT INTO itc_origins(trajectory_id,norad_id,manifest_file,epoch,received_at) VALUES(?1,?2,?3,?4,?5)",params![id,self.norad,self.filename,start,now])?;
        tx.execute(
            "DELETE FROM catalog WHERE object_id=?1 AND state_source IN ('tle','omm')",
            [&oid],
        )?;
        tx.execute("INSERT INTO catalog(object_id,state_source,trajectory_id,updated_at) VALUES(?1,'operator_ephemeris',?2,?3)
           ON CONFLICT(object_id,state_source) DO UPDATE SET trajectory_id=excluded.trajectory_id,updated_at=excluded.updated_at",params![oid,id,now])?;
        tx.commit()?;
        result["status"] = json!("created");
        result["id"] = json!(id);
        Ok(result)
    }
}
pub(crate) fn run(args: &[String]) -> Result<Value> {
    let (dir, name, apply) = match args {
        [dir, name] => (dir, name, false),
        [dir, name, flag] if flag == "--apply" => (dir, name, true),
        _ => return Err("itc-import DIRECTORY STARLINK-N [--apply]".into()),
    };
    let delivery = Delivery::read(Path::new(dir), name)?;
    let mut db = if apply {
        store::open()?
    } else {
        store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?
    };
    delivery.import(&mut db, apply)
}
