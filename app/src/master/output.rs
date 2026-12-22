use super::{
    identity::{COLUMNS, Identity},
    inputs::{CT, ESA, SAT, View},
    orbits::Elements,
    *,
};
use rusqlite::{Statement, params_from_iter, types::Value as Cell};
use spacesafety::catalogue::{MasterClass, OrbitSummary};

pub(super) fn prepare(db: &Connection) -> Result<()> {
    db.execute_batch(include_str!("schema.sql"))?;
    for (key, kind) in [
        ("country", "TEXT"),
        ("launch_site", "TEXT"),
        ("catalog_period_min", "REAL"),
        ("catalog_inclination_deg", "REAL"),
        ("catalog_apogee_km", "REAL"),
        ("catalog_perigee_km", "REAL"),
        ("rcs_size", "TEXT"),
        ("current", "INTEGER"),
    ] {
        if !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('master_object') WHERE name=?1)",
            [key],
            |r| r.get::<_, bool>(0),
        )? {
            db.execute_batch(&format!(
                "ALTER TABLE master_object ADD COLUMN {key} {kind}"
            ))?;
        }
    }
    db.execute_batch("DELETE FROM derived_state;DELETE FROM master_conflict;DELETE FROM object_field_claim;DELETE FROM master_element_set;DELETE FROM master_object")?;
    Ok(())
}

struct Tables<'a> {
    object: Statement<'a>,
    element: Statement<'a>,
    claim: Statement<'a>,
    derived: Statement<'a>,
    conflict: Statement<'a>,
}
impl<'a> Tables<'a> {
    fn new(db: &'a Connection) -> Result<Self> {
        let args = "?,".repeat(COLUMNS.split(',').count());
        Ok(Self{
            object:db.prepare(&format!("INSERT INTO master_object({COLUMNS},merged_at) VALUES({args}?)"))?,
            element:db.prepare("INSERT INTO master_element_set(norad_id,source_id,trajectory_id,epoch,arc_hours,sigma_km,alternatives,selected_at) VALUES(?,?,?,?,?,NULL,?,?)")?,
            claim:db.prepare("INSERT INTO object_field_claim(norad_id,field,source_id,value_num,value_text,unit,source_field,observed_at) VALUES(?,?,?,?,?,?,?,?)")?,
            derived:db.prepare("INSERT INTO derived_state(norad_id,kind,source_id,field,value_num,unit,method,input_hash,computed_at) VALUES(?,?,?,?,?,?,?,?,?)")?,
            conflict:db.prepare("INSERT INTO master_conflict(id,norad_id,field,claims_json,chosen_value,resolution,reason,detected_at) VALUES(?,?,?,?,?,'undecidable',?,?)")?,
        })
    }
}

#[derive(Default)]
struct Totals {
    objects: u64,
    claims: u64,
    derived: u64,
    mass: u64,
    area: u64,
    hbr: u64,
    payloads: u64,
    summaries: u64,
    snapshots: BTreeMap<&'static str, u64>,
    elements: BTreeMap<&'static str, u64>,
    classes: BTreeMap<&'static str, u64>,
    conflicts: BTreeMap<&'static str, u64>,
    kinds: BTreeMap<&'static str, BTreeMap<&'static str, u64>>,
}

