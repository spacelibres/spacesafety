//! Wide comparison catalogue. Source choices affect presentation only.
use crate::{Result, diagnostics::Settings};
use rusqlite::{
    Connection, OpenFlags, TransactionBehavior, params_from_iter, types::Value as Cell,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
mod choices;
mod input;
pub(crate) mod schema;
use schema::{FIELDS, WIDE};
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
enum Input {
    Archive = 0,
    Local = 1,
    Projected = 2,
}
impl Input {
    fn name(self) -> &'static str {
        match self {
            Self::Archive => "archive",
            Self::Local => "local",
            Self::Projected => "projected",
        }
    }
}
fn numeric(key: &str) -> bool {
    !matches!(
        key,
        "name"
            | "cospar_id"
            | "object_class"
            | "country"
            | "launch_site"
            | "launch_date"
            | "decay_date"
            | "rcs_size"
            | "shape"
            | "manufacturer"
            | "bus"
            | "orbit_type"
    )
}
fn columns() -> Vec<(String, &'static str)> {
    let mut cols = vec![("norad_id".to_string(), "INTEGER PRIMARY KEY")];
    for key in FIELDS {
        for src in WIDE {
            cols.push((
                format!("{key}__{src}"),
                if numeric(key) { "REAL" } else { "TEXT" },
            ));
        }
        cols.push((format!("{key}__chosen"), "TEXT"));
    }
    cols
}
fn choose(key: &str, values: &[Cell]) -> Option<&'static str> {
    schema::preference(key)
        .iter()
        .chain(&WIDE)
        .copied()
        .find(|s| available(s, values))
}
fn available(source: &str, values: &[Cell]) -> bool {
    WIDE.iter()
        .position(|s| *s == source)
        .is_some_and(|i| values[i] != Cell::Null)
}
fn normalize(key: &str, source: usize, value: Cell) -> Result<Cell> {
    if numeric(key) {
        let n = match value {
            Cell::Null => return Ok(Cell::Null),
            Cell::Integer(n) => n as f64,
            Cell::Real(n) => n,
            Cell::Text(s) if s.trim().is_empty() || s.trim().eq_ignore_ascii_case("null") => {
                return Ok(Cell::Null);
            }
            Cell::Text(s) => crate::number(s.trim()).map_err(|_| "invalid numeric field")?,
            _ => return Err("invalid wide value".into()),
        };
        return Ok(if n.is_finite() && n > 0. {
            Cell::Real(n)
        } else {
            Cell::Null
        });
    }
    let Cell::Text(s) = value else {
        if value == Cell::Null {
            return Ok(Cell::Null);
        }
        return Err("invalid wide text".into());
    };
    let text = s.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("null") {
        return Ok(Cell::Null);
    }
    if source >= 3
        && matches!(key, "launch_date" | "decay_date")
        && let Some(date) = text.get(..10)
        && date.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 4 | 7) {
                c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
    {
        return Ok(Cell::Text(date.into()));
    }
    Ok(Cell::Text(text.into()))
}

#[derive(Default)]
struct FieldStats {
    coverage: [usize; 5],
    both: usize,
    diff: usize,
}
impl FieldStats {
    fn count(&mut self, values: &[Cell]) {
        let mut n = 0;
        let mut first: Option<&Cell> = None;
        let mut diff = false;
        for (i, v) in values.iter().enumerate() {
            if *v == Cell::Null {
                continue;
            }
            self.coverage[i] += 1;
            n += 1;
            if let Some(prev) = first {
                diff |= match (prev, v) {
                    (Cell::Real(a), Cell::Real(b)) => format!("{a:.6}") != format!("{b:.6}"),
                    _ => prev != v,
                }
            } else {
                first = Some(v)
            }
        }
        if n > 1 {
            self.both += 1;
            self.diff += usize::from(diff)
        }
    }
}

