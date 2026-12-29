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
        for (name, mut q) in source_queries(db, true)? {
            add(
                name,
                q.as_mut()
                    .map_or_else(|| Err(missing()), |s| elements(s, norad, at, at)),
            );
        }
        let fits = collect_fits(db, at, Some(&BTreeSet::from([norad])))?;
        add(
            "SupGP",
            match fits.get(&norad) {
                Some((t, fit, _)) => fit.map_err(|reason| InputGap {
                    norad_id: norad,
                    reason,
                    epoch: Some(*t),
                }),
                None => Err(missing()),
            },
        );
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
        Ok(Self {
            norad,
            as_of: at,
            frame: "TEME",
            groups,
            differences,
            max_separation_km,
            gaps,
        })
    }
}