pub(super) struct Writer<'a> {
    db: &'a Connection,
    tables: Option<Tables<'a>>,
    at: String,
    now: i64,
    total: Totals,
}
impl<'a> Writer<'a> {
    pub fn new(db: &'a Connection, write: bool, now: i64) -> Result<Self> {
        Ok(Self {
            db,
            tables: write.then(|| Tables::new(db)).transpose()?,
            at: store::utc(db, now)?,
            now,
            total: Totals::default(),
        })
    }
    pub fn merge(
        &mut self,
        v: &View,
        e: Option<&Elements>,
        holding: usize,
        skip: bool,
    ) -> Result<()> {
        let obj = Identity::new(v, e.is_some())?;
        let t = &mut self.total;
        t.objects += 1;
        t.claims += v.claims.len() as u64;
        *t.classes.entry(obj.class.label()).or_default() += 1;
        t.payloads += u64::from(obj.class == MasterClass::Payload);
        let mass = obj.values.contains_key("mass_kg");
        let area = obj.values.contains_key("cross_section_avg_m2");
        t.mass += u64::from(mass);
        t.area += u64::from(area);
        t.hbr += u64::from(obj.values.contains_key("hard_body_radius_m"));
        if let Some(e) = e {
            *t.elements.entry(e.source).or_default() += 1;
        }
        if let Some(sql) = &mut self.tables {
            let at = Cell::Text(self.at.clone());
            sql.object.execute(params_from_iter(
                COLUMNS
                    .split(',')
                    .map(|k| obj.values.get(k).unwrap_or(&Cell::Null))
                    .chain([&at]),
            ))?;
            for c in &v.claims {
                let (num, text) = match &c.value {
                    Cell::Real(n) => (Some(*n), None),
                    Cell::Text(s) => (None, Some(s)),
                    _ => return Err("unsupported claim".into()),
                };
                sql.claim.execute(params![
                    v.id, c.field, c.source, num, text, c.unit, c.raw, self.at
                ])?;
            }
            if let Some(e) = e {
                sql.element.execute(params![
                    v.id,
                    e.source,
                    e.id,
                    e.epoch,
                    e.hours,
                    e.alternatives,
                    self.at
                ])?;
            }
        }
        self.conflicts(v, e, &obj)?;
        let physical = |key| match obj.values.get(key) {
            Some(Cell::Real(x)) => Some(*x),
            _ => None,
        };
        let agreement = fingerprint(&json!([
            v.id,
            holding,
            physical("mass_kg"),
            physical("cross_section_avg_m2")
        ]))?;
        let orbit = e
            .map(|x| {
                fingerprint(&json!([
                    v.id,
                    x.source,
                    x.id,
                    x.epoch,
                    x.hours,
                    x.inclination,
                    x.eccentricity,
                    x.motion
                ]))
            })
            .transpose()?;
        let mut add = |kind: &'static str,
                       source: Option<&str>,
                       field: &'static str,
                       value: f64,
                       unit: Option<&str>,
                       method: &str|
         -> Result<()> {
            if !value.is_finite() {
                return Err("invalid derived value".into());
            }
            if let Some(sql) = &mut self.tables {
                sql.derived.execute(params![
                    v.id,
                    kind,
                    source,
                    field,
                    value,
                    unit,
                    method,
                    match field {
                        "epoch_age_hours" => fingerprint(&json!([orbit, self.now]))?,
                        _ if kind == "source-agreement" => agreement.clone(),
                        _ => orbit.clone().ok_or("missing orbital inputs")?,
                    },
                    self.at
                ])?;
            }
            self.total.derived += 1;
            *self
                .total
                .kinds
                .entry(kind)
                .or_default()
                .entry(field)
                .or_default() += 1;
            Ok(())
        };
        add(
            "source-agreement",
            None,
            "sources_holding",
            holding as f64,
            Some("count"),
            "count-distinct-source",
        )?;
        add(
            "source-agreement",
            None,
            "has_mass",
            f64::from(mass),
            Some("bool"),
            "mass-not-null",
        )?;
        add(
            "source-agreement",
            None,
            "has_cross_section",
            f64::from(area),
            Some("bool"),
            "area-not-null",
        )?;
        if let Some(e) = e {
            add(
                "coverage",
                None,
                "epoch_age_hours",
                (self.now - e.ms) as f64 / 3_600_000.,
                Some("h"),
                "now-minus-epoch",
            )?;
            add(
                "coverage",
                None,
                "arc_hours",
                e.hours,
                Some("h"),
                "end-minus-start",
            )?;
            if skip {
                return Ok(());
            }
            let source = Some(e.source);
            if let Some(i) = e.inclination {
                add(
                    "orbit-summary",
                    source,
                    "inclination_deg",
                    i,
                    Some("deg"),
                    "element-set@epoch",
                )?;
            }
            if let Some(n) = e.eccentricity {
                add(
                    "orbit-summary",
                    source,
                    "eccentricity",
                    n,
                    None,
                    "element-set@epoch",
                )?;
            }
            if let Some(s) = e.motion.and_then(OrbitSummary::from_rev_per_day) {
                for (field, n, unit) in [
                    ("period_min", s.period_min, "min"),
                    ("semi_major_axis_km", s.semi_major_axis_km, "km"),
                    ("altitude_km", s.altitude_km, "km"),
                ] {
                    add(
                        "orbit-summary",
                        source,
                        field,
                        n,
                        Some(unit),
                        "kepler-from-mean-motion",
                    )?;
                }
                self.total.summaries += 1;
            }
        }
        Ok(())
    }

