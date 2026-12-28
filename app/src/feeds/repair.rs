//! Repair split trajectory metadata without copying ephemerides into staging tables.
use crate::{Result, store, utc};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
mod duplicates;
#[cfg(test)]
mod tests;

#[derive(Default)]
struct Plan {
    flags: Vec<(String, bool)>,
    pairs: Vec<(String, String)>,
    merges: BTreeMap<String, String>,
    remove: Vec<String>,
    skipped: BTreeMap<&'static str, usize>,
    checked: usize,
}
impl Plan {
    fn skip(&mut self, why: &'static str) {
        *self.skipped.entry(why).or_default() += 1;
    }
    fn apply(&self, db: &Connection) -> Result<()> {
        fn one(n: usize) -> Result<()> {
            if n != 1 {
                return Err("trajectory repair precondition changed".into());
            }
            Ok(())
        }
        for (old, new) in &self.merges {
            db.execute(
                "UPDATE trajectories SET object_id=? WHERE object_id=?",
                params![new, old],
            )?;
            db.execute(
                "UPDATE catalog SET object_id=? WHERE object_id=?",
                params![new, old],
            )?;
            one(db.execute("DELETE FROM objects WHERE id=?", [old])?)?;
        }
        for id in &self.remove {
            one(db.execute("DELETE FROM trajectories WHERE id=? AND file_format NOT IN ('ocm','tle','omm') AND companion_id IS NULL",[id])?)?;
            one(db.execute("DELETE FROM trajectory_files WHERE trajectory_id=?", [id])?)?;
        }
        for (id, cov) in &self.flags {
            one(db.execute(
                "UPDATE trajectories SET has_covariance=? WHERE id=? AND has_covariance<>?",
                params![cov, id, cov],
            )?)?;
        }
        for (a, b) in &self.pairs {
            for (id, other) in [(a, b), (b, a)] {
                one(db.execute("UPDATE trajectories SET companion_id=?1 WHERE id=?2 AND (companion_id IS NULL OR companion_id=?1)",params![other,id])?)?;
            }
        }
        Ok(())
    }
}

struct Arc {
    id: String,
    time: i64,
    start: i64,
    end: i64,
    link: Option<String>,
    source: String,
    upload: String,
    valid: bool,
}
#[derive(Default)]
struct Latest {
    ocm: Option<Arc>,
    itc: Option<Arc>,
}
impl Latest {
    fn update(&mut self, format: &str, arc: Arc) {
        let slot = if format == "ocm" {
            &mut self.ocm
        } else {
            &mut self.itc
        };
        match slot {
            Some(existing) if existing.time == arc.time => existing.valid = false,
            Some(existing) if existing.time > arc.time => (),
            _ => *slot = Some(arc),
        }
    }
    fn pair(self, plan: &mut Plan, inbound: &HashMap<String, Vec<String>>) {
        let (Some(a), Some(b)) = (self.ocm, self.itc) else {
            return;
        };
        if !a.valid
            || !b.valid
            || a.start.max(b.start) >= a.end.min(b.end)
            || a.source != b.source
            || a.upload != b.upload
        {
            plan.skip("incompatible_pair");
            return;
        }
        for (x, y) in [(&a, &b), (&b, &a)] {
            if x.link.as_ref().is_some_and(|v| v != &y.id)
                || inbound
                    .get(&x.id)
                    .is_some_and(|list| list.iter().any(|id| id != &y.id))
            {
                plan.skip("companion_conflict");
                return;
            }
        }
        if a.link.is_none() || b.link.is_none() {
            plan.pairs.push((a.id, b.id))
        }
    }
}

