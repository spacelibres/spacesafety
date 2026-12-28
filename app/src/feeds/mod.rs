//! Bounded trajectory ingestion and read-only screening.
#[cfg(feature = "http")]
pub(crate) mod oem;
mod parse;
pub(crate) mod repair;
#[cfg(test)]
pub(crate) mod tests;
pub(crate) mod upload;
use crate::{
    Result,
    encounter::{self, Sample},
    itc,
    propagation::norm,
    store,
    utc::timestamp,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};

pub(crate) const MAX_POINTS: usize = 16384;
pub(crate) struct Track {
    pub samples: Vec<Sample>,
    id: String,
    format: String,
    donor: Option<String>,
    pub borrowed: usize,
    pub(crate) used_eop: bool,
}
impl Track {
    pub(crate) fn summary(&self) -> Value {
        json!({"state_trajectory_id":self.id,"format":self.format,"covariance_donor_id":self.donor,
            "borrowed_samples":self.borrowed,"points":self.samples.len(),"used_observed_eop":self.used_eop,
            "with_covariance":self.samples.iter().filter(|s|s.position_covariance_km2.is_some()).count(),
            "start_ms":self.samples[0].epoch_ms,"end_ms":self.samples.last().unwrap().epoch_ms})
    }
}

fn read(db: &Connection, id: &str, object: &str) -> Result<(Track, Option<String>)> {
    read_selected(db, id, object, false)
}
fn read_selected(
    db: &Connection,
    id: &str,
    object: &str,
    preview: bool,
) -> Result<(Track, Option<String>)> {
    read_from(db, id, object, preview, FileStore::Main)
}
#[derive(Clone, Copy)]
pub(crate) enum FileStore {
    Main,
    Orbits,
}
impl FileStore {
    pub(crate) fn schema(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Orbits => "orbits",
        }
    }
}
fn read_from(
    db: &Connection,
    id: &str,
    object: &str,
    preview: bool,
    store: FileStore,
) -> Result<(Track, Option<String>)> {
    let mut stmt=db.prepare(if !preview || db.table_exists(None,"itc_origins")?{
        "SELECT t.file_format,t.point_count,t.start_at,t.end_at,t.companion_id,i.norad_id
        FROM trajectories t LEFT JOIN itc_origins i ON t.id=i.trajectory_id WHERE t.id=?1 AND t.object_id=?2"
    }else{
        "SELECT file_format,point_count,start_at,end_at,companion_id,NULL FROM trajectories
         WHERE id=?1 AND object_id=?2 AND file_format<>'itc'"
    })?;
    let mut rows = stmt.query([id, object])?;
    let row = rows.next()?.ok_or("trajectory missing or wrong object")?;
    let format = row.get::<_, String>(0)?;
    let count = row.get::<_, i64>(1)?;
    if !(6..=MAX_POINTS as i64).contains(&count) {
        return Err("invalid stored sample count".into());
    }
    let (samples, used_eop) = if let Some(norad) = row.get::<_, Option<i64>>(5)? {
        if format != "itc" {
            return Err("ITC origin format mismatch".into());
        }
        (itc::lookup_from(db, norad, Some(id), store)?.0, false)
    } else {
        let mut files = db.prepare(&format!(
            "SELECT file_text FROM {}.trajectory_files WHERE trajectory_id=?1
            AND length(CAST(file_text AS BLOB)) BETWEEN 1 AND 4194304 LIMIT 2",
            store.schema()
        ))?;
        let mut file = files.query([id])?;
        let text = file
            .next()?
            .ok_or("missing or oversized trajectory")?
            .get_ref(0)?
            .as_str()?;
        let decoded = parse::decode(db, &format, text)?;
        if file.next()?.is_some() {
            return Err("ambiguous trajectory body".into());
        }
        decoded
    };
    if samples.len() as i64 != count {
        return Err("sample count mismatch".into());
    }
    let start = samples[0].epoch_ms;
    let end = samples[samples.len() - 1].epoch_ms;
    if !(42_000..=21 * 86_400_000).contains(&(end - start))
        || timestamp(row.get_ref(2)?.as_str()?)?.1 != start
        || timestamp(row.get_ref(3)?.as_str()?)?.1 != end
        || samples
            .iter()
            .any(|s| norm(s.state.r) < 6478.137 || norm(s.state.v) > 70.)
    {
        return Err("invalid arc or stored interval mismatch".into());
    }
    Ok((
        Track {
            samples,
            id: id.into(),
            format,
            donor: None,
            borrowed: 0,
            used_eop,
        },
        row.get(4)?,
    ))
}

