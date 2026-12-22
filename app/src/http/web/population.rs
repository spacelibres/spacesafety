//! One pass over public snapshots or over the intersection of two authorized
//! sorted cursors. No attachment, file writes or per-object queries.
use super::*;
use spacesafety::catalogue::{Evidence, Heights, ObjectClass};
use std::fmt::Write;
mod render;
#[cfg(test)]
mod tests;

const DIMS: [(&str, &str); 7] = [
    ("regime", "cat.orbit"),
    ("objectClass", "obj.class"),
    ("constellation", "pop.family"),
    ("country", "launch.country"),
    ("launchYear", "pop.year"),
    ("classDetail", "pop.detail"),
    ("purpose", "pop.purpose"),
];
const LIMIT: usize = 50;
const NA: &str = "UNKNOWN";
#[derive(Default, Clone, Copy)]
pub(super) struct Selection<'a> {
    values: [&'a str; 7],
    orbit: bool,
}
impl<'a> Selection<'a> {
    pub(super) fn parse(path: &str, args: &'a Words) -> Api<Self> {
        if !matches!(path, "/statistics" | "/browse") {
            return Ok(Self::default());
        }
        let values = DIMS.map(|(key, _)| args.get(key).map_or("", |s| s.trim()));
        if values
            .iter()
            .any(|v| v.len() > 256 || v.chars().any(char::is_control))
            || !matches!(
                values[0],
                "" | "LEO" | "MEO" | "GEO" | "HEO" | "GTO" | "UNKNOWN"
            )
            || !matches!(
                values[1],
                "" | "PAYLOAD" | "DEBRIS" | "ROCKET BODY" | "UNKNOWN"
            )
            || !matches!(values[4], "" | "UNKNOWN") && year(values[4]) != values[4]
        {
            return Err(Failure::bad("invalid catalogue filter"));
        }
        let orbit = match args.get("orbits").map(String::as_str) {
            None | Some("0") => false,
            Some("1") => true,
            _ => return Err(Failure::bad("invalid orbit filter")),
        };
        Ok(Self { values, orbit })
    }
    pub(super) fn hidden(self) -> String {
        let mut out = String::new();
        for ((k, _), v) in DIMS
            .into_iter()
            .zip(self.values)
            .filter(|(_, v)| !v.is_empty())
        {
            write!(
                out,
                r#"<input type="hidden" name="{k}" value="{}">"#,
                esc(v)
            )
            .unwrap()
        }
        if self.orbit {
            out.push_str(r#"<input type="hidden" name="orbits" value="1">"#)
        }
        out
    }
}
fn year(s: &str) -> &str {
    s.get(..4)
        .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or(NA)
}
fn text<'a>(r: &'a rusqlite::Row<'_>, i: usize) -> rusqlite::Result<&'a str> {
    let v = r.get_ref(i)?;
    if v == rusqlite::types::ValueRef::Null {
        return Ok("");
    }
    v.as_str()
        .map(str::trim)
        .map_err(|_| rusqlite::Error::InvalidColumnType(i, "catalogue".into(), v.data_type()))
}
struct Entry<'a> {
    id: i64,
    name: &'a str,
    fields: [&'a str; 7],
    orbit: bool,
    mass: Option<f64>,
}
struct Hit {
    id: i64,
    name: String,
    fields: [String; 7],
    orbit: bool,
    mass: Option<f64>,
}
type Counts = BTreeMap<String, usize>;
fn bump(map: &mut Counts, key: &str) {
    if let Some(n) = map.get_mut(key) {
        *n += 1
    } else {
        map.insert(key.into(), 1);
    }
}
#[derive(Default)]
struct Stats {
    total: usize,
    orbit: usize,
    leo: usize,
    facets: [Counts; 7],
    groups: [Counts; 7],
    cross: [BTreeMap<String, Counts>; 2],
    mass: BTreeMap<String, Vec<f64>>,
    rows: Vec<Hit>,
}
impl Stats {
    fn add(&mut self, p: &Page<'_>, mut row: Entry<'_>) {
        let f = p.population;
        if f.orbit && !row.orbit {
            return;
        }
        let mut mismatch = None;
        for (i, v) in row.fields.iter_mut().enumerate() {
            if v.is_empty() {
                *v = NA
            }
            if !f.values[i].is_empty() && f.values[i] != *v {
                if mismatch.is_some() {
                    return;
                }
                mismatch = Some(i)
            }
        }
        if let Some(i) = mismatch {
            bump(&mut self.facets[i], row.fields[i]);
            return;
        }
        if p.path == "/browse" {
            for (m, key) in self.facets.iter_mut().zip(row.fields) {
                bump(m, key)
            }
            if self.total / LIMIT == p.page as usize - 1 {
                self.rows.push(Hit {
                    id: row.id,
                    name: row.name.to_owned(),
                    fields: row.fields.map(str::to_owned),
                    orbit: row.orbit,
                    mass: row.mass,
                })
            }
        } else {
            for (m, key) in self.groups.iter_mut().zip(row.fields) {
                bump(m, key)
            }
            for (m, k) in self.cross.iter_mut().zip([row.fields[1], row.fields[2]]) {
                if !m.contains_key(k) {
                    m.insert(k.into(), Counts::new());
                }
                bump(m.get_mut(k).unwrap(), row.fields[0])
            }
            if let Some(mass) = row.mass {
                self.mass
                    .entry(row.fields[0].into())
                    .or_default()
                    .push(mass)
            }
        }
        self.total += 1;
        self.orbit += usize::from(row.orbit);
        self.leo += usize::from(row.orbit && row.fields[0] == "LEO");
    }
}
impl Page<'_> {
    #[cfg(test)]
    fn population_data(&self, db: &Connection, wide: Option<&Connection>) -> Api<Stats> {
        self.collect_population(db, wide, false)
    }
    fn collect_population(
        &self,
        db: &Connection,
        wide: Option<&Connection>,
        protected: bool,
    ) -> Api<Stats> {
        let mut result = Stats::default();
        if let Some(w) = wide {
            if !db.table_exists(None, "object_classification")? {
                return Err(Failure(
                    503,
                    "service_unavailable",
                    "classification missing".into(),
                    json!({}),
                ));
            }
            let mut c=db.prepare("SELECT norad_id,regime,object_class,constellation,country,class_detail,purpose_group FROM object_classification ORDER BY norad_id")?;
            let mut objects=w.prepare("WITH x AS (SELECT norad_id,coalesce(name__spacetrack,name__spacebook,name__discos,name__keeptrack,name__sbsup,'') AS label,launch_date__spacetrack,decay_date__spacetrack,coalesce(mass_kg__discos,mass_kg__spacebook) FROM catalogue_wide)
            SELECT * FROM x WHERE ?1='' OR instr(upper(label),upper(?1))>0 OR CAST(norad_id AS TEXT)=?1 ORDER BY norad_id")?;
            let mut cls = c.query([])?;
            let mut items = objects.query([self.q])?;
            let mut current = cls.next()?;
            while let Some(r) = items.next()? {
                let id = r.get::<_, i64>(0)?;
                while let Some(a) = current {
                    let key = a.get::<_, i64>(0)?;
                    if key > id {
                        break;
                    }
                    if key == id {
                        result.add(
                            self,
                            Entry {
                                id,
                                name: text(r, 1)?,
                                fields: [
                                    text(a, 1)?,
                                    ObjectClass::from_catalogue(text(a, 2)?).code(),
                                    text(a, 3)?,
                                    text(a, 4)?,
                                    year(text(r, 2)?),
                                    text(a, 5)?,
                                    text(a, 6)?,
                                ],
                                orbit: text(r, 3)?.is_empty(),
                                mass: r
                                    .get::<_, Option<f64>>(4)?
                                    .filter(|v| v.is_finite() && *v > 0.),
                            },
                        );
                        break;
                    }
                    current = cls.next()?;
                }
            }
        } else {
            let sql = if protected {
                catalogue::Joined::new(db)?.population(db)?
            } else {
                "SELECT p.norad,p.name,s.kind,s.owner,s.launch,s.perigee,s.apogee,s.center,s.orbit_type,s.decay,NULL,NULL,NULL,NULL
            FROM public_index p LEFT JOIN ct_satcat s USING(norad)
            WHERE ?1='' OR instr(upper(p.name),upper(?1))>0 OR CAST(p.norad AS TEXT)=?1 ORDER BY p.norad".into()
            };
            let mut stmt = db.prepare(&sql)?;
            let mut rows = stmt.query([self.q])?;
            while let Some(r) = rows.next()? {
                let name = text(r, 1)?;
                let earth = text(r, 7)? == "EA";
                let heights =
                    if earth && let (Some(perigee_km), Some(apogee_km)) = (r.get(5)?, r.get(6)?) {
                        Some(Heights {
                            perigee_km,
                            apogee_km,
                        })
                    } else {
                        None
                    };
                let c = Evidence {
                    name,
                    heights,
                    celestrak: text(r, 2)?,
                    space_track: text(r, 11)?,
                    discos: text(r, 12)?,
                    purpose: text(r, 13)?,
                    ..Default::default()
                }
                .classify();
                result.add(
                    self,
                    Entry {
                        id: r.get(0)?,
                        name,
                        fields: [
                            c.regime.code(),
                            c.object_class.code(),
                            c.constellation.unwrap_or(NA),
                            text(r, 3)?,
                            year(text(r, 4)?),
                            c.detail.unwrap_or(NA),
                            c.purpose_group.unwrap_or(NA),
                        ],
                        orbit: earth && text(r, 8)? == "ORB" && text(r, 9)?.is_empty(),
                        mass: r
                            .get::<_, Option<f64>>(10)?
                            .filter(|v| v.is_finite() && *v > 0.),
                    },
                );
            }
        }
        Ok(result)
    }
}