fn clean(values: &mut [Cell]) {
    let at = |key: &str, src: usize| 1 + FIELDS.iter().position(|k| *k == key).unwrap() * 6 + src;
    let placeholder = values[at("mass_kg", 1)] == Cell::Real(5.)
        && values[at("hard_body_radius_m", 1)] == Cell::Real(5.);
    let debris = matches!(&values[at("object_class",0)],Cell::Text(s) if s=="DEBRIS");
    if placeholder {
        for key in [
            "mass_kg",
            "dry_mass_kg",
            "hard_body_radius_m",
            "cross_section_avg_m2",
            "span_m",
            "diameter_m",
            "length_m",
            "ballistic_coefficient",
        ] {
            values[at(key, 1)] = Cell::Null;
        }
    }
    if debris {
        for key in ["mass_kg", "dry_mass_kg", "span_m", "length_m"] {
            let cell = &mut values[at(key, 3)];
            if matches!(cell, Cell::Real(1. | 2. | 5. | 10. | 20. | 100.)) {
                *cell = Cell::Null
            }
        }
    }
}

fn validate_target(input: &Connection, out: &Connection, mode: Input, check: bool) -> Result<()> {
    let existing = out.table_exists(Some("main"), "catalogue_wide")?;
    if !existing
        && out.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_master WHERE type='table')",
            [],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err("unrelated output database".into());
    }
    if existing {
        let prior = if out.table_exists(Some("main"), "wide_build_info")? {
            out.query_row("SELECT local FROM main.wide_build_info", [], |r| {
                r.get::<_, i64>(0)
            })?
        } else {
            0
        };
        if prior != mode as i64 {
            return Err("use separate wide databases for different input modes".into());
        }
        for (src, name) in WIDE.iter().enumerate() {
            if !input.query_row(
                "SELECT EXISTS(SELECT 1 FROM temp.wide_input WHERE src=?)",
                [src as i64],
                |r| r.get::<_, bool>(0),
            )? {
                let terms = FIELDS
                    .iter()
                    .map(|k| format!("{k}__{name} IS NOT NULL"))
                    .collect::<Vec<_>>()
                    .join(" OR ");
                if out.query_row(
                    &format!("SELECT EXISTS(SELECT 1 FROM main.catalogue_wide WHERE {terms})"),
                    [],
                    |r| r.get::<_, bool>(0),
                )? {
                    return Err(format!("previous source {name} absent").into());
                }
            }
        }
    }
    if !check {
        out.execute_batch("CREATE TABLE IF NOT EXISTS main.wide_build_info(local INTEGER NOT NULL); DELETE FROM main.wide_build_info")?;
        out.execute("INSERT INTO main.wide_build_info VALUES(?)", [mode as i64])?;
    }
    Ok(())
}

fn merge(input: &Connection, out: &Connection, check: bool) -> Result<Value> {
    let previous = choices::prepare(out, check)?;
    let columns = 1 + FIELDS.len() * 6;
    let mut write = if check {
        None
    } else {
        Some(out.prepare(&format!(
            "INSERT INTO main.catalogue_wide VALUES({}?)",
            "?,".repeat(columns - 1)
        ))?)
    };
    let mut stats: [FieldStats; 26] = Default::default();
    let mut total = 0_i64;
    let mut counts = [0; 5];
    let mut restored = 0;
    let mut picks = out.prepare("SELECT field,source FROM temp.pending_choices WHERE id=?")?;
    let mut read = input.prepare("SELECT * FROM temp.wide_input ORDER BY id,src")?;
    let mut rows = read.query([])?;
    let mut next = rows.next()?;
    let mut values = vec![Cell::Null; columns];
    while let Some(first) = next {
        let id: i64 = first.get(0)?;
        values.fill(Cell::Null);
        values[0] = Cell::Integer(id);
        while let Some(r) = next {
            if r.get::<_, i64>(0)? != id {
                break;
            }
            let src = r.get::<_, u32>(1)? as usize;
            counts[src] += 1;
            for (i, key) in FIELDS.iter().enumerate() {
                values[1 + i * 6 + src] = normalize(key, src, r.get(i + 2)?)?;
            }
            next = rows.next()?;
        }
        clean(&mut values);
        for (i, cells) in values[1..].as_chunks_mut::<6>().0.iter_mut().enumerate() {
            stats[i].count(&cells[..5]);
            if let Some(s) = choose(FIELDS[i], cells) {
                cells[5] = Cell::Text(s.into())
            }
        }
        let mut user = picks.query([id])?;
        while let Some(row) = user.next()? {
            let key: String = row.get(0)?;
            let source: String = row.get(1)?;
            let i = FIELDS
                .iter()
                .position(|k| *k == key)
                .ok_or("unknown stored preference")?;
            if available(&source, &values[1 + i * 6..]) {
                values[6 + i * 6] = Cell::Text(source);
                restored += 1;
            }
        }
        if let Some(q) = &mut write {
            q.execute(params_from_iter(&values))?;
        }
        total += 1;
    }
    if total == 0 || total * 10 < previous * 9 {
        return Err("empty or excessive wide catalogue loss".into());
    }
    if !check {
        out.execute_batch(
            "CREATE INDEX IF NOT EXISTS main.wide_name_st ON catalogue_wide(name__spacetrack)",
        )?
    }
    let mut report = json!({"objects":total,"columns":columns,"fields":{},"sources":{},"coverage":{},"restored":restored,"check":check});
    for (src, n) in WIDE.iter().zip(counts) {
        report["sources"][*src] = json!(n)
    }
    for (key, s) in FIELDS.iter().zip(stats) {
        if s.both > 0 {
            report["fields"][*key] = json!({"both":s.both,"diff":s.diff})
        }
        for (src, n) in WIDE.iter().zip(s.coverage) {
            report["coverage"][*key][*src] = json!(n)
        }
    }
    Ok(report)
}

