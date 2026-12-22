//! Catalogue display preferences. Never use a chosen field as a screening input.
use super::*;
mod joined;
pub(super) use joined::Joined;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::{collections::BTreeMap, path::PathBuf, sync::LazyLock};

const FIELDS: [&str; 26] = [
    "name",
    "cospar_id",
    "object_class",
    "country",
    "launch_site",
    "launch_date",
    "decay_date",
    "inclination_deg",
    "period_min",
    "apogee_km",
    "perigee_km",
    "rcs_size",
    "mass_kg",
    "hard_body_radius_m",
    "cross_section_avg_m2",
    "cross_section_max_m2",
    "cross_section_min_m2",
    "span_m",
    "diameter_m",
    "ballistic_coefficient",
    "shape",
    "manufacturer",
    "bus",
    "orbit_type",
    "dry_mass_kg",
    "length_m",
];
const WIDE: [&str; 5] = ["spacetrack", "spacebook", "discos", "keeptrack", "sbsup"];
const PUBLIC: [&str; 3] = ["satcat", "gp", "manifest"];
// Resolve once so a temporarily unavailable wide file never redirects writes to the public DB.
static WIDE_PATH: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    let default = PathBuf::from("data/catalogue-wide.sqlite");
    env::var_os("SPACE_SAFETY_WIDE_DB")
        .map(PathBuf::from)
        .or_else(|| {
            if matches!(default.try_exists(), Ok(false)) {
                None
            } else {
                Some(default)
            }
        })
});
fn unavailable() -> Failure {
    Failure(
        503,
        "service_unavailable",
        "catalogue unavailable".into(),
        json!({}),
    )
}
pub(super) fn authorized_wide() -> Api<Option<Connection>> {
    WIDE_PATH.as_ref().map(|path| wide(path, false)).transpose()
}
fn missing() -> Failure {
    Failure::missing("unknown catalogue object".into())
}
fn wide(path: &std::path::Path, write: bool) -> Api<Connection> {
    if !path.is_file() {
        return Err(unavailable());
    }
    let flags = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = Connection::open_with_flags(path, flags).map_err(|_| unavailable())?;
    db.busy_timeout(Duration::from_secs(3))?;
    if !db.table_exists(None, "catalogue_wide")? {
        return Err(unavailable());
    }
    Ok(db)
}
pub(super) fn present(v: &Value) -> bool {
    !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty())
}
fn preference(field: &str, legacy: bool) -> &'static [&'static str] {
    if !legacy {
        return if field == "inclination_deg" {
            &["gp", "satcat"]
        } else {
            &PUBLIC
        };
    }
    match field {
        "cospar_id" | "object_class" => &["spacetrack", "discos", "spacebook"],
        "mass_kg" => &["discos", "spacebook", "keeptrack"],
        "diameter_m" => &["keeptrack", "spacebook", "discos"],
        "shape" => &["discos", "keeptrack"],
        "cross_section_max_m2" | "cross_section_min_m2" => &["discos"],
        "hard_body_radius_m"
        | "ballistic_coefficient"
        | "manufacturer"
        | "bus"
        | "orbit_type"
        | "dry_mass_kg"
        | "length_m" => &["spacebook"],
        "cross_section_avg_m2" | "span_m" => &["spacebook", "discos"],
        _ => &WIDE,
    }
}

#[derive(serde::Serialize)]
pub(super) struct Comparison {
    pub(super) field: &'static str,
    pub(super) values: BTreeMap<&'static str, Value>,
    pub(super) chosen: Option<String>,
    pub(super) effective_source: Option<&'static str>,
    pub(super) value: Value,
    pub(super) disagrees: bool,
}

fn compare(row: &Value, field: &'static str, legacy: bool) -> Comparison {
    let sources: &[&'static str] = if legacy {
        &WIDE
    } else if joined::SOURCES[3..]
        .iter()
        .any(|k| row.get(format!("name__{k}")).is_some())
    {
        &joined::SOURCES
    } else {
        &PUBLIC
    };
    let values: BTreeMap<_, _> = sources
        .iter()
        .map(|&s| (s, row[format!("{field}__{s}")].clone()))
        .collect();
    let chosen = row[format!("{field}__chosen")]
        .as_str()
        .filter(|s| sources.contains(s))
        .map(String::from);
    let available = |s: &&str| present(&values[*s]);
    let effective_source = sources
        .iter()
        .copied()
        .find(|s| Some(*s) == chosen.as_deref() && available(s))
        .or_else(|| {
            preference(field, legacy)
                .iter()
                .chain(sources)
                .copied()
                .find(available)
        });
    let value = effective_source
        .map(|s| values[s].clone())
        .unwrap_or_default();
    let distinct = values
        .values()
        .filter(|v| present(v))
        .map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.as_f64().unwrap_or_default().to_string(),
            _ => v.to_string(),
        })
        .collect::<std::collections::BTreeSet<_>>();
    Comparison {
        field,
        values,
        chosen,
        effective_source,
        value,
        disagrees: distinct.len() > 1,
    }
}

