use super::*;
use rusqlite::Statement;

pub(super) struct Elements {
    pub source: &'static str,
    pub id: String,
    pub epoch: String,
    pub ms: i64,
    pub hours: f64,
    pub alternatives: Option<String>,
    pub inclination: Option<f64>,
    pub eccentricity: Option<f64>,
    pub motion: Option<f64>,
}
pub(super) struct Orbits<'a> {
    tracks: Option<Statement<'a>>,
    readings: Option<Statement<'a>>,
    gp: Option<Statement<'a>>,
    ct: Option<Statement<'a>>,
}

const PRIORITY: [&str; 6] = [
    "starlink-ocm",
    "starlink-itc",
    "space-track",
    "spacebook-entity-tle",
    "spacebook-omm",
    "spacebook-xp-tle",
];

impl<'a> Orbits<'a> {
    pub fn new(db: &'a Connection) -> Result<Self> {
        let tracks = if db.table_exists(None, "trajectories")?
            && db.table_exists(None, "objects")?
        {
            Some(db.prepare("SELECT t.id,t.state_source,t.file_format,t.start_at,t.end_at,t.operator_id=o.operator_id
                FROM objects o JOIN trajectories t ON t.object_id=o.id WHERE o.norad_id=?1 AND t.upload_type<>'hypothetical' ORDER BY t.id")?)
        } else {
            None
        };
        let readings = if db.table_exists(None, "object_sources")? {
            Some(db.prepare("SELECT source_id,epoch,inclination,eccentricity,mean_motion FROM object_sources WHERE norad_id=?1 ORDER BY source_id")?)
        } else {
            None
        };
        let gp = if db.table_exists(None, "space_track_omm")? {
            Some(db.prepare("SELECT epoch,inclination,eccentricity,motion FROM space_track_omm WHERE norad_id=?1")?)
        } else {
            None
        };
        Ok(Self {
            ct: if db.table_exists(None, "ct_gp")? {
                Some(db.prepare(
                    "SELECT epoch,inclination,eccentricity,motion FROM ct_gp WHERE norad=?1",
                )?)
            } else {
                None
            },
            tracks,
            readings,
            gp,
        })
    }

    fn pick(&mut self, id: i64) -> Result<Option<Elements>> {
        let Some(query) = &mut self.tracks else {
            return Ok(None);
        };
        let mut rows = query.query([id])?;
        let mut candidates: BTreeMap<usize, Elements> = BTreeMap::new();
        while let Some(r) = rows.next()? {
            if !r.get::<_, bool>(5)? {
                return Err("trajectory owner mismatch".into());
            }
            let source = match (r.get_ref(1)?.as_str()?, r.get_ref(2)?.as_str()?) {
                ("operator_ephemeris", "ocm") => "starlink-ocm",
                ("operator_ephemeris", "itc") => "starlink-itc",
                ("tle", "tle") => "space-track",
                ("omm", "omm") => "spacebook-omm",
                ("operator_ephemeris" | "tle" | "omm", _) => continue,
                (name, _) => name,
            };
            let Some(rank) = PRIORITY.iter().position(|s| *s == source) else {
                continue;
            };
            let epoch: String = r.get(3)?;
            let ms = utc::timestamp(&epoch)?.1;
            let end = utc::timestamp(r.get_ref(4)?.as_str()?)?.1;
            if end < ms {
                return Err("inverted trajectory interval".into());
            }
            let hours = (end - ms) as f64 / 3_600_000.;
            if candidates
                .get(&rank)
                .is_some_and(|prior| prior.ms > ms || (prior.ms == ms && prior.hours >= hours))
            {
                continue;
            }
            candidates.insert(
                rank,
                Elements {
                    source: PRIORITY[rank],
                    id: r.get(0)?,
                    epoch,
                    ms,
                    hours,
                    alternatives: None,
                    inclination: None,
                    eccentricity: None,
                    motion: None,
                },
            );
        }
        let Some((_, mut chosen)) = candidates.pop_first() else {
            return Ok(None);
        };
        if !candidates.is_empty() {
            chosen.alternatives = Some(
                candidates
                    .values()
                    .map(|e| e.source)
                    .collect::<Vec<_>>()
                    .join(","),
            )
        }
        Ok(Some(chosen))
    }
    pub fn read(&mut self, id: i64) -> Result<(Option<Elements>, usize)> {
        let mut choice = self.pick(id)?;
        let mut count = 0;
        let mut matched = false;
        if let Some(q) = &mut self.readings {
            let mut rows = q.query([id])?;
            while let Some(r) = rows.next()? {
                count += 1;
                let Some(e) = &mut choice else { continue };
                let source = r.get_ref(0)?.as_str()?;
                let canonical = source == e.source;
                if !canonical
                    && (matched
                        || !matches!(
                            (e.source, source),
                            ("space-track", "tle") | ("spacebook-omm", "omm")
                        ))
                {
                    continue;
                }
                let Some(epoch) = r.get_ref(1)?.as_str_or_null()? else {
                    continue;
                };
                if utc::timestamp(epoch)?.1 != e.ms {
                    continue;
                }
                e.inclination = r.get(2)?;
                e.eccentricity = r.get(3)?;
                e.motion = r.get(4)?;
                matched = true;
            }
        }
        if let Some(e) = &mut choice {
            if !matched
                && e.source == "space-track"
                && let Some(q) = &mut self.gp
            {
                let mut rows = q.query([id])?;
                if let Some(r) = rows.next()?
                    && utc::timestamp(r.get_ref(0)?.as_str()?)?.1.abs_diff(e.ms) <= 1
                {
                    e.inclination = r.get(1)?;
                    e.eccentricity = r.get(2)?;
                    e.motion = r.get(3)?;
                }
            }
            if e.inclination.is_some_and(|n| !(0.0..=180.).contains(&n))
                || e.eccentricity.is_some_and(|n| !(0.0..1.).contains(&n))
                || e.motion.is_some_and(|n| !n.is_finite())
            {
                return Err("invalid orbital summary input".into());
            }
        }
        Ok((choice, count))
    }
}

pub(super) struct Snapshot {
    pub source: &'static str,
    pub epoch: spacesafety_gp::chrono::DateTime<spacesafety_gp::chrono::Utc>,
    pub inclination: f64,
    pub eccentricity: f64,
    pub motion: f64,
    pub summary: spacesafety::catalogue::OrbitSummary,
}
impl Orbits<'_> {
    pub fn snapshot(&mut self, id: i64, now: i64) -> Result<Option<Snapshot>> {
        use spacesafety_gp::chrono::{DateTime, Utc};
        let cutoff =
            DateTime::<Utc>::from_timestamp_millis(now).ok_or("invalid computation time")?;
        let mut best: Option<Snapshot> = None;
        for (source, query) in [
            ("space-track-gp", &mut self.gp),
            ("celestrak-gp", &mut self.ct),
        ] {
            let Some(q) = query else { continue };
            let mut rows = q.query([id])?;
            let Some(row) = rows.next()? else { continue };
            let epoch = utc::timestamp(row.get_ref(0)?.as_str()?)?
                .0
                .parse::<DateTime<Utc>>()?;
            if epoch > cutoff || best.as_ref().is_some_and(|p| p.epoch >= epoch) {
                continue;
            }
            let (Some(inclination), Some(eccentricity), Some(motion)) = (
                row.get::<_, Option<f64>>(1)?,
                row.get::<_, Option<f64>>(2)?,
                row.get::<_, Option<f64>>(3)?,
            ) else {
                continue;
            };
            if !(0.0..=180.).contains(&inclination) || !(0.0..1.).contains(&eccentricity) {
                continue;
            }
            let Some(summary) = spacesafety::catalogue::OrbitSummary::from_rev_per_day(motion)
            else {
                continue;
            };
            best = Some(Snapshot {
                source,
                epoch,
                inclination,
                eccentricity,
                motion,
                summary,
            });
        }
        Ok(best)
    }
}
