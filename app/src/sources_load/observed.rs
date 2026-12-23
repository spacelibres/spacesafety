//! Compare a real replay to its inputs independently of the insert order.
use super::book;
use super::*;
use crate::capture::{self, Shape};
use rusqlite::types::Value as Cell;
use spacesafety::catalogue::CATALOGUE_FIELDS;

fn compare(source: &Value, cell: Cell) -> bool {
    match cell {
        Cell::Null => source.is_null() || source.as_str().is_some_and(|v| v.trim().is_empty()),
        Cell::Integer(n) => {
            source.as_i64() == Some(n)
                || source.as_bool().map(i64::from) == Some(n)
                || source.as_f64() == Some(n as f64)
        }
        Cell::Real(n) => source.as_f64() == Some(n),
        Cell::Text(s) => source.as_str().map(str::trim) == Some(&s),
        _ => false,
    }
}

fn compare_json(
    db: &Connection,
    root: &Path,
    feed: &str,
    table: &str,
    key: &str,
    id: &str,
) -> Result<usize> {
    let fields = CATALOGUE_FIELDS
        .iter()
        .filter(|f| f.feed == feed && f.projection.is_some_and(|(t, _)| t == table))
        .collect::<Vec<_>>();
    let names = fields
        .iter()
        .map(|f| f.projection.unwrap().1)
        .collect::<Vec<_>>()
        .join(",");
    let mut query = db.prepare(&format!("SELECT {names} FROM {table} WHERE {key}=?"))?;
    let mut checks = 0;
    let mut records = 0;
    let file = fs::File::open(latest(&root.join(feed), "json")?.unwrap())?;
    capture::read(file, Shape::Array, |row| {
        if (table == "object_launch_info" && !row["jMcDowellMsg"].is_object())
            || (table == "object_physics" && !row["discosMsg"]["comspocDerivedMessage"].is_object())
        {
            return Ok(());
        }
        let mut res = query.query([match &row[id] {
            Value::String(s) => Cell::Text(s.clone()),
            v => Cell::Integer(v.as_i64().unwrap()),
        }])?;
        let record = res.next()?.expect("source ID missing");
        for (i, field) in fields.iter().enumerate() {
            let raw = field.path.split('.').fold(&row, |v, part| &v[part]);
            assert!(
                compare(raw, record.get(i)?),
                "mismatch {table} {}",
                field.path
            );
            checks += 1;
        }
        records += 1;
        Ok(())
    })?;
    assert_eq!(
        db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
            .get::<_, i64>(0))?,
        records
    );
    Ok(checks)
}

#[test]
#[ignore = "requires local Spacebook archive"]
fn real_book() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("data/archive");
    let t = tempfile::tempdir()?;
    let path = t.path().join("isolated.sqlite");
    let mut db = Connection::open(&path)?;
    let a = book::execute(&mut db, &root, false)?;
    let size = fs::metadata(&path)?.len();
    let mut scheduled = book::scheduled(&mut db, &root)?;
    assert_eq!(scheduled["mode"], "joint");
    scheduled.as_object_mut().unwrap().remove("mode");
    assert_eq!(a, scheduled);
    let mut n = 0;
    for table in Source::Details.tables() {
        n += compare_json(
            &db,
            &root,
            Source::Details.id(),
            table,
            "norad_id",
            "noradId",
        )?;
    }
    n += compare_json(
        &db,
        &root,
        "spacebook-satcat-supplemental",
        "sb_status",
        "spacebook_id",
        "id",
    )?;
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_path(latest(&root.join("spacebook-satcat-csv"), "csv")?.unwrap())?;
    let cols = reader
        .headers()?
        .iter()
        .map(|h| {
            CATALOGUE_FIELDS
                .iter()
                .find(|f| f.feed == "spacebook-satcat-csv" && f.path == h)
                .unwrap()
                .key
        })
        .collect::<Vec<_>>();
    let key = cols.iter().position(|s| *s == "norad_id").unwrap();
    let mut stmt = db.prepare(&format!(
        "SELECT {} FROM sb_reference WHERE norad_id=?",
        cols.join(",")
    ))?;
    for record in reader.records() {
        let record = record?;
        let mut rows = stmt.query([&record[key]])?;
        let row = rows.next()?.unwrap();
        for (i, v) in record.iter().enumerate() {
            if i == key {
                assert_eq!(row.get::<_, u32>(i)?, v.parse::<u32>()?);
            } else {
                assert_eq!(
                    row.get::<_, Option<String>>(i)?
                        .as_deref()
                        .unwrap_or_default(),
                    v
                );
            }
            n += 1;
        }
    }
    let mut csv = csv::Reader::from_path(
        latest(&root.join("spacebook-satcat-details-csv"), "csv")?.unwrap(),
    )?;
    let headers = csv.headers()?;
    let id = headers.iter().position(|s| s == "NORAD Id").unwrap();
    let uid = headers.iter().position(|s| s == "Spacebook Id").unwrap();
    db.execute_batch("CREATE TEMP TABLE ids(n INTEGER PRIMARY KEY,u TEXT)")?;
    let mut add = db.prepare("INSERT INTO ids VALUES(?,?)")?;
    for record in csv.records() {
        let r = record?;
        add.execute([&r[id], &r[uid]])?;
    }
    assert!(!db.query_row("SELECT EXISTS(SELECT * FROM ids EXCEPT SELECT norad_id,spacebook_id FROM sb_details) OR EXISTS(SELECT norad_id,spacebook_id FROM sb_details EXCEPT SELECT * FROM ids)",[],|r|r.get::<_,bool>(0))?);
    let report = crate::field_audit::report(&db, &root)?;
    assert_eq!(
        report["archive_gaps"]["spacebook"],
        json!({"no_column":[],"empty_column":[]})
    );
    eprintln!(
        "verified {n} cells, first {size} bytes, repeated {} bytes",
        fs::metadata(&path)?.len()
    );
    Ok(())
}
