use super::*;

/// Forecasts in the next 72 hours. Ambiguous updates have no single time.
#[derive(Debug, Serialize)]
pub struct TipPreview {
    pub events: usize,
    pub conflicting: usize,
    pub within_24h: usize,
    pub next_prediction: Option<Time>,
}
impl TipPreview {
    pub fn from_rows(rows: &[Reentry], at: Time) -> Self {
        let agreed = rows.iter().filter(|e| !e.conflicting);
        Self {
            events: rows.len(),
            conflicting: rows.iter().filter(|e| e.conflicting).count(),
            within_24h: agreed.clone().filter(|e| e.within_day(at)).count(),
            next_prediction: agreed.map(|e| e.predicted).min(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct TipChange {
    pub issued: Time,
    pub predicted: Time,
    pub delta_seconds: i64,
}

#[derive(Debug, Serialize)]
pub struct TipEncounters {
    pub events: usize,
    pub next_tca: Option<Time>,
    pub after_prediction: Option<usize>,
}

impl Reentry {
    pub fn within_day(&self, at: Time) -> bool {
        !self.conflicting && self.predicted > at && self.predicted <= at + Duration::days(1)
    }
    pub fn related(&self) -> bool {
        [&self.cdm, &self.socrates, &self.local]
            .into_iter()
            .flatten()
            .any(|s| s.events > 0)
    }
}

pub(super) fn read(
    db: &Connection,
    at: Time,
    until: Time,
    public: &layers::Public,
    batch: Option<&sweep::Summary>,
    target: Option<u32>,
    synced: bool,
) -> Result<Option<Vec<Reentry>>> {
    if !db.table_exists(None, "space_track_tip")? {
        return Ok(None);
    }
    // Narrow candidate IDs only. A later revision can move outside the horizon.
    let mut q = db.prepare(
        "SELECT norad_id,msg_epoch,decay_epoch,window_min FROM space_track_tip
        WHERE norad_id BETWEEN 1 AND 999999999 AND (?3 IS NULL OR norad_id=?3)
        AND norad_id IN (SELECT norad_id FROM space_track_tip
        WHERE julianday(decay_epoch) BETWEEN julianday(?1)-1 AND julianday(?2)+1)",
    )?;
    let mut rows = q.query(params![iso(at), iso(until), target])?;
    type Forecasts = BTreeMap<Time, Option<f64>>;
    let mut history = BTreeMap::<u32, BTreeMap<Time, Forecasts>>::new();
    while let Some(r) = rows.next()? {
        let (Ok(issued), Ok(predicted)) = (
            r.get_ref(1)?.as_str()?.parse::<Time>(),
            r.get_ref(2)?.as_str()?.parse::<Time>(),
        ) else {
            continue;
        };
        if issued <= at {
            history
                .entry(r.get(0)?)
                .or_default()
                .entry(issued)
                .or_default()
                .entry(predicted)
                .and_modify(|w| *w = None)
                .or_insert(finite(r.get(3)?));
        }
    }
    let mut out = Vec::new();
    for (norad, revisions) in history {
        let mut versions = revisions.into_iter().rev();
        let Some((issued, latest)) = versions.next() else {
            continue;
        };
        let Some((&predicted, &window_min)) = latest
            .iter()
            .find(|(time, _)| **time > at && **time <= until)
        else {
            continue;
        };
        let conflicting = latest.len() > 1;
        let previous = versions
            .next()
            .filter(|(_, v)| !conflicting && v.len() == 1)
            .map(|(issued, v)| {
                let prior = *v.first_key_value().unwrap().0;
                TipChange {
                    issued,
                    predicted: prior,
                    delta_seconds: (predicted - prior).num_seconds(),
                }
            });
        let summarize = |passes: &mut dyn Iterator<Item = ([u32; 2], Time)>| {
            let mut summary = TipEncounters {
                events: 0,
                next_tca: None,
                after_prediction: (!conflicting).then_some(0),
            };
            for (ids, tca) in passes {
                if !ids.contains(&norad) || tca <= at || tca > until {
                    continue;
                }
                summary.events += 1;
                summary.next_tca = Some(summary.next_tca.map_or(tca, |x| x.min(tca)));
                if tca > predicted
                    && let Some(n) = &mut summary.after_prediction
                {
                    *n += 1
                }
            }
            summary
        };
        let source = |v: &Vec<Approach>| summarize(&mut v.iter().map(|e| (e.ids, e.tca)));
        out.push(Reentry {
            norad,
            issued,
            predicted,
            window_min,
            conflicting,
            previous,
            cdm: public.cdm.as_ref().map(source),
            socrates: public.screens.as_ref().map(source),
            local: batch.map(|s| {
                summarize(
                    &mut s
                        .map_events
                        .iter()
                        .map(|e| (e.approach.ids, e.approach.tca)),
                )
            }),
        });
    }
    out.sort_by_key(|v| v.predicted);
    Ok((synced || !out.is_empty()).then_some(out))
}