fn tuning(db: &Connection) -> Result<()> {
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA temp_store=FILE;PRAGMA cache_size=-4096;PRAGMA temp.cache_size=-2048")?;
    Ok(())
}
fn build(
    input: &mut Connection,
    root: &Path,
    path: &Path,
    mode: Input,
    check: bool,
) -> Result<Value> {
    tuning(input)?;
    let tx = input.transaction()?;
    input::collect(&tx, root, mode)?;
    tx.commit()?;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let exists = path.try_exists()?;
    let temp = if !exists && !check {
        Some(tempfile::NamedTempFile::new_in(dir)?)
    } else {
        None
    };
    let mut out = if !exists && check {
        Connection::open_in_memory()?
    } else {
        Connection::open_with_flags(
            temp.as_ref().map(|f| f.path()).unwrap_or(path),
            if check {
                OpenFlags::SQLITE_OPEN_READ_ONLY
            } else {
                OpenFlags::SQLITE_OPEN_READ_WRITE
            },
        )?
    };
    tuning(&out)?;
    let tx = out.transaction_with_behavior(if check {
        TransactionBehavior::Deferred
    } else {
        TransactionBehavior::Immediate
    })?;
    validate_target(input, &tx, mode, check)?;
    let mut report = merge(input, &tx, check)?;
    report["input"] = json!(mode.name());
    report["missing_sources"] = json!(
        WIDE.into_iter()
            .filter(|s| report["sources"][*s] == 0)
            .collect::<Vec<_>>()
    );
    if check {
        return Ok(report);
    }
    let mut stats = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(
        &mut stats,
        &json!({"objects":report["objects"],"fields":report["fields"]}),
    )?;
    tx.commit()?;
    drop(out);
    if let Some(tmp) = temp {
        tmp.persist_noclobber(path)?;
    }
    let name = path
        .file_stem()
        .and_then(|n| n.to_str())
        .ok_or("invalid output path")?;
    stats
        .persist(dir.join(format!("{name}-stats.json")))
        .map_err(|_| "catalogue committed but statistics publish failed")?;
    Ok(report)
}

pub(crate) fn path() -> PathBuf {
    std::env::var_os("SPACE_SAFETY_WIDE_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| "data/catalogue-wide.sqlite".into())
}
pub(crate) fn run(args: &[String]) -> Result<Value> {
    let (mut check, mut mode) = (false, Input::Archive);
    for arg in args {
        match arg.as_str() {
            "--check" if !check => check = true,
            "--local" if mode == Input::Archive => mode = Input::Local,
            "--projected" if mode == Input::Archive => mode = Input::Projected,
            _ => return Err("wide-build [--local|--projected] [--check]".into()),
        }
    }
    let settings = Settings::load()?;
    let db = settings.database();
    let path = path();
    let mut input = if db.try_exists()? {
        if path.try_exists()? && db.canonicalize()? == path.canonicalize()? {
            return Err("wide database must be separate".into());
        }
        Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?
    } else if mode != Input::Archive {
        return Err("missing base database".into());
    } else {
        Connection::open_in_memory()?
    };
    build(&mut input, Path::new("data/archive"), &path, mode, check)
}
