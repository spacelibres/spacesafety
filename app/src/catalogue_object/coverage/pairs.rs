use super::*;
use fusion::{Agreement, Enrichment, Object};
use serde::Serialize;

#[derive(Default, Serialize)]
pub(super) struct Pair {
    left: &'static str,
    right: &'static str,
    common: u64,
    identical: u64,
    equivalent: u64,
    same: u64,
    needs_review: u64,
    difference_counts: BTreeMap<&'static str, u64>,
    fraction: Option<f64>,
    review: bool,
}
impl Pair {
    pub(super) fn new(left: &'static str, right: &'static str) -> Self {
        Self {
            left,
            right,
            ..Default::default()
        }
    }
    pub(super) fn add(&mut self, o: &Object, views: &Enrichment<'_>, key: &str) {
        let index = |site: &str| {
            views
                .providers
                .get(site)?
                .native
                .get(key)
                .map(|v| v.candidate)
        };
        let (Some(a), Some(b)) = (index(self.left), index(self.right)) else {
            return;
        };
        let Some(value) = o.agreement(key, a, b) else {
            return;
        };
        self.common += 1;
        match value {
            Agreement::Identical => self.identical += 1,
            Agreement::Classified(d) => {
                *self.difference_counts.entry(d.code()).or_default() += 1;
                if d.needs_review() {
                    self.needs_review += 1
                } else {
                    self.equivalent += 1
                }
            }
        }
    }
    pub(super) fn finish(&mut self) {
        self.same = self.identical + self.equivalent;
        self.fraction = (self.common > 0).then(|| self.same as f64 / self.common as f64);
        self.review = self.common >= 100 && self.same * 100 < 95 * self.common;
    }
}

pub(super) fn report(db: &Connection, leo: bool) -> Result<Value> {
    if leo && !db.table_exists(None, "ct_satcat")? {
        return Err("LEO comparison requires ct_satcat".into());
    }
    let mut data = scan_objects(db, None, None, true)?;
    let universe = data["all"]["objects"].clone();
    let mut out = data[if leo { "leo" } else { "all" }].take();
    out["scope"] = json!(if leo { "union_leo" } else { "union" });
    out["universe"] = universe;
    for key in [
        "tables",
        "membership",
        "satcat_present",
        "unprojected",
        "shared_projections",
    ] {
        out[key] = data[key].take()
    }
    Ok(out)
}

#[test]
fn review_threshold() {
    for (common, identical, review) in [(99, 10, false), (100, 95, false), (100, 94, true)] {
        let mut p = Pair {
            common,
            identical,
            ..Default::default()
        };
        p.finish();
        assert_eq!(p.review, review);
    }
}
