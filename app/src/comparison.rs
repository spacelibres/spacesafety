//! Read-only NORAD merge. Keep only the current object's projections and counters.
mod fields;
mod sources;
use crate::{Result, diagnostics};
use fields::*;
use rusqlite::{Connection, Row};
use serde_json::{Value, json};
use sources::*;
use spacesafety::catalogue::{Heights, LeoStatus, SatcatEntry};

pub fn run(args: &[String]) -> Result<Value> {
    let leo = match args {
        [] => false,
        [flag] if flag == "--leo" => true,
        [flag] if flag == "--union" => return crate::catalogue_object::coverage::compare(false),
        [a, b] if (a == "--leo" && b == "--union") || (a == "--union" && b == "--leo") => {
            return crate::catalogue_object::coverage::compare(true);
        }
        _ => return Err("expected catalogue-compare [--union] [--leo]".into()),
    };
    let mut db = diagnostics::open(&diagnostics::Settings::load()?.database())?;
    compare(&mut db, leo)
}

#[derive(Default)]
struct Projection {
    rows: usize,
    placeholder: bool,
    leo: bool,
    values: [Cell; N],
}
impl Projection {
    fn read(&mut self, row: &Row<'_>, source: usize) -> Result<()> {
        self.rows += 1;
        if self.rows > 1 {
            return Ok(());
        }
        for (i, (_, rule)) in FIELDS.iter().enumerate() {
            if SOURCES[source].supports(i) {
                self.values[i] = rule.parse(i, row.get_ref(i + 2)?);
            }
        }
        self.placeholder = source == PHYSICS
            && self.values[MASS].numeric() == Some(5.)
            && self.values[HBR].numeric() == Some(5.);
        if source == SATCAT {
            let heights = self.values[PERIGEE]
                .numeric()
                .zip(self.values[APOGEE].numeric())
                .map(|(perigee_km, apogee_km)| Heights {
                    perigee_km,
                    apogee_km,
                });
            let public = SatcatEntry {
                heights,
                center: row.get_ref(N + 2)?.as_str_or_null()?.unwrap_or(""),
                orbit_type: row.get_ref(N + 3)?.as_str_or_null()?.unwrap_or(""),
                decay_date: if self.values[DECAY] == Cell::Missing {
                    ""
                } else {
                    "reported"
                },
                ..Default::default()
            };
            self.leo = public.leo_status() == LeoStatus::Included;
        }
        Ok(())
    }
}
#[derive(Default, Clone, Copy)]
struct Coverage {
    valid: usize,
    invalid: usize,
    ambiguous: usize,
    placeholder: usize,
}
#[derive(Default, Clone, Copy)]
struct Agreement {
    common: usize,
    same: usize,
}
#[derive(Default)]
struct FieldStats {
    by_source: [Coverage; S],
    pairs: [[Agreement; S]; S],
}
fn ratio(a: usize, b: usize) -> Option<f64> {
    (b > 0).then(|| a as f64 / b as f64)
}
impl FieldStats {
    fn add(&mut self, field: usize, rule: Rule, group: &[Projection; S]) {
        for (i, p) in group.iter().enumerate() {
            if p.rows != 1 || p.placeholder {
                self.by_source[i].ambiguous += usize::from(p.rows > 1);
                self.by_source[i].placeholder += usize::from(p.rows == 1 && p.placeholder);
                continue;
            }
            let value = &p.values[field];
            if !value.usable() {
                self.by_source[i].invalid += usize::from(*value == Cell::Invalid);
                continue;
            }
            self.by_source[i].valid += 1;
            for (j, q) in group.iter().enumerate().skip(i + 1) {
                if q.rows != 1 || q.placeholder || !q.values[field].usable() {
                    continue;
                }
                let pair = &mut self.pairs[i][j];
                pair.common += 1;
                pair.same += usize::from(rule.agrees(value, &q.values[field]));
            }
        }
    }
    fn report(&self, field: usize, scope: usize, available: &[bool; S]) -> Value {
        let mut coverage = json!({});
        let mut pairs = Vec::new();
        let mut best = Vec::new();
        let mut highest = 0;
        for (i, source) in SOURCES.iter().enumerate() {
            if !available[i] || !source.supports(field) {
                continue;
            }
            let Coverage {
                valid,
                invalid,
                ambiguous,
                placeholder,
            } = self.by_source[i];
            coverage[source.table] = json!({"valid":valid,"invalid":invalid,"ambiguous":ambiguous,"placeholder":placeholder,
                "missing":scope-valid-invalid-ambiguous-placeholder,"fraction":ratio(valid,scope)});
            if valid > highest {
                highest = valid;
                best.clear()
            }
            if valid == highest && valid > 0 {
                best.push(source.table)
            }
            for (j, other) in SOURCES.iter().enumerate().skip(i + 1) {
                if !available[j] || !other.supports(field) {
                    continue;
                }
                let Agreement { common, same } = self.pairs[i][j];
                pairs.push(
                    json!({"left":source.table,"right":other.table,"common":common,"same":same,
                    "fraction":ratio(same,common),"review":common>=100&&same*100<common*95}),
                );
            }
        }
        json!({"rule":FIELDS[field].1.describe(),"coverage":coverage,"highest_coverage":best,"pairs":pairs})
    }
}
#[derive(Default)]
struct Report {
    available: [bool; S],
    unique: [usize; S],
    ambiguous: [usize; S],
    placeholders: usize,
    universe: usize,
    selected: usize,
    fields: [FieldStats; N],
}
impl Report {
    fn add(&mut self, group: &[Projection; S], leo: bool) {
        self.universe += 1;
        for (i, p) in group.iter().enumerate() {
            self.ambiguous[i] += usize::from(p.rows > 1);
            self.unique[i] += usize::from(p.rows == 1);
        }
        let selected = if leo {
            group[SATCAT].rows == 1
                && group[SATCAT].leo
                && group[TRACK].rows <= 1
                && group[TRACK].values[DECAY] == Cell::Missing
        } else {
            // Compatibility priority. DISCOS supplies a prediction, not a confirmed reentry.
            [TRACK, BOOK, SATCAT, DISCOS]
                .into_iter()
                .find(|&i| group[i].rows == 1)
                .is_none_or(|i| !group[i].values[DECAY].usable())
        };
        if !selected {
            return;
        }
        self.selected += 1;
        self.placeholders += usize::from(group[PHYSICS].rows == 1 && group[PHYSICS].placeholder);
        for (i, (_, rule)) in FIELDS.iter().enumerate() {
            self.fields[i].add(i, *rule, group)
        }
    }
    fn finish(self, leo: bool) -> Value {
        let mut sources = json!({});
        for (i, s) in SOURCES.iter().enumerate() {
            sources[s.table] = if self.available[i] {
                json!({"unique":self.unique[i],"ambiguous":self.ambiguous[i],"fraction":ratio(self.unique[i],self.universe)})
            } else {
                Value::Null
            };
        }
        let mut fields = json!({});
        for (i, (key, _)) in FIELDS.iter().enumerate() {
            fields[*key] = self.fields[i].report(i, self.selected, &self.available);
        }
        json!({"scope":if leo{"leo"}else{"legacy_no_decay_date"},"universe":self.universe,"selected":self.selected,
            "excluded_physics_placeholders":self.placeholders,"sources":sources,"fields":fields})
    }
}
fn compare(db: &mut Connection, leo: bool) -> Result<Value> {
    let tx = db.transaction()?;
    let mut report = Report::default();
    let sql = query(&tx, &mut report.available)?;
    if leo && !report.available[SATCAT] {
        return Err("LEO comparison requires ct_satcat".into());
    }
    {
        let mut stmt = tx.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        let mut current = None;
        let mut group: [Projection; S] = Default::default();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if current.is_some_and(|last| last != id) {
                report.add(&group, leo);
                group = Default::default();
            }
            current = Some(id);
            let source = row.get::<_, u8>(1)? as usize;
            group[source].read(row, source)?;
        }
        if current.is_some() {
            report.add(&group, leo)
        }
    }
    tx.commit()?;
    Ok(report.finish(leo))
}
#[cfg(test)]
mod tests;
