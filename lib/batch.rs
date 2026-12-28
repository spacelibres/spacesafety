//! Small in-memory all-pairs screening. No catalogue, persistence or worker required.
use crate::{Result, Sample, Screening, screen_with, windows::WindowIndex};

/// Samples in EME2000, with independent, object-specific position covariances only.
/// Omit borrowed or untrusted covariance. Radius is for this object alone.
#[derive(Clone, Copy, Debug)]
pub struct Track<'a> {
    pub id: &'a str,
    pub samples: &'a [Sample],
    pub radius_m: Option<f64>,
}

#[derive(Debug)]
pub enum Outcome {
    /// Disjoint intervals or a single shared instant.
    NoOverlap,
    /// Conservative exclusion. No closest distance was computed.
    Excluded,
    /// The full kernel ran over the common interval.
    Screened(Screening),
}
#[derive(Debug)]
pub struct Pair<'a> {
    pub primary: &'a str,
    pub secondary: &'a str,
    /// Start and end of positive-duration overlap, UTC Unix milliseconds.
    pub overlap_ms: Option<[i64; 2]>,
    pub outcome: Outcome,
}
#[derive(Debug)]
pub struct Report<'a> {
    pub pairs: Vec<Pair<'a>>,
    pub event_count: usize,
}
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Zero disables both prefilters.
    pub window_ms: i64,
    /// Reject the complete batch on overflow, without truncation.
    pub max_events: usize,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            window_ms: 120_000,
            max_events: 4096,
        }
    }
}
impl Options {
    /// Process 2–64 unique tracks, preserving caller order within every pair.
    pub fn screen<'a>(self, tracks: &[Track<'a>]) -> Result<Report<'a>> {
        self.screen_with(tracks, || Ok(()))
    }
    pub fn screen_with<'a>(
        self,
        tracks: &[Track<'a>],
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<Report<'a>> {
        if !(2..=64).contains(&tracks.len()) || !(1..=4096).contains(&self.max_events) {
            return Err("expected 2-64 tracks and event limit 1-4096".into());
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut index = Vec::with_capacity(tracks.len());
        for t in tracks {
            check()?;
            if t.id.is_empty()
                || t.id.trim() != t.id
                || t.id.len() > 128
                || t.id.chars().any(char::is_control)
                || !ids.insert(t.id)
            {
                return Err("expected unique nonblank track ids up to 128 bytes".into());
            }
            if t.radius_m.is_some_and(|r| !r.is_finite() || r <= 0.) {
                return Err("expected positive finite object radius in metres".into());
            }
            index.push(WindowIndex::new(t.samples, self.window_ms)?);
        }
        let mut pairs = Vec::with_capacity(tracks.len() * (tracks.len() - 1) / 2);
        let mut event_count = 0;
        for (i, a) in tracks.iter().enumerate() {
            for (j, b) in tracks.iter().enumerate().skip(i + 1) {
                check()?;
                let radius = a.radius_m.zip(b.radius_m).map(|(x, y)| x + y);
                if radius.is_some_and(|r| !r.is_finite()) {
                    return Err("combined radius overflow".into());
                }
                let start = a.samples[0].epoch_ms.max(b.samples[0].epoch_ms);
                let end = a
                    .samples
                    .last()
                    .unwrap()
                    .epoch_ms
                    .min(b.samples.last().unwrap().epoch_ms);
                let outcome = if start >= end {
                    Outcome::NoOverlap
                } else if index[i].excludes(&index[j]) {
                    Outcome::Excluded
                } else {
                    let result = screen_with(a.samples, b.samples, radius, &mut check)?
                        .ok_or("inconsistent overlap")?;
                    event_count += result.events.len();
                    if event_count > self.max_events {
                        return Err("batch event limit exceeded".into());
                    }
                    Outcome::Screened(result)
                };
                pairs.push(Pair {
                    primary: a.id,
                    secondary: b.id,
                    overlap_ms: (start < end).then_some([start, end]),
                    outcome,
                });
            }
        }
        check()?;
        Ok(Report { pairs, event_count })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Error, State};
    fn path(r: f64, dy: f64, offset: i64) -> [Sample; 2] {
        [0, 60000].map(|t| Sample {
            epoch_ms: t + offset,
            state: State {
                r: [r, dy * (t as f64 / 30000. - 1.), 0.],
                v: [0., dy / 30., 7.],
            },
            position_covariance_km2: Some([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]),
        })
    }
    #[test]
    fn coverage_and_pc() -> Result<()> {
        let (a, b, c, d) = (
            path(6900., 0., 0),
            path(6900.01, 100., 0),
            path(7600., 0., 0),
            path(6900., 0., 60000),
        );
        let mut tracks = [("a", &a), ("b", &b), ("c", &c), ("d", &d)].map(|(id, samples)| Track {
            id,
            samples,
            radius_m: Some(2.),
        });
        let report = Options::default().screen(&tracks)?;
        assert_eq!(report.event_count, 1);
        assert_eq!(report.pairs.len(), 6);
        assert_eq!(report.pairs[0].overlap_ms, Some([0, 60000]));
        let Outcome::Screened(s) = &report.pairs[0].outcome else {
            panic!()
        };
        let exact = crate::screen(&a, &b, Some(4.))?.unwrap();
        assert_eq!(s.events[0].approach.pc, exact.events[0].approach.pc);
        assert!(s.events[0].approach.pc.is_ok());
        for i in [1, 3] {
            assert!(matches!(report.pairs[i].outcome, Outcome::Excluded))
        }
        for i in [2, 4, 5] {
            assert!(matches!(report.pairs[i].outcome, Outcome::NoOverlap));
            assert_eq!(report.pairs[i].overlap_ms, None)
        }
        tracks[1].radius_m = None;
        let raw = Options {
            window_ms: 0,
            ..Default::default()
        }
        .screen(&tracks)?;
        assert_eq!(raw.event_count, report.event_count);
        assert!(matches!(raw.pairs[1].outcome, Outcome::Screened(_)));
        let Outcome::Screened(s) = &raw.pairs[0].outcome else {
            panic!()
        };
        assert!(s.events[0].approach.pc.is_err());
        assert_eq!(s.closest_ms, exact.closest_ms);
        Ok(())
    }
    #[test]
    fn no_partial_answers() {
        let samples = path(6900., 0., 0);
        let mut tracks = ["a", "b", "c"].map(|id| Track {
            id,
            samples: &samples,
            radius_m: None,
        });
        let opt = Options::default();
        assert!(opt.screen(&tracks[..1]).is_err());
        assert!(opt.screen(&[tracks[0]; 65]).is_err());
        assert!(
            Options {
                max_events: 1,
                ..opt
            }
            .screen(&tracks)
            .unwrap_err()
            .to_string()
            .contains("event limit exceeded")
        );
        let mut calls = 0;
        assert_eq!(
            opt.screen_with(&tracks, || {
                calls += 1;
                if calls > 5 {
                    Err(Error::Cancelled)
                } else {
                    Ok(())
                }
            })
            .unwrap_err(),
            Error::Cancelled
        );
        tracks[2].radius_m = Some(-1.);
        assert!(opt.screen(&tracks).is_err());
        tracks[2] = tracks[0];
        assert!(opt.screen(&tracks).is_err());
    }
}
