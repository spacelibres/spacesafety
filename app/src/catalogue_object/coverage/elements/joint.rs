//! Compare only identity-checked GP sets without changing provider selection.
use super::*;
use spacesafety_gp::{Error, JointComparison};

type Outcome = std::result::Result<JointComparison, &'static str>;
pub(super) fn compare(r: &Report, class: Option<LeoStatus>) -> Outcome {
    if class == Some(LeoStatus::DecayReported) || r.reason == "decay_reported" {
        return Err("decay_reported");
    }
    let (Some(a), Some(b)) = (&r.track.elements, &r.spacebook.elements) else {
        return Err("no_eligible_pair");
    };
    a.compare_joint(b).map_err(|e| match e {
        Error::Time => "outside_time_domain",
        Error::Decayed => "decayed_at_epoch",
        Error::Propagation => "propagation_error",
        Error::Elements => "invalid_elements",
    })
}
#[derive(Default)]
pub(super) struct Summary {
    omitted: BTreeMap<&'static str, u64>,
    bands: BTreeMap<&'static str, Distances>,
    values: Vec<f64>,
}
impl Summary {
    pub(super) fn add(&mut self, result: Outcome) {
        match result {
            Ok(x) => {
                self.values.push(x.separation_m);
                let band = match x.epoch_offset_ns.unsigned_abs() {
                    0 => "same_epoch",
                    1..21_600_000_000_000 => "under_6h",
                    21_600_000_000_000..86_400_000_000_000 => "6h_to_under_24h",
                    _ => "24h_to_7d",
                };
                self.bands
                    .entry(band)
                    .or_default()
                    .add(Some(x.separation_m));
            }
            Err(e) => *self.omitted.entry(e).or_default() += 1,
        }
    }
    pub(super) fn finish(mut self) -> Value {
        self.values.sort_unstable_by(f64::total_cmp);
        let n = self.values.len();
        let quantile = |pct: usize| {
            if n == 0 {
                None
            } else {
                Some(self.values[(n * pct).div_ceil(100) - 1])
            }
        };
        json!({"model":"SGP4","frame":"EME2000","providers":["space-track","spacebook"],
            "compared":n,"omitted":self.omitted,"epoch_gap":self.bands,"p50_m":quantile(50),"p95_m":quantile(95)})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comparison_domains() -> Result<()> {
        let db = super::super::tests::sample()?;
        let first = audit(&db, true, true)?;
        assert_eq!(first["all"]["joint"]["compared"], 1);
        assert_eq!(first["leo"]["joint"]["p95_m"], 0.);
        assert_eq!(
            first["leo"]["joint"]["epoch_gap"]["same_epoch"]["samples"],
            1
        );
        for (sql, key) in [
            (
                "UPDATE sb_omm SET epoch='2026-01-02T06:00:00.123Z'",
                "6h_to_under_24h",
            ),
            (
                "UPDATE sb_omm SET epoch='2026-01-03T00:00:00.123Z'",
                "24h_to_7d",
            ),
            (
                "UPDATE sb_omm SET epoch='2026-01-02T00:00:00.123000001Z'",
                "under_6h",
            ),
        ] {
            db.execute_batch(sql)?;
            let x = audit(&db, false, true)?;
            assert_eq!(x["leo"]["joint"]["epoch_gap"][key]["samples"], 1, "{x}");
        }
        for (sql, key) in [
            (
                "UPDATE sb_omm SET epoch='2026-01-09T00:00:00.123000001Z'",
                "outside_time_domain",
            ),
            ("UPDATE sb_omm SET intl='2010-002A'", "no_eligible_pair"),
            ("UPDATE ct_satcat SET decay='2026-01-04'", "decay_reported"),
        ] {
            db.execute_batch(sql)?;
            let x = audit(&db, false, true)?;
            let j = &x["all"]["joint"];
            assert_eq!(j["omitted"][key], 1, "{x}");
            assert_eq!(j["compared"], 0);
            assert!(j["p50_m"].is_null());
        }
        Ok(())
    }
}