const PUBLIC_SQL: &str = "SELECT s.name AS name__satcat,s.intl AS cospar_id__satcat,
 s.kind AS object_class__satcat,s.owner AS country__satcat,s.site AS launch_site__satcat,
 s.launch AS launch_date__satcat,s.decay AS decay_date__satcat,s.period AS period_min__satcat,
 s.inclination AS inclination_deg__satcat,s.apogee AS apogee_km__satcat,
 s.perigee AS perigee_km__satcat,s.orbit_type AS orbit_type__satcat,
 g.name AS name__gp,g.intl AS cospar_id__gp,g.inclination AS inclination_deg__gp,
 g.epoch AS gp_epoch,m.name AS name__manifest
 FROM (SELECT ?1 AS id) k LEFT JOIN ct_satcat s ON s.norad=k.id
 LEFT JOIN (SELECT * FROM ct_gp WHERE norad=?1) g ON g.norad=k.id LEFT JOIN sl_index m ON m.norad=k.id
 WHERE s.norad IS NOT NULL OR g.norad IS NOT NULL OR m.norad IS NOT NULL";
fn public_row(db: &Connection, id: i64, choices: bool) -> Api<Value> {
    if !choices {
        for table in ["ct_satcat", "ct_gp", "sl_index"] {
            if !db.table_exists(None, table)? {
                return Err(unavailable());
            }
        }
    }
    let sql = if choices {
        Joined::new(db)?.detail
    } else {
        PUBLIC_SQL.replace("ct_gp", crate::debris::relation(db)?)
    };
    let mut row = db
        .query_row(&sql, [id], lists::project)
        .optional()?
        .ok_or_else(missing)?;
    if choices && db.table_exists(None, "catalogue_choice")? {
        let mut q = db.prepare("SELECT field,source FROM catalogue_choice WHERE norad_id=?1")?;
        load_choices(&mut row, &mut q, id)?;
    }
    Ok(row)
}
fn load_choices(row: &mut Value, q: &mut rusqlite::Statement<'_>, id: i64) -> Api<()> {
    let mut rows = q.query([id])?;
    while let Some(r) = rows.next()? {
        let field: String = r.get(0)?;
        if FIELDS.contains(&field.as_str()) {
            row[format!("{field}__chosen")] = Value::String(r.get(1)?);
        }
    }
    Ok(())
}
#[derive(serde::Serialize)]
pub(super) struct Detail {
    pub(super) norad_id: i64,
    pub(super) catalogue: &'static str,
    pub(super) fields: BTreeMap<&'static str, Comparison>,
    pub(super) received_ms: BTreeMap<&'static str, Option<i64>>,
    pub(super) gp_epoch: Value,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub(super) space_track_epoch: Value,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub(super) site_name: Value,
}
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Anonymous,
    Shared,
    Wide,
}

fn detail(db: &Connection, id: i64, mode: Mode) -> Api<Detail> {
    let legacy = mode == Mode::Wide;
    let row = if legacy {
        db.query_row(
            "SELECT * FROM catalogue_wide WHERE norad_id=?1",
            [id],
            lists::project,
        )
        .optional()?
        .ok_or_else(missing)?
    } else {
        public_row(db, id, mode == Mode::Shared)?
    };
    let fields: BTreeMap<_, _> = FIELDS
        .iter()
        .map(|&f| (f, compare(&row, f, legacy)))
        .collect();
    let mut received = BTreeMap::new();
    if !legacy && db.table_exists(None, "public_sync")? {
        for key in PUBLIC {
            let ms: Option<i64> = db
                .query_row(
                    "SELECT received FROM public_sync WHERE feed=?1",
                    [key],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            received.insert(key, ms);
        }
    }
    let mixed = mode == Mode::Shared
        && joined::SOURCES[3..]
            .iter()
            .any(|k| row.get(format!("name__{k}")).is_some());
    if mixed {
        for key in &joined::SOURCES[3..] {
            received.insert(*key, row[format!("received__{key}")].as_i64());
        }
    }
    Ok(Detail {
        space_track_epoch: row["stgp_epoch"].clone(),
        site_name: row["site_name"].clone(),
        norad_id: id,
        catalogue: if legacy {
            "wide"
        } else if mixed {
            "merged"
        } else {
            "public"
        },
        fields,
        received_ms: received,
        gp_epoch: row["gp_epoch"].clone(),
    })
}
pub(super) fn anonymous(db: &Connection, id: i64) -> Api<Detail> {
    detail(db, id, Mode::Anonymous)
}
pub(super) fn authorized(db: &Connection, id: i64) -> Api<Detail> {
    if let Some(path) = WIDE_PATH.as_ref() {
        detail(&wide(path, false)?, id, Mode::Wide)
    } else {
        detail(db, id, Mode::Shared)
    }
}
pub(super) fn get(db: &Connection, id: &str) -> Api<Reply> {
    let id = id
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| lists::bad("norad_id"))?;
    Ok(json_reply(200, json!(authorized(db, id)?)))
}

