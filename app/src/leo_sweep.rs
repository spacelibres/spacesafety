//! Local GP screening. Release the input snapshot before CPU intensive propagation.
use crate::{Result, diagnostics::Settings};
use rusqlite::{Connection, OpenFlags, params};
use spacesafety::catalogue::{Heights, LeoStatus, SatcatEntry, fusion::complete_cospar};
use spacesafety_catalogue::assessment::{
    operator_inputs,
    sweep::{Approach, Batch, Coverage, UpdatedPass},
};
use spacesafety_gp::{
    MeanElements, Orbit,
    chrono::{DateTime, Duration, Utc},
    sweep::{Encounter, one_hour},
};
use std::{collections::BTreeMap, time::Instant};
type Time = DateTime<Utc>;
type Reports = BTreeMap<[u32; 2], Vec<Time>>;
fn reports(db: &Connection, t: Time, cdm: bool) -> Result<Option<Reports>> {
    let (table, sql) = if cdm {
        (
            "space_track_cdm_public",
            "SELECT sat1_norad,sat2_norad,tca,created FROM space_track_cdm_public",
        )
    } else {
        (
            "socrates_event",
            "SELECT norad1,norad2,tca,NULL FROM socrates_event",
        )
    };
    if !db.table_exists(None, table)? {
        return Ok(None);
    }
    let mut q = db.prepare(&format!("{sql} WHERE tca>=?1 AND tca<?2 LIMIT 100001"))?;
    let mut rows = q.query(params![
        (t - Duration::minutes(11)).to_rfc3339(),
        (t + Duration::minutes(71)).to_rfc3339()
    ])?;
    let mut out = Reports::new();
    let mut n = 0;
    while let Some(r) = rows.next()? {
        n += 1;
        if n > 100000 {
            return Err("comparison limit".into());
        }
        if cdm && r.get::<_, String>(3)?.parse::<Time>()? > t {
            continue;
        }
        let mut ids = [r.get(0)?, r.get(1)?];
        ids.sort();
        out.entry(ids)
            .or_default()
            .push(r.get::<_, String>(2)?.parse()?);
    }
    Ok(Some(out))
}
fn matches(data: &Option<Reports>, ids: [u32; 2], t: Time) -> bool {
    data.as_ref()
        .and_then(|m| m.get(&ids))
        .is_some_and(|times| {
            times
                .iter()
                .any(|a| (*a - t).abs() <= Duration::minutes(10))
        })
}
fn inputs(
    db: &Connection,
    start: Time,
    c: &mut Coverage,
) -> Result<Vec<(MeanElements, &'static str)>> {
    let mut selected = Vec::new();
    let gp = crate::debris::relation(db)?;
    let (book, join) = if crate::spacebook::available(db)? {
        (
            "b.epoch,b.motion,b.eccentricity,b.inclination,b.raan,b.argp,b.anomaly,b.ephemeris,b.bstar,b.intl,k.intl,k.decay",
            "LEFT JOIN sb_omm b ON b.norad=c.norad LEFT JOIN sb_catalogue k ON k.norad=c.norad",
        )
    } else {
        (
            "NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL",
            "",
        )
    };
    let mut q=db.prepare(&format!("SELECT c.norad,g.epoch,g.motion,g.eccentricity,g.inclination,g.raan,g.argp,g.anomaly,g.ephemeris,g.bstar,{book},c.intl,g.intl,c.name,c.kind,c.center,c.orbit_type,c.decay,c.perigee,c.apogee FROM ct_satcat c LEFT JOIN {gp} g ON c.norad=g.norad {join} WHERE typeof(c.norad)='integer' AND c.norad BETWEEN 1 AND 999999999 ORDER BY c.norad"))?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let text = |i: usize| -> rusqlite::Result<&str> {
            Ok(r.get_ref(i)?.as_str_or_null()?.unwrap_or_default())
        };
        let Some((p, a)) = r
            .get::<_, Option<f64>>(29)?
            .zip(r.get::<_, Option<f64>>(30)?)
        else {
            continue;
        };
        let entry = SatcatEntry {
            name: text(24)?,
            kind: text(25)?,
            center: text(26)?,
            orbit_type: text(27)?,
            decay_date: text(28)?,
            heights: Some(Heights {
                perigee_km: p,
                apogee_km: a,
            }),
        };
        if entry.leo_status() != LeoStatus::Included {
            continue;
        }
        c.total += 1;
        let intl = text(22)?;
        let mut best = None;
        let mut gap = &mut c.missing;
        for (offset, key, source) in [(0, 23, "ct_gp"), (9, 19, "sb_omm")] {
            let epoch = text(offset + 1)?;
            if epoch.is_empty() {
                continue;
            }
            if !complete_cospar(intl)
                || text(key)? != intl
                || (offset == 9
                    && (text(20)? != intl || r.get_ref(21)?.as_str_or_null()?.is_some()))
            {
                if offset == 0 || text(1)?.is_empty() {
                    gap = &mut c.identity
                }
                continue;
            }
            gap = &mut c.epoch;
            let Ok(t) = epoch.parse::<Time>() else {
                continue;
            };
            if t > start
                || start + Duration::hours(1) - t > Duration::days(7) - Duration::seconds(2)
            {
                continue;
            }
            gap = &mut c.failed;
            if let Ok(e) = crate::fleet::elements(r, t, offset)
                && e.ephemeris_type == 0
                && Orbit::from_gp(&e).is_ok()
                && best.is_none_or(|(a, _): (MeanElements, &str)| t > a.epoch)
            {
                best = Some((e, source))
            }
        }
        if let Some(v) = best {
            selected.push(v);
            if selected.len() > 50000 {
                return Err("GP input limit".into());
            }
        } else {
            *gap += 1
        }
    }
    Ok(selected)
}
fn replacement_pass(
    elements: &[MeanElements],
    sources: &[&'static str],
    excluded: &[usize],
    operators: &BTreeMap<u32, MeanElements>,
) -> (Vec<MeanElements>, Vec<&'static str>, usize) {
    let mut replaced = 0;
    let (data, origins) = elements
        .iter()
        .enumerate()
        .filter(|(i, _)| excluded.binary_search(i).is_err())
        .map(|(i, &e)| {
            if let Some(&fit) = operators.get(&(e.norad_id as u32))
                && fit.epoch > e.epoch
            {
                replaced += 1;
                (fit, "supgp")
            } else {
                (e, sources[i])
            }
        })
        .unzip();
    (data, origins, replaced)
}
fn once(save: bool) -> Result<()> {
    let clock = Instant::now();
    let flags = if save {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let mut db = Connection::open_with_flags(Settings::load()?.database(), flags)?;
    let start = Time::from_timestamp_millis(crate::store::now_ms()?).ok_or("invalid clock")?;
    let mut c = Coverage::default();
    let tx = db.transaction()?;
    let data = inputs(&tx, start, &mut c)?;
    let operators = operator_inputs(&tx, start)?;
    let cdm = reports(&tx, start, true)?;
    let socrates = reports(&tx, start, false)?;
    tx.commit()?;
    let (elements, sources): (Vec<_>, Vec<_>) = data.into_iter().unzip();
    let timeout = || clock.elapsed().as_secs() >= 90;
    let sweep = one_hour(&elements, start, timeout).map_err(|e| format!("GP sweep: {e:?}"))?;
    c.chord_candidates = sweep.chord_candidates;
    c.failed += sweep.excluded_indices.len();
    c.screened = elements.len() - sweep.excluded_indices.len();
    c.spacebook = sources
        .iter()
        .enumerate()
        .filter(|(i, s)| **s == "sb_omm" && sweep.excluded_indices.binary_search(i).is_err())
        .count();
    c.celestrak = c.screened - c.spacebook;
    let describe = |events: Vec<Encounter>, elements: &[MeanElements], sources: &[&str]| {
        events
            .into_iter()
            .map(|e| {
                let ids = e.indices.map(|i| elements[i].norad_id as u32);
                Approach {
                    ids,
                    epochs: e.indices.map(|i| elements[i].epoch),
                    sources: e.indices.map(|i| sources[i].to_owned()),
                    tca: e.tca,
                    miss_km: e.miss_km,
                    speed_km_s: e.speed_km_s,
                    altitude_km: e.altitude_km,
                    cdm: matches(&cdm, ids, e.tca),
                    socrates: matches(&socrates, ids, e.tca),
                }
            })
            .collect()
    };
    let (new_inputs, new_sources, replaced) =
        replacement_pass(&elements, &sources, &sweep.excluded_indices, &operators);
    let updated = if replaced == 0 {
        None
    } else {
        let pass =
            one_hour(&new_inputs, start, timeout).map_err(|e| format!("SupGP sweep: {e:?}"))?;
        if !pass.excluded_indices.is_empty() || new_inputs.len() != c.screened {
            return Err("incomplete comparison cohort".into());
        }
        Some(UpdatedPass {
            replaced,
            chord_candidates: pass.chord_candidates,
            events: describe(pass.events, &new_inputs, &new_sources),
        })
    };
    let events = describe(sweep.events, &elements, &sources);
    let batch = Batch {
        updated,
        start,
        until: start + Duration::hours(1),
        coverage: c,
        cdm_available: cdm.is_some(),
        socrates_available: socrates.is_some(),
        events,
    };
    let report = batch.summary(start).ok_or("incomplete sweep")?;
    if timeout() {
        return Err("GP time limit".into());
    }
    if save {
        batch.save(&mut db)?
    }
    println!(
        "{}",
        serde_json::json!({"elapsed_ms":clock.elapsed().as_millis(),"saved":save,"report":report})
    );
    Ok(())
}
pub(crate) fn run(args: &[String]) -> Result<()> {
    match args {
        [flag] if flag == "--dry-run" => once(false),
        [flag] if flag == "--once" => once(true),
        [flag] if flag == "--loop" => loop {
            if let Err(e) = once(true) {
                eprintln!("LEO sweep failed: {e}")
            }
            std::thread::sleep(std::time::Duration::from_secs(1800))
        },
        _ => Err("expected leo-sweep --dry-run | --once | --loop".into()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn leo_sweep_selects_complete_valid_set() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE ct_satcat AS SELECT 1 norad,'2025-001A' intl,'A' name,'PAY' kind,'EA' center,'ORB' orbit_type,NULL decay,420 perigee,440 apogee;
        CREATE TABLE ct_gp AS SELECT 1 norad,'2025-001A' intl,'2026-11-30T00:00:00Z' epoch,15. motion,0.001 eccentricity,45. inclination,80. raan,30. argp,22. anomaly,0 ephemeris,0. bstar;").unwrap();
        let t = "2026-12-01T10:00:00Z".parse().unwrap();
        let select = || inputs(&db, t, &mut Coverage::default()).unwrap();
        assert_eq!(select()[0].1, "ct_gp");
        let base = select()[0].0;
        let mut ops = BTreeMap::from([(1, base)]);
        assert_eq!(replacement_pass(&[base], &["ct_gp"], &[], &ops).2, 0);
        ops.get_mut(&1).unwrap().epoch += Duration::seconds(1);
        let (tracks, labels, n) = replacement_pass(&[base], &["ct_gp"], &[], &ops);
        assert_eq!(n, 1);
        assert_eq!(tracks[0], ops[&1]);
        assert_eq!(labels, ["supgp"]);
        assert!(
            replacement_pass(&[base], &["ct_gp"], &[0], &ops)
                .0
                .is_empty()
        );
        db.execute_batch("CREATE TABLE sb_catalogue AS SELECT * FROM ct_satcat; CREATE TABLE sb_omm AS SELECT * FROM ct_gp;UPDATE sb_omm SET epoch='2026-12-01T08:00:00Z',raan=36.").unwrap();
        assert_eq!(select()[0].0.raan_deg, 36.);
        db.execute_batch("UPDATE sb_catalogue SET intl='2025-001B'")
            .unwrap();
        assert_eq!(select()[0].1, "ct_gp");
        db.execute_batch("UPDATE ct_gp SET epoch='2026-12-01T12:00:00Z'")
            .unwrap();
        assert!(select().is_empty());
        db.execute_batch("UPDATE ct_gp SET epoch='2026-11-24T10:30:00Z'")
            .unwrap();
        assert!(select().is_empty());
    }
    #[test]
    fn leo_sweep_order_and_time() {
        let db = Connection::open_in_memory().unwrap();
        let t = "2026-12-01T10:00:00Z".parse().unwrap();
        assert!(reports(&db, t, true).unwrap().is_none());
        db.execute_batch("CREATE TABLE space_track_cdm_public(sat1_norad,sat2_norad,tca,created);
 INSERT INTO space_track_cdm_public VALUES(2,1,'2026-12-01T10:00:00Z','2026-12-01T09:59:00Z'),(1,2,'2026-12-01T10:11:00Z','2026-12-01T10:01:00Z')").unwrap();
        let r = reports(&db, t, true).unwrap();
        assert!(matches(&r, [1, 2], t + Duration::minutes(10)));
        assert!(!matches(&r, [1, 2], t + Duration::minutes(11)));
    }
}
