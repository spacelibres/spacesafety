use super::wire::{CloseApproach, JobStatus, ScreeningJob, ScreeningResult, TrajectorySample};
use crate::{
    Result,
    covariance::{Position, positive},
    encounter::{self, Sample},
    itc,
    propagation::{State, norm},
    store,
};
use rusqlite::{Connection, OpenFlags};

use std::{
    array::from_fn,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

fn samples(t: &TrajectorySample, db: Option<&Connection>) -> Result<Vec<Sample>> {
    let result = if t.states.is_empty() {
        let db = db.ok_or("no trajectory store")?;
        let id = db.query_row(
            "SELECT i.norad_id FROM itc_origins i JOIN trajectories t ON t.id=i.trajectory_id
             WHERE t.id=?1 AND t.object_id=?2 AND t.file_format='itc' AND t.companion_id IS NULL",
            [&t.trajectory_id, &t.object_id],
            |row| row.get::<_, i64>(0),
        )?;
        itc::lookup(db, id, Some(&t.trajectory_id))?.0
    } else {
        if !(2..=16384).contains(&t.states.len()) {
            return Err("invalid state count".into());
        }
        let mut out = Vec::with_capacity(t.states.len());
        for p in &t.states {
            let c = &p.covariance;
            let cov = match c.len() {
                0 => None,
                36 if c.iter().all(|x| x.is_finite()) => {
                    let m: Position = from_fn(|i| from_fn(|j| c[6 * i + j]));
                    positive(&m).then_some(m)
                }
                _ => return Err("invalid covariance".into()),
            };
            if !(0..=253402300799999).contains(&p.epoch_ms) {
                return Err("invalid epoch".into());
            }
            out.push(Sample {
                epoch_ms: p.epoch_ms,
                state: State {
                    r: [p.px, p.py, p.pz],
                    v: [p.vx, p.vy, p.vz],
                }
                .validate()?,
                position_covariance_km2: cov,
            });
        }
        out
    };
    if result
        .iter()
        .any(|p| norm(p.state.r) < 6478.137 || norm(p.state.v) > 70.)
    {
        return Err("outside screening domain".into());
    }
    Ok(result)
}

fn approach(e: spacesafety::ScreeningEvent) -> CloseApproach {
    let a = e.approach;
    let [cov_xx, cov_xy, cov_yy] = a.plane_covariance_km2.unwrap_or_default();
    let [rtn_r, rtn_t, rtn_n] = e.primary_rtn_m.map(|x| x / 1000.);
    CloseApproach {
        tca_epoch_ms: a.tca_epoch_ms,
        miss_distance_km: a.plane_miss_m.unwrap_or(a.distance_m) / 1000.,
        total_miss_distance_km: a.distance_m / 1000.,
        relative_speed_km_s: a.relative_speed_km_s,
        probability_of_collision: a.pc.ok(),
        pc_failure_reason: a.pc.err().map(|e| e.to_string()).unwrap_or_default(),
        rtn_r,
        rtn_t,
        rtn_n,
        cov_xx,
        cov_xy,
        cov_yy,
        low_relative_speed: a.low_relative_speed(),
    }
}

fn evaluate(
    job: &ScreeningJob,
    check: impl Fn() -> spacesafety::Result<()>,
) -> Result<Vec<CloseApproach>> {
    check()?;
    let a = job.primary.as_ref().ok_or("missing primary")?;
    let b = job.secondary.as_ref().ok_or("missing secondary")?;
    if a.trajectory_id.is_empty()
        || b.trajectory_id.is_empty()
        || a.trajectory_id == b.trajectory_id
        || (!a.object_id.is_empty() && a.object_id == b.object_id)
    {
        return Err("invalid trajectory pair".into());
    }
    let x = a.hard_body_radius_km;
    let y = b.hard_body_radius_km;
    let radius = 1000. * (x + y);
    if !radius.is_finite() || x < 0. || y < 0. {
        return Err("invalid radius".into());
    }
    let radius = (x > 0. && y > 0.).then_some(radius);
    let mut db = if a.states.is_empty() || b.states.is_empty() {
        Some(store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?)
    } else {
        None
    };
    let tx = db.as_mut().map(Connection::transaction).transpose()?;
    let load = |t: &TrajectorySample, side: &str| -> Result<Vec<Sample>> {
        check()?;
        samples(t, tx.as_deref())
            .map_err(|_| format!("Unable to sample trajectory ({side}={})", t.trajectory_id).into())
    };
    let first = load(a, "primary")?;
    let second = load(b, "secondary")?;
    drop(tx);
    let result = encounter::screen_with(&first, &second, radius, check)?;
    Ok(result
        .ok_or("no positive-duration trajectory overlap")?
        .events
        .into_iter()
        .map(approach)
        .collect())
}

pub fn execute(job: ScreeningJob, cancel: &AtomicBool, timeout: Duration) -> ScreeningResult {
    let start = Instant::now();
    let check = || -> spacesafety::Result<()> {
        if cancel.load(Ordering::Relaxed) {
            return Err(spacesafety::Error::Cancelled);
        }
        if start.elapsed() >= timeout {
            return Err(spacesafety::Error::Deadline);
        }
        Ok(())
    };
    let outcome = evaluate(&job, check);
    let mut result = ScreeningResult {
        job_id: job.job_id,
        compute_ms: start.elapsed().as_millis().min(u32::MAX as u128) as u32,
        ..Default::default()
    };
    if let Err(e) = check() {
        result.status = JobStatus::Timeout as i32;
        result.error = e.to_string();
    } else {
        match outcome {
            Ok(events) => {
                result.approaches = events;
                result.status = JobStatus::Completed as i32
            }
            Err(e) => {
                result.status = JobStatus::Failed as i32;
                result.error = e.to_string()
            }
        }
    }
    result
}