pub(super) fn patch(db: &Connection, v: &Value) -> Api<Reply> {
    let id = v["norad_id"]
        .as_i64()
        .or_else(|| v["norad_id"].as_str()?.parse().ok())
        .filter(|id| *id > 0)
        .ok_or_else(|| lists::bad("norad_id"))?;
    let field = v["field"]
        .as_str()
        .filter(|s| FIELDS.contains(s))
        .ok_or_else(|| lists::bad("field"))?;
    let source = match v.get("source") {
        Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        _ => return Err(lists::bad("source")),
    };
    if let Some(path) = WIDE_PATH.as_ref() {
        if source.is_some_and(|s| !WIDE.contains(&s)) {
            return Err(lists::bad("source"));
        }
        let mut wide = wide(path, true)?;
        let tx = wide.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // The identifier comes exclusively from the fixed FIELDS allowlist.
        let sql = format!("UPDATE catalogue_wide SET {field}__chosen=?1 WHERE norad_id=?2");
        if tx.execute(&sql, params![source, id])? != 1 {
            return Err(missing());
        }
        tx.commit()?;
    } else {
        if source.is_some_and(|s| !joined::SOURCES.contains(&s)) {
            return Err(lists::bad("source"));
        }
        let row = public_row(db, id, true)?;
        if let Some(source) = source {
            if !present(&row[format!("{field}__{source}")]) {
                return Err(Failure::bad("source has no value for this field"));
            }
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS catalogue_choice(
                norad_id INTEGER NOT NULL,field TEXT NOT NULL,source TEXT NOT NULL,
                PRIMARY KEY(norad_id,field)) WITHOUT ROWID;",
            )?;
            db.execute(
                "INSERT INTO catalogue_choice(norad_id,field,source) VALUES(?1,?2,?3)
                ON CONFLICT(norad_id,field) DO UPDATE SET source=excluded.source",
                params![id, field, source],
            )?;
        } else if db.table_exists(None, "catalogue_choice")? {
            db.execute(
                "DELETE FROM catalogue_choice WHERE norad_id=?1 AND field=?2",
                params![id, field],
            )?;
        }
    }
    Ok(json_reply(
        200,
        json!({"ok":true,"norad_id":id,"field":field,"source":source}),
    ))
}
pub(super) fn export_rows(
    main: &Connection,
    out: &mut export::Download,
    norad: Option<i64>,
    name: Option<&str>,
    protected: bool,
) -> Api<usize> {
    if let Some(path) = WIDE_PATH.as_ref() {
        let mut db = wide(path, false)?;
        let tx = db.transaction()?;
        let n = export_from(main, &tx, out, norad, name, Mode::Wide)?;
        tx.commit()?;
        Ok(n)
    } else {
        export_from(
            main,
            main,
            out,
            norad,
            name,
            if protected {
                Mode::Shared
            } else {
                Mode::Anonymous
            },
        )
    }
}
fn export_from(
    main: &Connection,
    db: &Connection,
    out: &mut export::Download,
    norad: Option<i64>,
    name: Option<&str>,
    mode: Mode,
) -> Api<usize> {
    let legacy = mode == Mode::Wide;
    // Match the displayed name. Read the other fields only for the returned page.
    let chosen = db.table_exists(None, "catalogue_choice")?;
    let joined = (!legacy)
        .then(|| Joined::build(db, mode == Mode::Shared))
        .transpose()?;
    let (key, from) = if let Some(j) = &joined {
        ("p.norad", j.index.as_str())
    } else {
        ("norad_id", "catalogue_wide")
    };
    let mut filter = format!("FROM {from}");
    let mut args: Vec<rusqlite::types::Value> = Vec::new();
    let mut predicates = Vec::new();
    if let Some(id) = norad {
        predicates.push(format!("{key}=?"));
        args.push(id.into());
    }
    if let Some(pattern) = name {
        if let Some(j) = &joined {
            filter.push_str(&j.joins);
            predicates.push(format!("{} LIKE ?", j.name));
        } else {
            let mut options = Vec::new();
            for source in WIDE {
                options.push(format!("CASE WHEN name__chosen='{source}' AND trim(name__{source})<>'' THEN name__{source} END"));
            }
            for source in WIDE {
                options.push(format!(
                    "CASE WHEN trim(name__{source})<>'' THEN name__{source} END"
                ));
            }
            predicates.push(format!("coalesce({}) LIKE ?", options.join(",")));
        }
        args.push(pattern.to_owned().into());
    }
    if !predicates.is_empty() {
        filter.push_str(&format!(" WHERE {}", predicates.join(" AND ")))
    }
    let matched: i64 = db.query_row(
        &format!("SELECT count(*) {filter}"),
        rusqlite::params_from_iter(&args),
        |r| r.get(0),
    )?;
    let mut query = db.prepare(&format!("SELECT {key} {filter} ORDER BY {key} LIMIT 1000"))?;
    let ids = query.query_map(rusqlite::params_from_iter(&args), |r| r.get::<_, i64>(0))?;
    let mut classification = if main.table_exists(None, "object_classification")? {
        Some(main.prepare("SELECT constellation,regime,purpose_group AS purposeGroup FROM object_classification WHERE norad_id=?1")?)
    } else {
        None
    };
    let mut data = db.prepare(
        joined
            .as_ref()
            .map_or("SELECT * FROM catalogue_wide WHERE norad_id=?1", |j| {
                j.detail.as_str()
            }),
    )?;
    let mut choices = if !legacy && chosen {
        Some(db.prepare("SELECT field,source FROM catalogue_choice WHERE norad_id=?1")?)
    } else {
        None
    };
    for id in ids {
        let id = id?;
        let mut raw = data.query_row([id], lists::project)?;
        if let Some(stmt) = &mut choices {
            load_choices(&mut raw, stmt, id)?
        }
        let mut item = json!({"noradId":id,"constellation":null,"regime":null,"purposeGroup":null});
        if let Some(stmt) = &mut classification
            && let Some(cls) = stmt.query_row([id], lists::project).optional()?
        {
            for key in ["constellation", "regime", "purposeGroup"] {
                item[key] = cls[key].clone()
            }
        }
        for (field, key) in [
            ("name", "name"),
            ("cospar_id", "cosparId"),
            ("object_class", "objectClass"),
            ("country", "country"),
            ("mass_kg", "massKg"),
            ("hard_body_radius_m", "hardBodyRadiusM"),
            ("inclination_deg", "inclinationDeg"),
            ("decay_date", "decayDate"),
        ] {
            item[key] = compare(&raw, field, legacy).value;
        }
        out.push(item)?;
    }
    usize::try_from(matched).map_err(|_| Failure::internal())
}

