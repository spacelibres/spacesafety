//! Same-object prediction comparisons. The caller identifies a reference;
//! agreement with another prediction is not proof of observational accuracy.
//! All input samples must be in EME2000. Output order is radial, transverse, normal.
use crate::{
    Result, Sample, Vector,
    covariance::{positive, rtn_axes},
    encounter::validate_track,
    propagation::dot,
};
use std::array::from_fn;

/// Time measured from each prediction's first state, not its upload time.
#[derive(Clone, Copy, Debug)]
pub struct Comparison {
    pub horizon_ms: i64,
    /// Maximum bracketing interval for linear interpolation. Zero requires exact epochs.
    pub max_gap_ms: i64,
}
impl Default for Comparison {
    fn default() -> Self {
        Self {
            horizon_ms: 10_800_000,
            max_gap_ms: 60_000,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    PredictionWindow,
    ReferenceWindow,
    PredictionGap,
    ReferenceGap,
}
#[derive(Debug, Clone, Copy)]
pub struct Difference {
    /// Prediction minus reference, projected onto the reference RTN basis.
    pub error_m: Vector,
    /// Prediction uncertainty only. A missing or invalid matrix yields None.
    pub sigma_m: Option<Vector>,
    pub absolute_z: Option<Vector>,
    pub prediction_interpolated: bool,
    pub reference_interpolated: bool,
}
#[derive(Debug, Clone, Copy)]
pub struct Evaluation {
    pub prediction_index: usize,
    pub start_ms: i64,
    pub target_ms: i64,
    pub difference: std::result::Result<Difference, Unavailable>,
}
#[derive(Debug, Clone, Copy)]
pub struct QuantilePoint {
    pub value: f64,
    pub cumulative_probability: f64,
}
#[derive(Debug)]
pub struct AxisSummary {
    pub mean_m: f64,
    pub population_std_m: f64,
    pub rms_m: f64,
    pub sigma_count: usize,
    pub mean_absolute_z: Option<f64>,
    pub fraction_outside_3_sigma: Option<f64>,
    pub error_cdf: Vec<QuantilePoint>,
    pub absolute_z_cdf: Vec<QuantilePoint>,
}
#[derive(Debug)]
pub struct Report {
    /// Chronological, with original indices retained, including unavailable predictions.
    pub evaluations: Vec<Evaluation>,
    pub compared: usize,
    pub rtn: Option<[AxisSummary; 3]>,
}
fn cdf(mut v: Vec<f64>) -> Vec<QuantilePoint> {
    v.sort_by(f64::total_cmp);
    let n = v.len() as f64;
    v.into_iter()
        .enumerate()
        .map(|(i, value)| QuantilePoint {
            value,
            cumulative_probability: (i + 1) as f64 / n,
        })
        .collect()
}
fn summarize(rows: &[Evaluation], axis: usize) -> AxisSummary {
    let mut errors = Vec::new();
    let mut z = Vec::new();
    for d in rows.iter().filter_map(|r| r.difference.as_ref().ok()) {
        errors.push(d.error_m[axis]);
        if let Some(v) = d.absolute_z {
            z.push(v[axis])
        }
    }
    let n = errors.len() as f64;
    let mean = errors.iter().sum::<f64>() / n;
    let k = z.len();
    AxisSummary {
        mean_m: mean,
        population_std_m: (errors.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n).sqrt(),
        rms_m: (errors.iter().map(|x| x * x).sum::<f64>() / n).sqrt(),
        sigma_count: k,
        mean_absolute_z: (k > 0).then(|| z.iter().map(|x| x / k as f64).sum()),
        fraction_outside_3_sigma: (k > 0)
            .then(|| z.iter().filter(|&&x| x > 3.).count() as f64 / k as f64),
        error_cdf: cdf(errors),
        absolute_z_cdf: cdf(z),
    }
}

fn sample(
    track: &[Sample],
    t: i64,
    gap: i64,
    window: Unavailable,
    hole: Unavailable,
) -> std::result::Result<(Sample, bool), Unavailable> {
    match track.binary_search_by_key(&t, |p| p.epoch_ms) {
        Ok(i) => Ok((track[i], false)),
        Err(i) if i == 0 || i == track.len() => Err(window),
        Err(i) => {
            let (a, b) = (track[i - 1], track[i]);
            if b.epoch_ms - a.epoch_ms > gap {
                return Err(hole);
            }
            let mut p = a.at(b, t as f64);
            if ![a, b]
                .iter()
                .all(|x| x.position_covariance_km2.as_ref().is_some_and(positive))
            {
                p.position_covariance_km2 = None
            }
            Ok((p, true))
        }
    }
}
fn difference((p, pi): (Sample, bool), (r, ri): (Sample, bool)) -> Result<Difference> {
    p.state.validate()?;
    let basis = rtn_axes(r.state)?;
    let axis = |i: usize| basis.map(|row| row[i]);
    let delta = from_fn(|i| p.state.r[i] - r.state.r[i]);
    let error_m = from_fn(|i| dot(axis(i), delta) * 1000.);
    let sigma_m = p
        .position_covariance_km2
        .filter(positive)
        .map(|m| {
            from_fn(|i| {
                let u = axis(i);
                dot(u, m.map(|row| dot(row, u))).sqrt() * 1000.
            })
        })
        .filter(|s: &Vector| s.iter().all(|&x| x > 0. && x.is_finite()));
    let absolute_z = sigma_m.map(|s| from_fn(|i| error_m[i].abs() / s[i]));
    Ok(Difference {
        error_m,
        sigma_m,
        absolute_z,
        prediction_interpolated: pi,
        reference_interpolated: ri,
    })
}
impl Comparison {
    /// Compare one prediction at a time without copying or retaining input tracks.
    /// Invalid grids and undefined RTN bases fail the call. Window misses stay explicit.
    pub fn evaluate<'a>(
        &self,
        reference: &[Sample],
        predictions: impl IntoIterator<Item = &'a [Sample]>,
    ) -> Result<Report> {
        use Unavailable::*;
        if self.horizon_ms < 0 || self.max_gap_ms < 0 {
            return Err("negative comparison interval".into());
        }
        validate_track(reference)?;
        let mut evaluations = Vec::new();
        let mut compared = 0;
        for (prediction_index, track) in predictions.into_iter().enumerate() {
            validate_track(track)?;
            let start_ms = track[0].epoch_ms;
            let target_ms = start_ms
                .checked_add(self.horizon_ms)
                .filter(|&t| t <= 8_640_000_000_000_000)
                .ok_or("invalid comparison epoch")?;
            let pair = sample(
                track,
                target_ms,
                self.max_gap_ms,
                PredictionWindow,
                PredictionGap,
            )
            .and_then(|p| {
                sample(
                    reference,
                    target_ms,
                    self.max_gap_ms,
                    ReferenceWindow,
                    ReferenceGap,
                )
                .map(|r| (p, r))
            });
            let difference = match pair {
                Ok((p, r)) => {
                    compared += 1;
                    Ok(difference(p, r)?)
                }
                Err(e) => Err(e),
            };
            evaluations.push(Evaluation {
                prediction_index,
                start_ms,
                target_ms,
                difference,
            })
        }
        evaluations.sort_by_key(|x| x.start_ms);
        let rtn = (compared > 0).then(|| from_fn(|i| summarize(&evaluations, i)));
        Ok(Report {
            evaluations,
            compared,
            rtn,
        })
    }
}
#[cfg(test)]
mod tests;
