//! Offline catalogue classification, independent of the HTTP and worker features.
use crate::{Result, diagnostics, store};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::{Value, json};
use spacesafety::catalogue::{Evidence, Heights, LeoStatus, Regime, SatcatEntry};
pub(crate) mod sample;
use std::{collections::BTreeMap, time::Duration};

pub fn run(args: &[String]) -> Result<Value> {
    let (wide, args) = match args {
        [flag, rest @ ..] if flag == "--wide" => (true, rest),
        _ => (false, args),
    };
    let apply = match args {
        [] => false,
        [flag] if flag == "--apply" => true,
        _ => return Err("expected catalogue-classify [--wide] [--apply]".into()),
    };
    let path = diagnostics::Settings::load()?.database();
    let mut db = if apply {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA cache_size=-4096;")?;
        db
    } else {
        diagnostics::open(&path)?
    };
    if wide {
        if !apply {
            db.execute_batch("PRAGMA query_only=OFF")?;
        }
        let file = crate::wide_build::path();
        if file.canonicalize()? == diagnostics::Settings::load()?.database().canonicalize()? {
            return Err("wide database must be separate".into());
        }
        let wide = diagnostics::open(&file)?;
        classify_inner(&mut db, apply, Some(&wide))
    } else {
        classify(&mut db, apply)
    }
}

const SOURCES: [(&str, &str, &str); 9] = [
    (
        "ct_satcat",
        "c",
        "norad,name,owner,kind,perigee,apogee,center,orbit_type,decay",
    ),
    (
        "space_track_satcat",
        "s",
        "norad_id,sat_name,country,object_type,perigee_km,apogee_km,decay",
    ),
    ("keeptrack_object", "k", "norad_id,name,purpose,bus"),
    (
        "object_launch_info",
        "g",
        "norad_id,payload_name,orbit_type,bus",
    ),
    ("satcat", "a", "norad_id,name,owner,perigee,apogee"),
    ("discos_objects", "d", "norad_id,name,object_class"),
    ("ct_gp", "p", "norad,name"),
    ("space_track_gp", "t", "norad_id,name"),
    ("sl_index", "m", "norad,name"),
];

