use super::{Connection, Result, Source, Value, json};
use rusqlite::params;
use serde::de::{DeserializeSeed, Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::{
    fmt,
    io::{BufReader, Read},
};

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
// A malformed single element must not allocate an entire capture before validation.
// Allow one buffer of read-ahead, then check the exact element length below.
struct Limited<'a, R>(R, &'a std::cell::Cell<usize>);
impl<R: Read> Read for Limited<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.1.get() > MAX_ROW + 65536 {
            return Err(std::io::Error::other("oversized record"));
        }
        let n = self.0.read(buf)?;
        self.1.set(self.1.get() + n);
        Ok(n)
    }
}
const MAX_ROW: usize = 1024 * 1024;
struct Rows<'a> {
    statements: Vec<rusqlite::Statement<'a>>,
    source: Source,
    stats: Value,
    bytes: &'a std::cell::Cell<usize>,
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
        let key = match self.source {
            Source::Satcat => &r["NORAD_CAT_ID"],
            Source::Details => &r["noradId"],
            Source::Discos => &r["attributes"]["satno"],
        };
        let Some(n) = id(key)? else {
            self.add("skippedNoNorad");
            return Ok(());
        };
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
                if r["type"]
                    .as_str()
                    .is_some_and(|t| !matches!(t, "object" | "objects"))
                {
                    return Err("unexpected DISCOS resource".into());
                }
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
                    t("predDecayDate")?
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
impl<'de> DeserializeSeed<'de> for &mut Rows<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, de: D) -> std::result::Result<(), D::Error> {
        de.deserialize_seq(self)
    }
}
impl<'de> Visitor<'de> for &mut Rows<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("catalogue rows")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(), A::Error> {
        while let Some(raw) = seq.next_element::<Box<serde_json::value::RawValue>>()? {
            if raw.get().len() > MAX_ROW {
                return Err(Error::custom("oversized row"));
            }
            self.bytes.set(0);
            let row = serde_json::from_str(raw.get()).map_err(|_| Error::custom("invalid row"))?;
            self.insert(row)
                .map_err(|_| Error::custom("invalid catalogue row"))?;
        }
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<(), A::Error> {
        let mut found = false;
        while let Some(k) = map.next_key::<String>()? {
            if k == "data" {
                if found {
                    return Err(Error::custom("duplicate data"));
                }
                map.next_value_seed(&mut *self)?;
                found = true;
            } else if k == "links" {
                let links = map.next_value::<Value>()?;
                if !links["next"].is_null() {
                    return Err(Error::custom("incomplete DISCOS page"));
                }
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        if !found {
            return Err(Error::custom("missing data"));
        }
        Ok(())
    }
}
pub(super) fn read(db: &Connection, source: Source, file: impl Read) -> Result<Value> {
    let bytes = std::cell::Cell::new(0);
    let mut rows = Rows {
        bytes: &bytes,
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
        Source::Discos => &["imported", "withMass", "withCrossSection"],
    };
    for key in fields {
        rows.stats[key] = json!(0);
    }
    let mut de = serde_json::Deserializer::from_reader(BufReader::with_capacity(
        65536,
        Limited(file, &bytes),
    ));
    let parsed = match source {
        Source::Discos => de.deserialize_map(&mut rows),
        _ => de.deserialize_seq(&mut rows),
    };
    parsed
        .and_then(|_| de.end())
        .map_err(|e| format!("invalid capture at line {} column {}", e.line(), e.column()))?;
    if ["physics", "launchInfo", "imported"]
        .iter()
        .all(|k| rows.stats[*k].as_u64().unwrap_or_default() == 0)
    {
        return Err("empty catalogue".into());
    }
    Ok(rows.stats)
}
