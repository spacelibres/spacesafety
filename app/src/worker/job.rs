use super::input::{self, Fingerprint};
use super::wire::{CloseApproach, JobStatus, ScreeningJob, ScreeningResult, TrajectorySample};
use crate::{
    Result,
    covariance::{Position, positive},
    encounter::{self, Sample},
    propagation::{State, norm},
    store,
};
use rusqlite::{Connection, OpenFlags};

use std::{
    array::from_fn,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

struct Loaded {
    points: Vec<Sample>,
    borrowed: bool,
    fingerprint: Option<Fingerprint>,
}

#[derive(Debug)]
pub(crate) enum InputError {
    Unavailable { side: &'static str, id: String },
    NoOverlap,
}

impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable { side, id } => {
                write!(f, "Unable to sample trajectory ({side}={id})")
            }
            Self::NoOverlap => f.write_str("no positive-duration trajectory overlap"),
        }
    }
}
impl std::error::Error for InputError {}

fn samples(t: &TrajectorySample, db: Option<&Connection>) -> Result<Loaded> {
    let result = if t.states.is_empty() {
        let db = db.ok_or("no trajectory store")?;
        let (fingerprint, track) = Fingerprint::read(db, &t.trajectory_id, &t.object_id)?;
        return Ok(Loaded {
            points: track.samples,
            borrowed: track.borrowed > 0,
            fingerprint: Some(fingerprint),
        });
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
    Ok(Loaded {
        points: result,
        borrowed: false,
        fingerprint: None,
    })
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

pub(crate) fn evaluate(
    db: Option<&Connection>,
    digest: &mut Vec<u8>,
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
    // Local handoff already holds the write transaction for this job.
    let tx = db
        .filter(|db| db.is_autocommit())
        .map(Connection::unchecked_transaction)
        .transpose()?;
    let load = |t: &TrajectorySample, side: &'static str| -> Result<Loaded> {
        check()?;
        samples(t, db).map_err(|_| {
            InputError::Unavailable {
                side,
                id: t.trajectory_id.clone(),
            }
            .into()
        })
    };
    let first = load(a, "primary")?;
    let second = load(b, "secondary")?;
    drop(tx);
    if let (Some(a), Some(b)) = (&first.fingerprint, &second.fingerprint) {
        *digest = input::pair(a, b, [x, y]).to_vec();
    }
    screen_loaded(
        &first.points,
        &second.points,
        radius,
        first.borrowed || second.borrowed,
        check,
    )
}

pub(super) fn screen_loaded(
    first: &[Sample],
    second: &[Sample],
    radius: Option<f64>,
    borrowed: bool,
    check: impl Fn() -> spacesafety::Result<()>,
) -> Result<Vec<CloseApproach>> {
    let radius = if borrowed { None } else { radius };
    let result = encounter::screen_with(first, second, radius, check)?;
    Ok(result
        .ok_or(InputError::NoOverlap)?
        .events
        .into_iter()
        .map(|event| {
            let mut answer = approach(event);
            if borrowed {
                answer.pc_failure_reason = "borrowed companion covariance".into();
            }
            answer
        })
        .collect())
}

#[test]
fn borrowed_covariance_never_yields_actionable_pc() {
    let j = super::tests::crossing();
    let a = samples(&j.primary.unwrap(), None).unwrap().points;
    let b = samples(&j.secondary.unwrap(), None).unwrap().points;
    let run = |borrowed| {
        screen_loaded(&a, &b, Some(2.), borrowed, || Ok(()))
            .unwrap()
            .remove(0)
    };
    let own = run(false);
    let borrowed = run(true);
    assert!(own.probability_of_collision.is_some());
    assert_eq!(borrowed.tca_epoch_ms, own.tca_epoch_ms);
    assert_eq!(borrowed.total_miss_distance_km, own.total_miss_distance_km);
    assert!(borrowed.probability_of_collision.is_none());
    assert_eq!(borrowed.pc_failure_reason, "borrowed companion covariance");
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
    let mut input_sha256 = Vec::new();
    let outcome = (|| -> Result<_> {
        let stored = job
            .primary
            .iter()
            .chain(&job.secondary)
            .any(|t| t.states.is_empty());
        let db = stored
            .then(|| store::connect(OpenFlags::SQLITE_OPEN_READ_ONLY))
            .transpose()?;
        evaluate(db.as_ref(), &mut input_sha256, &job, check)
    })();
    let mut result = ScreeningResult {
        input_sha256,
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