fn query(db: &Connection, wide: bool) -> Result<String> {
    let mut ids = Vec::new();
    let mut joins = String::new();
    for (table, alias, cols) in SOURCES {
        let key = cols.split(',').next().unwrap();
        if db.table_exists(None, table)? {
            let condition = if alias == "a" {
                " AND name LIKE '%Analyst Sat%'"
            } else {
                ""
            };
            let unique = if matches!(alias, "d" | "k") {
                format!(" GROUP BY {key} HAVING count(*)=1")
            } else {
                String::new()
            };
            let filter = format!("WHERE {key}>0{condition}{unique}");
            ids.push(format!("SELECT {key} AS id FROM {table} {filter}"));
            joins.push_str(&format!(
                " LEFT JOIN (SELECT {cols} FROM {table} {filter}) {alias} ON {alias}.{key}=u.id"
            ));
        } else {
            let empty = cols
                .split(',')
                .map(|c| format!("NULL AS {c}"))
                .collect::<Vec<_>>()
                .join(",");
            joins.push_str(&format!(" LEFT JOIN (SELECT {empty}) {alias} ON 0"));
        }
    }
    if ids.is_empty() {
        return Err("no catalogue sources".into());
    }
    let universe = if wide {
        "SELECT id,book_name,book_bus,book_orbit FROM temp.classification_scope".into()
    } else {
        format!(
            "SELECT id,NULL book_name,NULL book_bus,NULL book_orbit FROM ({})",
            ids.join(" UNION ")
        )
    };
    Ok(format!("SELECT u.id,coalesce(s.sat_name,k.name,g.payload_name,u.book_name,a.name,d.name,c.name,p.name,t.name,m.name,''),
        coalesce(s.country,a.owner,c.owner),k.purpose,coalesce(g.bus,u.book_bus,k.bus),d.object_class,s.object_type,c.kind,
        c.perigee,c.apogee,c.center,c.orbit_type,c.decay,s.perigee_km,s.apogee_km,a.perigee,a.apogee,coalesce(g.orbit_type,u.book_orbit),s.decay,c.norad
        FROM ({universe}) u{joins} ORDER BY u.id"))
}
type Counts = BTreeMap<String, usize>;
fn count(map: &mut Counts, key: &str) {
    *map.entry(key.to_string()).or_default() += 1;
}
fn top(map: Counts, n: usize) -> Vec<(String, usize)> {
    let mut v: Vec<_> = map.into_iter().collect();
    v.sort_by_key(|p| std::cmp::Reverse(p.1));
    v.truncate(n);
    v
}
const INSERT:&str="INSERT INTO object_classification(norad_id,country,constellation,operator,purpose,purpose_group,regime,regime_basis,bus,object_class,class_detail,class_source,computed_at)
VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)";

pub(crate) fn classify(db: &mut Connection, apply: bool) -> Result<Value> {
    classify_inner(db, apply, None)
}

fn classify_inner(db: &mut Connection, apply: bool, wide: Option<&Connection>) -> Result<Value> {
    let tx = db.transaction_with_behavior(if apply {
        TransactionBehavior::Immediate
    } else {
        TransactionBehavior::Deferred
    })?;
    if let Some(wide) = wide {
        tx.execute_batch("CREATE TEMP TABLE classification_scope(id INTEGER PRIMARY KEY CHECK(id BETWEEN 1 AND 999999999),book_name TEXT,book_bus TEXT,book_orbit TEXT)")?;
        let mut insert = tx.prepare("INSERT INTO classification_scope VALUES(?,?,?,?)")?;
        let mut stmt=wide.prepare("SELECT norad_id,name__spacebook,bus__spacebook,orbit_type__spacebook FROM catalogue_wide")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            insert.execute(params![
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?
            ])?;
        }
    }
    let sql = query(&tx, wide.is_some())?;
    let stamp = store::utc(&tx, store::now_ms()?)?;
    if apply {
        tx.execute_batch(include_str!("classify.sql"))?;
        tx.execute_batch(
            "CREATE TEMP TABLE previous_ids(id INTEGER PRIMARY KEY);
        INSERT INTO previous_ids SELECT norad_id FROM object_classification;
        DELETE FROM object_classification;",
        )?;
    }
    let mut rows = 0;
    let mut leo = 0;
    let mut leo_classes = Counts::new();
    let mut classes = Counts::new();
    let mut regimes = Counts::new();
    let mut basis = Counts::new();
    let mut countries = Counts::new();
    let mut fleets = Counts::new();
    let mut purposes = Counts::new();
    {
        let mut insert = apply.then(|| tx.prepare(INSERT)).transpose()?;
        let mut stmt = tx.prepare(&sql)?;
        let mut cursor = stmt.query([])?;
        let mut previous = 0;
        while let Some(row) = cursor.next()? {
            let id: i64 = row.get(0)?;
            if id <= previous {
                return Err("ambiguous catalogue number".into());
            }
            previous = id;
            let text = |i: usize| -> rusqlite::Result<&str> {
                Ok(row
                    .get_ref(i)?
                    .as_str_or_null()
                    .map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            i,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })?
                    .unwrap_or("")
                    .trim())
            };
            let pair = |i: usize| -> rusqlite::Result<Option<Heights>> {
                Ok(row
                    .get::<_, Option<f64>>(i)?
                    .zip(row.get(i + 1)?)
                    .map(|(perigee_km, apogee_km)| Heights {
                        perigee_km,
                        apogee_km,
                    })
                    .filter(|h| h.regime() != Regime::Unknown))
            };
            let earth = text(10)? == "EA";
            let eligible = earth || row.get_ref(19)? == rusqlite::types::ValueRef::Null;
            let heights = if eligible {
                pair(8)?.or(pair(13)?).or(pair(15)?)
            } else {
                None
            };
            let purpose = text(3)?;
            let c = Evidence {
                name: text(1)?,
                heights,
                stated_orbit: if eligible { text(17)? } else { "" },
                purpose,
                discos: text(5)?,
                space_track: text(6)?,
                celestrak: text(7)?,
            }
            .classify();
            let country = text(2)?;
            let bus = text(4)?;
            rows += 1;
            let public = SatcatEntry {
                center: text(10)?,
                orbit_type: text(11)?,
                decay_date: text(12)?,
                heights: pair(8)?,
                ..Default::default()
            };
            if public.leo_status() == LeoStatus::Included && text(18)?.is_empty() {
                leo += 1;
                count(&mut leo_classes, c.object_class.code());
            }
            count(&mut classes, c.object_class.code());
            count(&mut regimes, c.regime.code());
            count(&mut basis, c.basis.code());
            if !country.is_empty() {
                count(&mut countries, country)
            }
            if let Some(v) = c.constellation {
                count(&mut fleets, v)
            }
            if let Some(v) = c.purpose_group {
                count(&mut purposes, v)
            }
            if let Some(write) = &mut insert {
                write.execute(params![
                    id,
                    (!country.is_empty()).then_some(country),
                    c.constellation,
                    c.operator,
                    (!purpose.is_empty()).then_some(purpose),
                    c.purpose_group,
                    c.regime.code(),
                    c.basis.code(),
                    (!bus.is_empty()).then_some(bus),
                    c.object_class.code(),
                    c.detail,
                    c.source.map(|s| s.code()),
                    stamp
                ])?;
            }
        }
    }
    if rows == 0 {
        return Err("no unambiguous positive NORAD identifiers".into());
    }
    if apply {
        if tx.query_row("SELECT EXISTS(SELECT id FROM previous_ids EXCEPT SELECT norad_id FROM object_classification)",[],|r|r.get::<_,bool>(0))?{
            return Err("classification would lose existing identifiers".into())
        }
        tx.execute_batch("DROP TABLE temp.previous_ids")?;
    }
    if wide.is_some() {
        if apply&&tx.query_row("SELECT EXISTS(SELECT id FROM classification_scope EXCEPT SELECT norad_id FROM object_classification) OR EXISTS(SELECT norad_id FROM object_classification EXCEPT SELECT id FROM classification_scope)",[],|r|r.get::<_,bool>(0))?{return Err("wide classification identifier mismatch".into())}
        tx.execute_batch("DROP TABLE temp.classification_scope")?;
    }
    tx.commit()?;
    Ok(
        json!({"applied":apply,"rows":rows,"in_orbit_leo":leo,"in_orbit_leo_classes":leo_classes,"regimes":regimes,"basis":basis,"classes":classes,
        "top_countries":top(countries,10),"top_constellations":top(fleets,12),"purpose_groups":purposes}),
    )
}
#[cfg(test)]
mod tests;
