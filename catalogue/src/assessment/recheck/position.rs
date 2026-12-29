//! Same-object prediction differences, independent of encounter lists.
use super::*;

#[derive(Debug, Serialize)]
pub struct OrbitGroup {
    pub sources: Vec<&'static str>,
    pub epoch: Time,
}

#[derive(Debug, Serialize)]
pub struct PositionDifference {
    /// Zero-based indices into OrbitComparison::groups.
    pub groups: [usize; 2],
    pub separation_km: f64,
}

#[derive(Debug, Serialize)]
pub struct OrbitComparison {
    pub norad: u32,
    pub as_of: Time,
    pub frame: &'static str,
    pub groups: Vec<OrbitGroup>,
    pub differences: Vec<PositionDifference>,
    pub max_separation_km: Option<f64>,
    pub gaps: BTreeMap<&'static str, InputGap>,
}

impl OrbitComparison {
    /// Compare distinct, identified inputs at a common instant. Call inside
    /// a read transaction. No reference orbit or independent truth is assumed.
    pub fn read(db: &Connection, at_ms: i64, norad: u32) -> crate::Result<Self> {
        if !(1..=999999999).contains(&norad) {
            return Err("invalid NORAD".into());
        }
        let at = super::super::assessment_time(at_ms)?;
        let fits = collect_fits(db, at, Some(&BTreeSet::from([norad])))?;
        let fit = fits.get(&norad).map(|(t, fit, _)| {
            fit.map_err(|reason| InputGap {
                norad_id: norad,
                reason,
                epoch: Some(*t),
            })
        });
        Ok(Self::compare(
            at,
            norad,
            &mut source_queries(db, true)?,
            fit,
        ))
    }

    fn compare(
        at: Time,
        norad: u32,
        queries: &mut [SourceQuery<'_>],
        fit: Option<Result<MeanElements, InputGap>>,
    ) -> Self {
        let mut gaps = BTreeMap::new();
        let mut unique: Vec<(MeanElements, Vec<&'static str>)> = Vec::new();
        let mut add = |name: &'static str, input: Result<MeanElements, InputGap>| match input {
            Ok(e) => {
                if let Some((_, names)) = unique.iter_mut().find(|(prior, _)| *prior == e) {
                    names.push(name);
                } else {
                    unique.push((e, vec![name]));
                }
            }
            Err(gap) => {
                gaps.insert(name, gap);
            }
        };
        let missing = || InputGap {
            norad_id: norad,
            reason: Gap::Missing,
            epoch: None,
        };
        for query in queries {
            add(
                query.0,
                query
                    .1
                    .as_mut()
                    .map_or_else(|| Err(missing()), |s| elements(s, norad, at, at)),
            );
        }
        add("SupGP", fit.unwrap_or_else(|| Err(missing())));
        let mut groups = Vec::new();
        let mut positions: Vec<[f64; 3]> = Vec::new();
        let mut differences = Vec::new();
        for (e, sources) in unique {
            let point = Orbit::from_gp(&e)
                .ok()
                .and_then(|o| o.at_utc(at, Frame::Teme).ok())
                .map(|v| v.position_km)
                .filter(|p| p.iter().all(|x| x.is_finite()));
            let Some(p) = point else {
                for name in sources {
                    gaps.insert(
                        name,
                        InputGap {
                            norad_id: norad,
                            reason: Gap::Invalid,
                            epoch: Some(e.epoch),
                        },
                    );
                }
                continue;
            };
            for (i, q) in positions.iter().enumerate() {
                let separation_km = (p[0] - q[0]).hypot(p[1] - q[1]).hypot(p[2] - q[2]);
                if separation_km.is_finite() {
                    differences.push(PositionDifference {
                        groups: [i, groups.len()],
                        separation_km,
                    });
                }
            }
            positions.push(p);
            groups.push(OrbitGroup {
                sources,
                epoch: e.epoch,
            });
        }
        let max_separation_km = differences.iter().map(|v| v.separation_km).reduce(f64::max);
        Self {
            norad,
            as_of: at,
            frame: "TEME",
            groups,
            differences,
            max_separation_km,
            gaps,
        }
    }
}

/// Largest difference between two predictions for one object, not a miss distance.
#[derive(Debug, Serialize)]
pub struct PositionPeak {
    pub norad: u32,
    pub separation_km: f64,
    pub sources: [Vec<&'static str>; 2],
    pub epochs: [Time; 2],
}

/// One common TEME instant across all distinct participants, including counterparties.
#[derive(Debug, Serialize)]
pub struct ParticipantPositions {
    pub as_of: Time,
    pub frame: &'static str,
    pub compared: usize,
    pub one_fit: usize,
    pub unavailable: usize,
    /// Up to ten largest separations, ties ordered by ascending NORAD.
    pub largest: Vec<PositionPeak>,
    #[serde(skip)]
    compared_ids: Vec<u32>,
    #[serde(skip)]
    one_fit_ids: Vec<u32>,
    #[serde(skip)]
    unavailable_ids: Vec<u32>,
}
impl ParticipantPositions {
    pub fn compared_ids(&self) -> &[u32] {
        &self.compared_ids
    }
    pub fn one_fit_ids(&self) -> &[u32] {
        &self.one_fit_ids
    }
    pub fn unavailable_ids(&self) -> &[u32] {
        &self.unavailable_ids
    }

    pub(in crate::assessment) fn collect(
        db: &Connection,
        at: Time,
        ids: Vec<u32>,
        supplemental: Option<&BTreeMap<u32, MeanElements>>,
    ) -> rusqlite::Result<Self> {
        let mut queries = source_queries(db, true)?;
        let mut largest = Vec::<PositionPeak>::with_capacity(11);
        let (mut compared_ids, mut one_fit_ids, mut unavailable_ids) = (vec![], vec![], vec![]);
        for norad in ids {
            let fit = supplemental
                .and_then(|fits| fits.get(&norad))
                .copied()
                .map(Ok);
            let r = OrbitComparison::compare(at, norad, &mut queries, fit);
            let Some(pair) = r
                .differences
                .iter()
                .max_by(|a, b| a.separation_km.total_cmp(&b.separation_km))
            else {
                if r.groups.len() == 1 {
                    one_fit_ids.push(norad);
                } else {
                    unavailable_ids.push(norad);
                }
                continue;
            };
            compared_ids.push(norad);
            let k = largest.partition_point(|p| p.separation_km >= pair.separation_km);
            if k < 10 {
                largest.insert(
                    k,
                    PositionPeak {
                        norad,
                        separation_km: pair.separation_km,
                        sources: pair.groups.map(|i| r.groups[i].sources.clone()),
                        epochs: pair.groups.map(|i| r.groups[i].epoch),
                    },
                );
                largest.truncate(10);
            }
        }
        Ok(Self {
            as_of: at,
            frame: "TEME",
            compared: compared_ids.len(),
            one_fit: one_fit_ids.len(),
            unavailable: unavailable_ids.len(),
            largest,
            compared_ids,
            one_fit_ids,
            unavailable_ids,
        })
    }
}
