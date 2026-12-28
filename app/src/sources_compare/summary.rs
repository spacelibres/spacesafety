use super::*;
#[derive(Default)]
pub(super) struct Summary {
    pub(super) arcs: Option<arcs::Summary>,
    n: usize,
    counts: [usize; 5],
    large: usize,
    distance: Vec<f64>,
    drift: Vec<f64>,
    details: Vec<Value>,
    worst: Vec<(f64, Value)>,
    gap: Vec<(f64, Value)>,
    suspects: Vec<(f64, Value)>,
    states: BTreeMap<String, BTreeMap<&'static str, usize>>,
    verbose: bool,
}
fn top(list: &mut Vec<(f64, Value)>, value: Option<f64>, item: &Value, n: usize) {
    if let Some(v) = value {
        let i = list.partition_point(|(k, _)| *k >= v);
        if i < n {
            list.insert(i, (v, item.clone()));
            list.truncate(n)
        }
    }
}
fn quantile(v: &[f64], q: usize) -> Option<f64> {
    v.get(v.len() * q / 100).copied()
}
impl Summary {
    pub fn new(verbose: bool) -> Self {
        Self {
            verbose,
            ..Default::default()
        }
    }
    pub fn add(&mut self, c: Comparison, skip: Option<&'static str>) {
        self.n += 1;
        self.counts[match c.verdict {
            Verdict::Agree => 0,
            Verdict::Stale => 1,
            Verdict::Suspect => 2,
            Verdict::SingleSource => 3,
            Verdict::Unpropagatable => 4,
        }] += 1;
        self.large += usize::from(c.exceeds_five_km == Some(true));
        for e in &c.entries {
            *self
                .states
                .entry(e.source_id.clone())
                .or_default()
                .entry(e.status)
                .or_default() += 1
        }
        if let Some(reason) = skip {
            *self
                .states
                .entry("object".into())
                .or_default()
                .entry(reason)
                .or_default() += 1
        }
        if self.verbose && self.details.len() < 20 {
            self.details.push(json!({"comparison":c,"skip":skip}));
        }
        let limit = if self.verbose { 50 } else { 15 };
        let brief = json!({"norad_id":c.norad_id,"reference_source":c.reference_source,"worst_delta_km":c.worst_delta_km,"worst_phase_minutes":c.worst_phase_minutes,"worst_drift_km_per_day":c.worst_drift_km_per_day,"verdict":c.verdict,"suspect_cause":c.suspect_cause});
        top(&mut self.worst, c.worst_drift_km_per_day, &brief, limit);
        top(&mut self.gap, c.worst_delta_km, &brief, limit);
        if c.verdict == Verdict::Suspect {
            top(&mut self.suspects, c.worst_delta_km, &brief, limit);
        }
        self.distance.extend(c.worst_delta_km);
        self.drift.extend(c.worst_drift_km_per_day);
    }
    pub fn finish(mut self, shared: usize) -> Value {
        self.distance.sort_unstable_by(f64::total_cmp);
        self.drift.sort_unstable_by(f64::total_cmp);
        let extract =
            |v: Vec<(f64, Value)>| v.into_iter().map(|(_, item)| item).collect::<Vec<_>>();
        json!({"shared":shared,"compared":self.n,"with_positions":self.distance.len(),"frame":"EME2000",
            "agree":self.counts[0],"stale":self.counts[1],"suspect":self.counts[2],"single_source":self.counts[3],"unpropagatable":self.counts[4],
            "exceeds_five_km":self.large,"source_status":self.states,
            "median_km":quantile(&self.distance,50),"p95_km":quantile(&self.distance,95),
            "median_drift_km_per_day":quantile(&self.drift,50),"p95_drift_km_per_day":quantile(&self.drift,95),
            "worst":extract(self.worst),"suspects":extract(self.suspects),"largest_separations":extract(self.gap),"details":self.details})
    }
}