    fn conflicts(&mut self, v: &View, e: Option<&Elements>, obj: &Identity) -> Result<()> {
        let mut add = |field: &'static str,
                       claims: Value,
                       chosen: Option<&str>,
                       reason: String|
         -> Result<()> {
            *self.total.conflicts.entry(field).or_default() += 1;
            if let Some(sql) = &mut self.tables {
                sql.conflict.execute(params![
                    store::uuid(self.db)?,
                    v.id,
                    field,
                    claims.to_string(),
                    chosen,
                    reason,
                    self.at
                ])?;
            }
            Ok(())
        };
        if let Some(source) = obj.origin.get("decay_date")
            && let Some(actual) = v.text(source, "decay_date")
            && let Some(predicted) = v.text(ESA, "decay_date_predicted")
            && let (Some(a), Some(b)) = (date(actual), date(predicted))
        {
            let days = a.abs_diff(b) as f64 / 86_400_000.;
            if days > 7. {
                let key = if *source == SAT { "satcat" } else { source };
                add(
                    "decay-date",
                    json!({(key):actual,"discosPredicted":predicted}),
                    Some(actual),
                    format!("编目衰减日期与 DISCOS 预测相差 {days:.0} 天，超过 7 天，需核查"),
                )?;
            }
        }
        if let Some(i) = e.and_then(|e| e.inclination)
            && let Some((key, n)) = [SAT, CT].iter().find_map(|src| {
                v.number(src, "inclination_deg")
                    .map(|n| (if *src == SAT { "satcat" } else { CT }, n))
            })
        {
            let d = (i - n).abs();
            if d > 0.5 {
                let round = |n: f64| (n * 1e4).round() / 1e4;
                add(
                    "inclination",
                    json!({(key):round(n),"elementSet":round(i)}),
                    None,
                    format!("倾角差 {d:.3}° 超过 0.5°，需人工核查"),
                )?;
            }
        }
        Ok(())
    }
    pub fn finish(self) -> Result<Value> {
        let t = self.total;
        if t.objects == 0 {
            return Err("empty catalogue input; master unchanged".into());
        }
        let groups = t
            .conflicts
            .iter()
            .map(|(field, count)| json!({"field":field,"rows":count,"resolution":"undecidable"}))
            .collect::<Vec<_>>();
        let kinds=t.kinds.iter().map(|(kind,fields)|json!({"kind":kind,"rows":fields.values().sum::<u64>(),"fields":fields.len()})).collect::<Vec<_>>();
        Ok(
            json!({"status":if self.tables.is_some(){"applied"}else{"preview"},"objects":t.objects,"classes":t.classes,"payloads":t.payloads,
            "with_mass":t.mass,"with_area":t.area,"with_hard_body_radius":t.hbr,"claims":t.claims,"elements":t.elements.values().sum::<u64>(),
            "by_source":t.elements,"derived":t.derived,"derived_kinds":kinds,"with_orbit_summary":t.summaries,"gp_summaries":t.snapshots,
            "conflicts":t.conflicts.values().sum::<u64>(),"conflict_groups":groups}),
        )
    }
}
fn date(s: &str) -> Option<i64> {
    if s.len() == 10 {
        utc::timestamp(&format!("{s}T00:00:00Z"))
    } else {
        utc::timestamp(s)
    }
    .ok()
    .map(|t| t.1)
}

impl Writer<'_> {
    pub fn snapshot(&mut self, id: i64, s: &orbits::Snapshot) -> Result<()> {
        let kind = "gp-summary";
        let hash = fingerprint(&json!([
            id,
            s.source,
            s.epoch.to_rfc3339(),
            s.inclination,
            s.eccentricity,
            s.motion
        ]))?;
        for (field, n, unit, method) in [
            (
                "epoch_ms",
                s.epoch.timestamp_millis() as f64,
                Some("ms"),
                "utc-unix-ms",
            ),
            (
                "inclination_deg",
                s.inclination,
                Some("deg"),
                "element-set@epoch",
            ),
            ("eccentricity", s.eccentricity, None, "element-set@epoch"),
            (
                "period_min",
                s.summary.period_min,
                Some("min"),
                "kepler-from-mean-motion",
            ),
            (
                "semi_major_axis_km",
                s.summary.semi_major_axis_km,
                Some("km"),
                "kepler-from-mean-motion",
            ),
            (
                "altitude_km",
                s.summary.altitude_km,
                Some("km"),
                "kepler-from-mean-motion",
            ),
        ] {
            if let Some(sql) = &mut self.tables {
                sql.derived.execute(params![
                    id, kind, s.source, field, n, unit, method, hash, self.at
                ])?;
            }
            self.total.derived += 1;
            *self
                .total
                .kinds
                .entry(kind)
                .or_default()
                .entry(field)
                .or_default() += 1;
        }
        *self.total.snapshots.entry(s.source).or_default() += 1;
        Ok(())
    }
}

fn fingerprint(inputs: &Value) -> Result<String> {
    use sha2::{Digest, Sha256};
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(inputs)?)))
}