/// Read only the selected upload. Never substitute another arc or borrow covariance.
pub(crate) fn owned_samples(db: &Connection, id: &str, owner: &str) -> Result<Vec<Sample>> {
    owned_from(db, id, owner, FileStore::Main)
}
pub(crate) fn owned_from(
    db: &Connection,
    id: &str,
    owner: &str,
    store: FileStore,
) -> Result<Vec<Sample>> {
    let object:String=db.query_row(
        "SELECT object_id FROM trajectories WHERE id=? AND operator_id=? AND state_source<>'spacex_optical'",
        [id,owner],|r|r.get(0))?;
    Ok(read_from(db, id, &object, true, store)?.0.samples)
}

fn combine(mut a: Track, mut b: Track) -> Track {
    let rank = |t: &Track| match t.format.as_str() {
        "ocm" => (2, t.samples.len()),
        "itc" => (1, t.samples.len()),
        _ => (0, 0),
    };
    if rank(&b) > rank(&a) {
        std::mem::swap(&mut a, &mut b)
    }
    if (a.format == "ocm" && b.format == "itc")
        || (a.format == "itc"
            && a.samples
                .iter()
                .all(|s| s.position_covariance_km2.is_none()))
    {
        b.samples.retain(|s| s.position_covariance_km2.is_some());
        for s in &mut a.samples {
            if s.position_covariance_km2.is_none()
                && let Some(other) = nearest(&b.samples, s.epoch_ms, 300_000, |x| x.epoch_ms)
            {
                s.position_covariance_km2 = other.position_covariance_km2;
                a.borrowed += 1;
            }
        }
        if a.borrowed > 0 {
            a.used_eop |= b.used_eop;
            a.donor = Some(b.id);
        }
    }
    a
}

fn nearest<T>(items: &[T], ms: i64, limit: u64, time: impl Fn(&T) -> i64) -> Option<&T> {
    let i = items.partition_point(|v| time(v) < ms);
    items[i.saturating_sub(1)..items.len().min(i + 1)]
        .iter()
        .min_by_key(|v| time(v).abs_diff(ms))
        .filter(|v| time(v).abs_diff(ms) <= limit)
}

pub(crate) fn load(db: &Connection, id: &str, object: &str) -> Result<Track> {
    let (first, companion) = read(db, id, object)?;
    let Some(other) = companion else {
        return Ok(first);
    };
    if other == id {
        return Err("self companion".into());
    }
    let (second, back) = read(db, &other, object)?;
    if back.as_deref().is_some_and(|s| s != id) {
        return Err("ambiguous companion chain".into());
    }
    Ok(combine(first, second))
}

pub fn screen(a: &str, b: &str) -> Result<Value> {
    let mut db = store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = db.transaction()?;
    let owner = |id: &str| {
        tx.query_row(
            "SELECT object_id FROM trajectories WHERE id=?1",
            [id],
            |r| r.get::<_, String>(0),
        )
    };
    let (one, two) = (owner(a)?, owner(b)?);
    if one == two {
        return Err("expected distinct objects".into());
    }
    let x = load(&tx, a, &one)?;
    let y = load(&tx, b, &two)?;
    drop(tx);
    let scan = encounter::screen(&x.samples, &y.samples, None)?
        .ok_or("no positive-duration trajectory overlap")?;
    let events: Vec<_> = scan
        .events
        .iter()
        .map(|e| {
            json!({
                "tca_epoch_ms":e.approach.tca_epoch_ms,"distance_m":e.approach.distance_m,
                "relative_speed_km_s":e.approach.relative_speed_km_s,"pc":null
            })
        })
        .collect();
    Ok(
        json!({"primary":x.summary(),"secondary":y.summary(),"events":events,
        "minimum_m":scan.minimum_m,"closest_epoch_ms":scan.closest_ms,
        "pc_unavailable":"no verified combined radius"}),
    )
}
