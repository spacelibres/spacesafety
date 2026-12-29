//! KeepTrack republishes a SOCRATES subset. Never add it to the source count.
use super::*;

#[derive(Debug, Serialize)]
pub struct KeepTrackSummary {
    pub received_at: Time,
    pub stale: bool,
    pub full_confirmed: Option<Time>,
    /// Unique pair and TCA keys in the 72-hour LEO window.
    pub events: usize,
    pub matched: Option<usize>,
    pub unmatched: Option<usize>,
    #[serde(skip)]
    pub unmatched_ids: Vec<u32>,
}

pub(super) fn compare(
    db: &Connection,
    at: Time,
    objects: &Objects,
    full: Option<Time>,
) -> Result<Option<KeepTrackSummary>> {
    if !db.table_exists(None, "keeptrack_conjunction")? {
        return Ok(None);
    }
    let until = at + Duration::hours(72);
    let mut q=db.prepare("SELECT sat1_norad,sat2_norad,tca,fetched_at FROM keeptrack_conjunction WHERE typeof(sat1_norad)='integer' AND typeof(sat2_norad)='integer' AND sat1_norad BETWEEN 1 AND 999999999 AND sat2_norad BETWEEN 1 AND 999999999 AND sat1_norad<>sat2_norad AND typeof(min_range_km) IN ('integer','real') AND min_range_km BETWEEN 0 AND 1.7976931348623157e308 LIMIT 4097")?;
    let mut rows = q.query([])?;
    let mut keys = BTreeSet::new();
    let mut received = None;
    let mut scanned = 0;
    while let Some(r) = rows.next()? {
        scanned += 1;
        if scanned > 4096 {
            return Ok(None);
        }
        let parse = |i: usize| r.get_ref(i).ok()?.as_str().ok()?.parse::<Time>().ok();
        let Some(t) = parse(3).filter(|t| *t <= at) else {
            return Ok(None);
        };
        let Some(tca) = parse(2) else { continue };
        if received.replace(t).is_some_and(|other| other != t) {
            return Ok(None);
        }
        let a = r.get::<_, u32>(0)?;
        let b = r.get::<_, u32>(1)?;
        if tca > at && tca <= until && (objects.contains_key(&a) || objects.contains_key(&b)) {
            keys.insert(([a.min(b), a.max(b)], tca));
        }
    }
    let Some(received_at) = received else {
        return Ok(None);
    };
    let mut out = KeepTrackSummary {
        received_at,
        stale: at - received_at > Duration::hours(24),
        full_confirmed: full,
        events: keys.len(),
        matched: None,
        unmatched: None,
        unmatched_ids: vec![],
    };
    if full.is_none()
        || !db.table_exists(None, "socrates_event")?
        || !db.query_row("SELECT EXISTS(SELECT 1 FROM socrates_event)", [], |r| {
            r.get::<_, bool>(0)
        })?
    {
        return Ok(Some(out));
    }
    let mut raw=db.prepare("SELECT tca,min_range_km FROM socrates_event WHERE ((norad1=?1 AND norad2=?2) OR (norad1=?2 AND norad2=?1)) AND typeof(norad1)='integer' AND typeof(norad2)='integer'")?;
    let mut missing = BTreeSet::new();
    let mut matched = 0;
    for (ids, tca) in keys {
        let mut rows = raw.query(ids)?;
        let mut found = false;
        while let Some(row) = rows.next()? {
            if let Ok(text) = row.get_ref(0)?.as_str()
                && let Ok(t) = text.parse::<Time>()
                && t > at
                && t <= until
                && (t - tca).abs() <= Duration::minutes(10)
                && finite(row.get::<_, f64>(1).ok()).is_some()
            {
                found = true;
                break;
            }
        }
        if found {
            matched += 1
        } else {
            missing.extend(ids)
        }
    }
    out.matched = Some(matched);
    out.unmatched = Some(out.events - matched);
    out.unmatched_ids = missing.into_iter().collect();
    Ok(Some(out))
}