fn inspect(db: &Connection, dedup: bool) -> Result<Plan> {
    if db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('trajectories') WHERE lower(name)='file_text')",[],|r|r.get::<_,bool>(0))?{
        return Err("inline trajectory database unsupported; original files must remain untouched".into())
    }
    let mut plan = Plan::default();
    let mut inbound: HashMap<String, Vec<String>> = HashMap::new();
    let mut links =
        db.prepare("SELECT id,companion_id FROM trajectories WHERE companion_id IS NOT NULL")?;
    let mut refs = links.query([])?;
    while let Some(r) = refs.next()? {
        inbound.entry(r.get(1)?).or_default().push(r.get(0)?)
    }
    let mut pinned: HashSet<String> = inbound.keys().cloned().collect();
    if dedup {
        duplicates::prepare(db, &mut plan, &mut pinned)?
    }
    let mut latest: BTreeMap<String, Latest> = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut q=db.prepare("SELECT t.id,t.object_id,t.file_format,t.state_source,t.upload_type,t.uploaded_at,
      t.has_covariance,t.companion_id,o.id IS NOT NULL AND o.alive=1 AND t.operator_id=o.operator_id
      AND (i.norad_id IS NULL OR o.norad_id IS NULL OR i.norad_id=o.norad_id),
      t.auto_relinquish_pc_threshold,t.screened_status,t.screened_at
      FROM trajectories t LEFT JOIN objects o ON o.id=t.object_id LEFT JOIN itc_origins i ON i.trajectory_id=t.id
      WHERE t.file_format IN ('itc','ocm','oem','utc','nasa','jspoc') ORDER BY julianday(t.uploaded_at),t.id")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        plan.checked += 1;
        let id: String = r.get(0)?;
        let object: String = r.get(1)?;
        let key = plan.merges.get(&object).unwrap_or(&object).clone();
        let format = r.get_ref(2)?.as_str()?;
        let source: String = r.get(3)?;
        let upload: String = r.get(4)?;
        let time = utc::timestamp(r.get_ref(5)?.as_str()?).ok().map(|x| x.1);
        let link: Option<String> = r.get(7)?;
        let mut arc = Arc {
            id: id.clone(),
            time: time.unwrap_or(i64::MAX),
            start: 0,
            end: 0,
            link,
            source,
            upload,
            valid: false,
        };
        if !r.get::<_, bool>(8)? || time.is_none() || arc.source == "spacex_optical" {
            plan.skip("invalid_metadata");
        } else if let Ok((track, _)) = super::read_selected(db, &id, &object, true) {
            let cov = track
                .samples
                .iter()
                .all(|s| s.position_covariance_km2.is_some());
            if dedup && format != "ocm" {
                let digest = duplicates::digest(db, &id)?;
                let signature = (
                    key.clone(),
                    format.to_owned(),
                    arc.source.clone(),
                    arc.upload.clone(),
                    r.get::<_, Option<f64>>(9)?.map(f64::to_bits),
                    digest,
                );
                if !seen.insert(signature) {
                    if arc.link.is_none()
                        && !pinned.contains(&id)
                        && r.get_ref(10)?.as_str()? == "not_screened"
                        && r.get::<_, Option<String>>(11)?.is_none()
                    {
                        plan.remove.push(id);
                        continue;
                    }
                    plan.skip("referenced_duplicate");
                }
            }
            if r.get::<_, i64>(6)? != i64::from(cov) {
                plan.flags.push((id, cov))
            }
            arc.valid = true;
            arc.start = track.samples[0].epoch_ms;
            arc.end = track.samples.last().unwrap().epoch_ms;
        } else {
            plan.skip("unreadable_trajectory");
        }
        if matches!(format, "ocm" | "itc") {
            latest.entry(key).or_default().update(format, arc)
        }
    }
    for pair in latest.into_values() {
        pair.pair(&mut plan, &inbound)
    }
    Ok(plan)
}

fn execute(db: &mut Connection, apply: bool, dedup: bool) -> Result<Value> {
    let tx = db.transaction()?;
    let p = inspect(&tx, dedup)?;
    if apply {
        if tx.table_exists(None, "screening_jobs")?
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM screening_jobs WHERE status='dispatched')",
                [],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err("screening in progress; retry after workers finish".into());
        }
        p.apply(&tx)?
    }
    tx.commit()?;
    Ok(
        json!({"apply":apply,"deduplicate":dedup,"checked":p.checked,"flags":p.flags,"pairs":p.pairs,"merge_into":p.merges,"remove":p.remove,"skipped":p.skipped}),
    )
}

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let mut mode = None;
    let mut dedup = false;
    for arg in args {
        match arg.as_str() {
            "--apply" | "--dry-run" if mode.is_none() => mode = Some(arg == "--apply"),
            "--deduplicate" if !dedup => dedup = true,
            _ => {
                return Err(
                    "expected migrate-trajectories [--dry-run|--apply] [--deduplicate]".into(),
                );
            }
        }
    }
    let apply = mode.unwrap_or(false);
    let mut db = store::maintenance(apply)?;
    execute(&mut db, apply, dedup)
}