#[test]
#[ignore = "requires local public snapshots"]
fn observed_catalogue() {
    let mut db = database(false).unwrap();
    let tx = db.transaction().unwrap();
    let id=tx.query_row("SELECT g.norad FROM ct_gp g JOIN ct_satcat s USING(norad) JOIN sl_index m USING(norad) ORDER BY g.norad LIMIT 1",[],|r|r.get::<_,i64>(0)).unwrap();
    let row = public_row(&tx, id, false).unwrap();
    let name = compare(&row, "name", false);
    assert_eq!(name.values.values().filter(|v| present(v)).count(), 3);
    assert_eq!(name.values.len(), 3);
    assert_eq!(detail(&tx, id, Mode::Anonymous).unwrap().fields.len(), 26);
    let inc = compare(&row, "inclination_deg", false);
    assert!(inc.value.is_number());
    assert_eq!(detail(&tx, id, Mode::Shared).unwrap().fields.len(), 26);
    eprintln!(
        "NORAD {id}, three public sources, GP epoch {}",
        row["gp_epoch"]
    );
}
#[test]
fn wide_defaults() {
    let row = json!({"mass_kg__discos":0,"mass_kg__spacebook":1,"diameter_m__discos":1,"diameter_m__keeptrack":2,
        "name__spacetrack":"","name__sbsup":"new","period_min__spacetrack":1.0,"period_min__discos":"1"});
    assert_eq!(compare(&row, "mass_kg", true).value, 0);
    assert_eq!(compare(&row, "diameter_m", true).value, 2);
    assert_eq!(compare(&row, "name", true).value, "new");
    assert!(!compare(&row, "period_min", true).disagrees);
    assert_eq!(FIELDS.len(), 26);
}
