//! Shared coverage accounting for the public CLI and scoped globe.
use crate::{Result, diagnostics};
use rusqlite::{Connection, OptionalExtension, Row};
use serde_json::{Value, json};
use spacesafety::catalogue::{Heights, LeoStatus, ObjectClass, SatcatEntry};
use spacesafety_gp::{
    Frame, MeanElements, Orbit,
    chrono::{DateTime, Duration, Utc},
};
pub(crate) fn elements(
    r: &Row<'_>,
    epoch: DateTime<Utc>,
    offset: usize,
) -> crate::Result<MeanElements> {
    Ok(MeanElements {
        norad_id: u64::from(r.get::<_, u32>(0)?),
        epoch,
        mean_motion_rev_per_day: r.get(offset + 2)?,
        eccentricity: r.get(offset + 3)?,
        inclination_deg: r.get(offset + 4)?,
        raan_deg: r.get(offset + 5)?,
        arg_perigee_deg: r.get(offset + 6)?,
        mean_anomaly_deg: r.get(offset + 7)?,
        ephemeris_type: r.get(offset + 8)?,
        bstar: r.get(offset + 9)?,
    })
}
pub(crate) fn observed(db: &Connection) -> rusqlite::Result<Option<DateTime<Utc>>> {
    if !db.table_exists(None, "environment_snapshot")? {
        return Ok(None);
    }
    let ms:Option<i64>=db.query_row("SELECT unixepoch(last_observed)*1000-1000 FROM environment_snapshot WHERE source='CelesTrak EOP CSV'",[],|r|r.get(0)).optional()?.flatten();
    Ok(ms.and_then(DateTime::from_timestamp_millis))
}
struct Projection {
    norad: u64,
    metres: [i32; 3],
    height_km: i32,
    inertial_cm_s: [i32; 3],
}
fn project(
    e: &MeanElements,
    instant: DateTime<Utc>,
    transform: &crate::frames::Transform,
) -> crate::Result<Projection> {
    let pv = Orbit::from_gp(e)
        .and_then(|o| o.at_utc(instant, Frame::Eme2000))
        .map_err(|_| "GP propagation failed")?;
    let r = transform
        .terrestrial(crate::propagation::State {
            r: pv.position_km,
            v: pv.velocity_km_s,
        })?
        .r;
    if r.iter().any(|v| !v.is_finite() || v.abs() > 2_147_483.) {
        return Err("outside snapshot range".into());
    }
    Ok(Projection {
        norad: e.norad_id,
        metres: r.map(|v| (v * 1000.).round() as i32),
        height_km: (crate::propagation::norm(r) - 6371.).round() as i32,
        inertial_cm_s: pv.velocity_km_s.map(|v| (v * 100000.).round() as i32),
    })
}
// Resolve optional tables before preparing the statement. The anonymous path
// never inspects or binds an authenticated source.
pub(crate) fn query(
    db: &Connection,
    protected: bool,
    all: bool,
) -> rusqlite::Result<Option<String>> {
    query_with_operators(db, protected, all, false)
}
fn query_with_operators(
    db: &Connection,
    protected: bool,
    all: bool,
    operators: bool,
) -> rusqlite::Result<Option<String>> {
    let ct = db.table_exists(None, "ct_gp")?;
    let mut prefix = String::new();
    let mut backup = "";
    let st = protected && db.table_exists(None, "space_track_gp")?;
    let mut sets = Vec::new();
    let mut joins = String::new();
    let mut searches = vec!["?1=''", "CAST(p.norad AS TEXT)=?1"];
    let cols = if ct {
        let gp = crate::debris::relation(db)?;
        prefix = format!(
            "WITH fleet_gp AS (SELECT norad,name,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar,0 AS from_book FROM {gp}"
        );
        if crate::spacebook::available(db)? {
            prefix=format!("WITH eligible_book AS (SELECT b.norad,c.name,b.epoch,b.motion,b.eccentricity,b.inclination,b.raan,b.argp,b.anomaly,b.ephemeris,b.bstar
                FROM sb_omm b JOIN sb_catalogue k USING(norad) JOIN ct_satcat c USING(norad)
                WHERE b.intl<>'' AND k.intl=b.intl AND c.intl=b.intl AND k.decay IS NULL AND coalesce(c.decay,'')=''
                AND c.center='EA' AND c.orbit_type='ORB' AND b.ephemeris=0),
                fleet_gp AS (SELECT norad,name,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar,0 AS from_book FROM {gp}
                UNION ALL SELECT b.*,1 FROM eligible_book b WHERE NOT EXISTS(SELECT 1 FROM {gp} existing WHERE existing.norad=b.norad)");
            backup = ",b.epoch,b.motion,b.eccentricity,b.inclination,b.raan,b.argp,b.anomaly,b.ephemeris,b.bstar";
        }
        prefix.push_str(") ");
        sets.push("SELECT norad FROM fleet_gp");
        joins.push_str(" LEFT JOIN fleet_gp g ON g.norad=p.norad");
        if !backup.is_empty() {
            joins.push_str(" LEFT JOIN eligible_book b ON b.norad=g.norad AND g.from_book=0")
        }
        searches.push("instr(upper(g.name),upper(?1))>0");
        "g.epoch,g.motion,g.eccentricity,g.inclination,g.raan,g.argp,g.anomaly,g.ephemeris,g.bstar"
    } else {
        "NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL"
    };
    let tle = if st {
        sets.push("SELECT norad_id AS norad FROM space_track_gp");
        joins.push_str(" LEFT JOIN space_track_gp t ON t.norad_id=p.norad");
        searches.push("instr(upper(t.name),upper(?1))>0");
        "t.line1,t.line2"
    } else {
        "NULL,NULL"
    };

    let omm = if st && db.table_exists(None, "space_track_omm")? {
        joins.push_str(" LEFT JOIN space_track_omm o ON o.norad_id=t.norad_id AND o.epoch=t.epoch");
        "o.epoch,o.motion,o.eccentricity,o.inclination,o.raan,o.argp,o.anomaly,o.ephemeris,o.bstar"
    } else {
        "NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL"
    };
    let satcat = db.table_exists(None, "ct_satcat")?;
    if operators && all && satcat {
        sets.push("SELECT DISTINCT norad FROM ct_supgp WHERE norad BETWEEN 1 AND 999999999");
    }
    let extra = protected && db.table_exists(None, "space_track_satcat")?;
    if !all {
        sets.clear();
        if satcat {
            sets.push("SELECT norad FROM ct_satcat WHERE norad>0")
        }
        if extra {
            sets.push("SELECT norad_id AS norad FROM space_track_satcat WHERE norad_id>0")
        }
    }
    if sets.is_empty() {
        return Ok(None);
    }
    if satcat {
        joins.push_str(" LEFT JOIN ct_satcat s ON s.norad=p.norad");
        searches.push("instr(upper(s.name),upper(?1))>0");
    }
    if extra {
        joins.push_str(" LEFT JOIN space_track_satcat a ON a.norad_id=p.norad");
        searches.push("instr(upper(a.sat_name),upper(?1))>0");
    }
    let heights = match (satcat, extra) {
        (true, true) => {
            "CASE WHEN s.norad IS NULL THEN a.perigee_km ELSE s.perigee END,CASE WHEN s.norad IS NULL THEN a.apogee_km ELSE s.apogee END,CASE WHEN s.norad IS NULL AND a.norad_id IS NOT NULL THEN 'EA' ELSE s.center END"
        }
        (true, false) => "s.perigee,s.apogee,s.center",
        (false, true) => "a.perigee_km,a.apogee_km,'EA'",
        _ => "NULL,NULL,NULL",
    };
    let public = if satcat {
        "s.norad,s.orbit_type,s.decay,s.kind"
    } else {
        "NULL,NULL,NULL,NULL"
    };
    let auth = if extra {
        "a.norad_id,a.decay,a.object_type"
    } else {
        "NULL,NULL,NULL"
    };
    let has_gp = match (ct, st) {
        (true, true) => "g.norad IS NOT NULL OR t.norad_id IS NOT NULL",
        (true, false) => "g.norad IS NOT NULL",
        (false, true) => "t.norad_id IS NOT NULL",
        _ => "0",
    };
    let book_column = if ct { "coalesce(g.from_book,0)" } else { "0" };
    Ok(Some(format!(
        "{prefix}SELECT p.norad,{cols},{heights},{tle},{public},{auth},({has_gp}),{book_column},{omm}{backup} FROM ({}) p{joins} WHERE {} ORDER BY p.norad",
        sets.join(" UNION "),
        searches.join(" OR ")
    )))
}
fn selected(
    r: &Row<'_>,
    instant: DateTime<Utc>,
    cutoff: DateTime<Utc>,
) -> std::result::Result<(DateTime<Utc>, Option<MeanElements>), Outcome> {
    let ct = r
        .get::<_, String>(1)
        .ok()
        .and_then(|s| s.parse::<DateTime<Utc>>().ok());
    let st = (|| {
        if let Ok(epoch) = r.get::<_, String>(24) {
            return elements(r, epoch.parse().ok()?, 23).ok();
        }
        let a = r.get::<_, String>(13).ok()?;
        let b = r.get::<_, String>(14).ok()?;
        let data = spacesafety_gp::Elements::from_tle(None, a.as_bytes(), b.as_bytes()).ok()?;
        (data.norad_id == u64::from(r.get::<_, u32>(0).ok()?)).then(|| MeanElements::from(&data))
    })();
    // Candidates are ordered so Space-Track wins an exact tie.
    let mut reason = Outcome::Failed;
    let mut best = None;
    for (epoch, track) in [ct.map(|e| (e, None)), st.map(|e| (e.epoch, Some(e)))]
        .into_iter()
        .flatten()
    {
        if epoch > cutoff {
            if matches!(reason, Outcome::Failed) {
                reason = Outcome::Future;
            }
        } else if instant.signed_duration_since(epoch).abs() > Duration::days(7) {
            reason = Outcome::Stale;
        } else if best.is_none_or(|(prev, _)| epoch >= prev) {
            best = Some((epoch, track));
        }
    }
    best.ok_or(reason)
}

// Preserve primary-source priority. Only use a matched alternative if the
// primary epochs failed the time gates; never splice fields from two fits.
fn alternate(r: &Row<'_>, instant: DateTime<Utc>, cutoff: DateTime<Utc>) -> Option<MeanElements> {
    let epoch = r.get::<_, String>(33).ok()?.parse().ok()?;
    if epoch > cutoff || instant.signed_duration_since(epoch).abs() > Duration::days(7) {
        return None;
    }
    elements(r, epoch, 32).ok()
}
#[derive(Default, Clone, Copy)]
pub(crate) struct Counts {
    pub shown: usize,
    pub missing: usize,
    pub stale: usize,
    pub future: usize,
    pub back_propagated: usize,
    pub failed: usize,
}
impl Counts {
    pub fn total(&self) -> usize {
        self.shown + self.missing + self.stale + self.future + self.failed
    }
    fn report(self) -> Value {
        json!({"total":self.total(),"projected":self.shown,"missing_gp":self.missing,"outside_window":self.stale,"future_epoch":self.future,"back_propagated":self.back_propagated,"failed":self.failed})
    }
}
pub(crate) const CLASSES: [ObjectClass; 4] = [
    ObjectClass::Payload,
    ObjectClass::Debris,
    ObjectClass::RocketBody,
    ObjectClass::Unknown,
];
struct Cutoff(DateTime<Utc>);
impl Default for Cutoff {
    fn default() -> Self {
        Self(std::time::SystemTime::now().into())
    }
}
#[derive(Default)]
pub(crate) struct Coverage {
    cutoff: Cutoff,
    pub counts: Counts,
    pub classes: [Counts; 4],
    pub track: usize,
    pub book: usize,
    pub supplement: usize,
    pub supgp: usize,
    operators: std::collections::BTreeMap<u32, MeanElements>,
    pub omitted: std::collections::BTreeMap<u32, &'static str>,
}
#[derive(Debug, Clone, Copy, PartialEq)]
enum Outcome {
    Shown(bool),
    Future,
    Missing,
    Stale,
    Failed,
}
impl Coverage {
    #[cfg(feature = "http")]
    pub fn scene_query(
        &mut self,
        db: &Connection,
        protected: bool,
        all: bool,
        at: DateTime<Utc>,
        current: bool,
    ) -> rusqlite::Result<Option<String>> {
        self.operators.clear();
        if current {
            self.cutoff = Cutoff(at);
        }
        if current
            && !protected
            && db.table_exists(None, "ct_satcat")?
            && db.table_exists(None, "ct_supgp")?
        {
            self.operators = spacesafety_catalogue::assessment::operator_inputs(db, at)?;
        }
        if self.operators.is_empty() {
            query(db, protected, all)
        } else {
            query_with_operators(db, protected, all, true)
        }
    }
    pub fn shown_ct(&self) -> usize {
        self.counts.shown - self.book - self.track - self.supgp
    }
    pub fn scan(
        &mut self,
        rows: &mut rusqlite::Rows<'_>,
        all: bool,
        instant: DateTime<Utc>,
        transform: &crate::frames::Transform,
        limit: usize,
        mut plot: impl FnMut(u64, [i32; 3], i32, [i32; 3]),
    ) -> rusqlite::Result<bool> {
        while let Some(r) = rows.next()? {
            let text = |i: usize| {
                r.get_ref(i)
                    .ok()
                    .and_then(|v| v.as_str().ok())
                    .unwrap_or("")
                    .trim()
            };
            let public = r.get::<_, Option<i64>>(15)?.is_some();
            let extra = !public && r.get::<_, Option<i64>>(19)?.is_some();
            if !all {
                let heights = r.get::<_, f64>(10).ok().zip(r.get::<_, f64>(11).ok()).map(
                    |(perigee_km, apogee_km)| Heights {
                        perigee_km,
                        apogee_km,
                    },
                );
                if extra {
                    // Space-Track alone does not supply the public ORB flag.
                    if !text(20).is_empty()
                        || !heights
                            .is_some_and(|h| h.regime() == spacesafety::catalogue::Regime::Leo)
                    {
                        continue;
                    }
                    self.supplement += 1;
                } else {
                    let entry = SatcatEntry {
                        center: text(12),
                        orbit_type: text(16),
                        decay_date: text(17),
                        heights,
                        ..Default::default()
                    };
                    if entry.leo_status() != LeoStatus::Included || !text(20).is_empty() {
                        continue;
                    }
                }
            }
            let id = r.get::<_, u32>(0)?;
            let regular = r.get::<_, bool>(22)?;
            let operator = self
                .operators
                .get(&id)
                .filter(|_| public && text(12) == "EA" && text(16) == "ORB" && text(17).is_empty());
            if all && !regular && operator.is_none() {
                continue;
            }
            if self.counts.total() >= limit {
                return Ok(false);
            }
            let class = spacesafety::catalogue::Evidence {
                celestrak: text(18),
                space_track: text(21),
                ..Default::default()
            }
            .classify()
            .object_class;
            let index = CLASSES.iter().position(|c| *c == class).unwrap();
            let primary = if regular {
                selected(r, instant, self.cutoff.0)
            } else {
                Err(Outcome::Missing)
            };
            let mut reason = primary.as_ref().err().copied().unwrap_or(Outcome::Failed);
            let base = match primary {
                Ok((epoch, track)) => {
                    let from_book = track.is_none() && r.get::<_, bool>(23)?;
                    track
                        .map_or_else(|| elements(r, epoch, 0), Ok)
                        .ok()
                        .map(|gp| (gp, track.is_some(), from_book))
                }
                Err(_) if regular => {
                    alternate(r, instant, self.cutoff.0).map(|gp| (gp, false, true))
                }
                Err(_) => None,
            };
            // Try a strictly newer operator fit first. Never splice fields or lose a
            // previously displayable point when propagation of a candidate fails.
            let newer =
                operator.filter(|fit| base.as_ref().is_none_or(|(gp, _, _)| fit.epoch > gp.epoch));
            let mut outcome = None;
            for (gp, track, book, supgp) in newer
                .map(|fit| (fit, false, false, true))
                .into_iter()
                .chain(
                    base.as_ref()
                        .map(|(gp, track, book)| (gp, *track, *book, false)),
                )
            {
                if let Ok(p) = project(gp, instant, transform) {
                    self.track += usize::from(track);
                    self.book += usize::from(book);
                    self.supgp += usize::from(supgp);
                    plot(p.norad, p.metres, p.height_km, p.inertial_cm_s);
                    outcome = Some(Outcome::Shown(gp.epoch > instant));
                    break;
                }
                reason = Outcome::Failed;
            }
            let outcome = outcome.unwrap_or(reason);
            if !matches!(outcome, Outcome::Shown(_)) {
                self.omitted.insert(
                    id,
                    match outcome {
                        Outcome::Future => "future",
                        Outcome::Missing => "missing",
                        Outcome::Stale => "stale",
                        _ => "failed",
                    },
                );
            }
            for c in [&mut self.counts, &mut self.classes[index]] {
                match outcome {
                    Outcome::Shown(back) => {
                        c.shown += 1;
                        c.back_propagated += usize::from(back);
                    }
                    Outcome::Future => c.future += 1,
                    Outcome::Missing => c.missing += 1,
                    Outcome::Stale => c.stale += 1,
                    Outcome::Failed => c.failed += 1,
                }
            }
        }
        self.operators.clear();
        Ok(true)
    }
}
#[cfg(test)]
mod tests;

pub fn run() -> Result<Value> {
    let mut db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    let tx = db.transaction()?;
    let instant = observed(&tx)?.ok_or("observed EOP unavailable")?;
    let transform = crate::frames::Orientation::default().at(&tx, instant.timestamp_millis())?;
    let sql = query(&tx, false, false)?.ok_or("public SATCAT unavailable")?;
    let mut result = Coverage::default();
    result.scan(
        &mut tx.prepare(&sql)?.query([""])?,
        false,
        instant,
        &transform,
        usize::MAX,
        |_, _, _, _| {},
    )?;
    let mut classes = json!({});
    for (class, counts) in CLASSES.into_iter().zip(result.classes) {
        classes[class.code()] = counts.report()
    }
    Ok(
        json!({"scope":"public_satcat_leo","as_of_utc":result.cutoff.0.to_rfc3339(),"instant_utc":instant.to_rfc3339(),"window_days":7,"frame":"ITRF",
        "projected_by_source":{"celestrak":result.shown_ct(),"spacebook":result.book},
        "counts":result.counts.report(),"classes":classes}),
    )
}
