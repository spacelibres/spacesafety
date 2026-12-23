//! Historical primary sets. Excluding a Space-Track decay date is not a LEO test.
use super::*;

fn primaries(key: &str) -> &'static [usize] {
    match key {
        "name" | "cospar_id" | "decay_date" => &[0, 1, 2],
        "object_class" => &[0, 2],
        "country" => &[0],
        "launch_site" | "launch_date" | "inclination_deg" | "period_min" | "apogee_km"
        | "perigee_km" | "rcs_size" => &[0, 1],
        "mass_kg" | "cross_section_avg_m2" | "span_m" | "diameter_m" => &[1, 2],
        "shape" => &[2],
        "hard_body_radius_m"
        | "ballistic_coefficient"
        | "manufacturer"
        | "bus"
        | "orbit_type"
        | "dry_mass_kg"
        | "length_m" => &[1],
        _ => &[],
    }
}
fn has(v: ValueRef<'_>) -> bool {
    !matches!(v, ValueRef::Null | ValueRef::Text([]))
}
#[derive(Default)]
pub(super) struct Stats {
    rows: u64,
    fields: [[u64; 3]; 26],
    names: u64,
    samples: Vec<Value>,
}
impl Stats {
    pub(super) fn add(&mut self, id: i64, v: &[[ValueRef<'_>; 5]; 26]) -> Result<()> {
        if !matches!(v[6][0], ValueRef::Null) {
            return Ok(());
        }
        self.rows += 1;
        for ((key, cell), counts) in FIELDS.into_iter().zip(v).zip(&mut self.fields) {
            let p = primaries(key);
            if p.is_empty() {
                continue;
            }
            let primary = p.iter().any(|&j| has(cell[j]));
            counts[0] += u64::from(primary);
            counts[1] += u64::from(has(cell[3]) && !primary);
            counts[2] += u64::from(has(cell[3]) && primary);
        }
        if !has(v[0][0]) && !has(v[0][1]) && has(v[0][3]) {
            self.names += 1;
            if self.samples.len() < 5 {
                self.samples
                    .push(json!({"norad_id":id,"name":sample(v[0][3])?}));
            }
        }
        Ok(())
    }
    pub(super) fn report(self) -> Value {
        let mut fields = json!({});
        let (mut useful, mut total) = (0, 0u64);
        for (key, [primary, unique, shared]) in FIELDS.into_iter().zip(self.fields) {
            if primaries(key).is_empty() {
                continue;
            }
            total += unique;
            let verdict = if unique * 1000 > self.rows {
                useful += 1;
                "above_threshold"
            } else if shared > 0 {
                "cross_check"
            } else {
                "below_threshold"
            };
            fields[key] = json!({"primary":primary,"unique":unique,"shared":shared,"verdict":verdict,
                "unique_percent":(self.rows>0).then(||100.*unique as f64/self.rows as f64)});
        }
        json!({"space_track_decay_null":self.rows,"fields":fields,"unique_total":total,"above_threshold":useful,
        "names_without_track_or_book":self.names,"name_samples":self.samples})
    }
}
