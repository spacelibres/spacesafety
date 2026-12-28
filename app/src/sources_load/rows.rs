use super::{Connection, Result, Source, Value, json};
use crate::capture::{self, Shape};
use rusqlite::params;
use std::io::Read;
fn text(v: &Value) -> Result<Option<String>> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if s.trim().is_empty() => Ok(None),
        Value::String(s) => Ok(Some(s.trim().to_string())),
        Value::Number(n) => Ok(Some(n.to_string())),
        _ => Err("invalid scalar".into()),
    }
}
fn number(v: &Value) -> Result<Option<f64>> {
    text(v)?.map(|s| crate::number(&s)).transpose()
}
fn id(v: &Value) -> Result<Option<u32>> {
    let Some(raw) = text(v)? else { return Ok(None) };
    let n = raw.parse::<i64>()?;
    if n <= 0 {
        return Ok(None);
    }
    if n > 999999999 {
        return Err("invalid NORAD number".into());
    }
    Ok(Some(n as u32))
}
struct Rows<'a> {
    statements: Vec<rusqlite::Statement<'a>>,
    source: Source,
    stats: Value,
}
impl Rows<'_> {
    fn add(&mut self, key: &str) {
        self.stats[key] = json!(self.stats[key].as_u64().unwrap_or_default() + 1);
    }
    fn tally(&mut self, row: &Value, fields: &[(&str, &str)]) -> Result<()> {
        for &(key, name) in fields {
            if text(&row[key])?.is_some() {
                self.add(name)
            }
        }
        Ok(())
    }
    fn insert(&mut self, r: Value) -> Result<()> {
        if !r.is_object() {
            return Err("invalid row".into());
        }
        self.add("records");
        let n = match self.source {
            Source::Satcat => id(&r["NORAD_CAT_ID"])?,
            Source::Details => id(&r["noradId"])?,
            Source::Discos => crate::discos::object_number(&r)?,
        };
        if n.is_none() && !matches!(self.source, Source::Discos) {
            self.add("skippedNoNorad");
            return Ok(());
        }
        match self.source {
            Source::Satcat => {
                crate::space_track::insert_satcat(&r, &mut self.statements[0])?;
                self.tally(
                    &r,
                    &[
                        ("INTLDES", "withIntlDes"),
                        ("COUNTRY", "withCountry"),
                        ("PERIOD", "withOrbit"),
                    ],
                )?;
            }
            Source::Discos => {
                self.add(if n.is_some() { "numbered" } else { "unlinked" });
                let a = &r["attributes"];
                let key = text(&r["id"])?.ok_or("missing DISCOS identifier")?;
                let t = |k: &str| text(&a[k]);
                let f = |k: &str| number(&a[k]);
                self.statements[0].execute(params![
                    key,
                    n,
                    t("cosparId")?,
                    t("name")?,
                    t("objectClass")?,
                    t("mission")?,
                    f("mass")?,
                    t("shape")?,
                    f("width")?,
                    f("height")?,
                    f("depth")?,
                    f("diameter")?,
                    f("span")?,
                    f("xSectMax")?,
                    f("xSectMin")?,
                    f("xSectAvg")?,
                    t("firstEpoch")?,
                    t("predDecayDate")?,
                    a["active"].as_bool(),
                    crate::discos::nonnegative_integer(&a["cataloguedFragments"]),
                    crate::discos::nonnegative_integer(&a["onOrbitCataloguedFragments"]),
                    crate::discos::nonnegative_integer(&a["vimpelId"])
                ])?;
                self.tally(a, &[("mass", "withMass"), ("xSectAvg", "withCrossSection")])?;
            }
            Source::Details => {
                let d = &r["discosMsg"]["comspocDerivedMessage"];
                let j = &r["jMcDowellMsg"];
                if [d, j, &r["discosMsg"]]
                    .iter()
                    .any(|v| !v.is_null() && !v.is_object())
                {
                    return Err("invalid detail".into());
                }
                self.statements[2].execute(params![
                    n,
                    text(&r["id"])?,
                    text(&r["name"])?,
                    text(&r["intlId"])?,
                    text(&j["id"])?,
                    text(&j["satcat"])?,
                    text(&j["name"])?,
                    text(&j["parent"])?,
                    text(&j["primary"])?,
                    text(&j["status"])?,
                    text(&j["dest"])?,
                    text(&j["massFlag"])?,
                    text(&j["dryFlag"])?,
                    number(&j["totalMass"])?,
                    text(&j["totalMassFlag"])?,
                    text(&j["lengthFlag"])?,
                    text(&j["diameterFlag"])?,
                    text(&j["spanFlag"])?,
                    text(&j["epochDate"])?,
                    text(&j["perigeeFlag"])?,
                    text(&j["apogeeFlag"])?,
                    text(&j["inclinationFlag"])?,
                    text(&j["orbitQuality"])?
                ])?;
                if d.is_object() {
                    let f = |k: &str| number(&d[k]);
                    self.statements[0].execute(params![
                        n,
                        f("adoptedMass")?,
                        f("adoptedSpan")?,
                        f("adoptedDiameter")?,
                        f("ballisticCoefficient")?,
                        f("hbrMeanMeters")?,
                        f("hbrMedianMeters")?,
                        f("hbrLoMeters")?,
                        f("hbrHiMeters")?,
                        f("hbrEncap")?,
                        f("crossSectionMedian")?,
                        f("solarRadiationPressure")?,
                        f("shapeNumber")?
                    ])?;
                    self.add("physics");
                    self.tally(
                        d,
                        &[
                            ("adoptedMass", "withMass"),
                            ("hbrMeanMeters", "withHbr"),
                            ("ballisticCoefficient", "withBallistic"),
                        ],
                    )?;
                } else {
                    self.add("missingDerived")
                }
                if j.is_object() {
                    let t = |k: &str| text(&j[k]);
                    let f = |k: &str| number(&j[k]);
                    self.statements[1].execute(params![
                        n,
                        t("jcat")?,
                        t("launchTag")?,
                        t("piece")?,
                        t("type")?,
                        t("payloadName")?,
                        t("launchDate")?,
                        t("separationDate")?,
                        t("decayDate")?,
                        t("owner")?,
                        t("state")?,
                        t("manufacturer")?,
                        t("bus")?,
                        f("mass")?,
                        f("dryMass")?,
                        f("length")?,
                        f("diameter")?,
                        f("span")?,
                        t("shape")?,
                        f("perigee")?,
                        f("apogee")?,
                        f("inclination")?,
                        t("orbitType")?,
                        t("motor")?,
                        t("altNames")?
                    ])?;
                    self.add("launchInfo");
                }
                return Ok(());
            }
        }
        self.add("imported");
        Ok(())
    }
}
pub(super) fn read(db: &Connection, source: Source, file: impl Read) -> Result<Value> {
    let mut rows = Rows {
        statements: source
            .tables()
            .iter()
            .map(|name| {
                let count = db
                    .prepare(&format!("SELECT * FROM temp.replay_{name} LIMIT 0"))?
                    .column_count();
                let args = "?,".repeat(count - 1);
                db.prepare(&format!("INSERT INTO temp.replay_{name} VALUES({args}'')"))
            })
            .collect::<rusqlite::Result<_>>()?,
        source,
        stats: json!({"records":0,"skippedNoNorad":0}),
    };
    let fields: &[_] = match source {
        Source::Satcat => &["imported", "withIntlDes", "withCountry", "withOrbit"],
        Source::Details => &[
            "physics",
            "launchInfo",
            "missingDerived",
            "withMass",
            "withHbr",
            "withBallistic",
        ],
        Source::Discos => &[
            "imported",
            "withMass",
            "withCrossSection",
            "numbered",
            "unlinked",
        ],
    };
    for key in fields {
        rows.stats[key] = json!(0);
    }
    capture::read(
        file,
        match source {
            Source::Discos => Shape::Document,
            _ => Shape::Array,
        },
        |r| rows.insert(r),
    )?;
    if ["physics", "launchInfo", "imported"]
        .iter()
        .all(|k| rows.stats[*k].as_u64().unwrap_or_default() == 0)
    {
        return Err("empty catalogue".into());
    }
    Ok(rows.stats)
}
