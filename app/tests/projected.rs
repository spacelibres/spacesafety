//! Explicit real-data regression. Only copy catalogue columns, never archive trajectories.
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::{path::Path, process::Command};

#[test]
#[ignore = "requires real local catalogue and Spacebook details JSON/CSV"]
fn observed_projected_catalogue() -> Result<(), Box<dyn std::error::Error>> {
    let source = std::env::var_os("SS_TEST_PROJECTED_DB").ok_or("SS_TEST_PROJECTED_DB required")?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let temp = tempfile::tempdir()?;
    let base = temp.path().join("base.sqlite");
    let wide = temp.path().join("wide.sqlite");
    let mut db = Connection::open(&base)?;
    let mut original = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let snapshot = original.transaction()?;
    let tx = db.transaction()?;
    for (table, columns, key) in [
        (
            "space_track_satcat",
            "norad_id,intl_des,object_type,sat_name,country,launch,site,decay,inclination_deg,period_min,apogee_km,perigee_km,rcs_size",
            "norad_id",
        ),
        (
            "keeptrack_object",
            "norad_id,name,country,launch_date,launch_mass_kg,dry_mass_kg,length_m,diameter_m,span_m,manufacturer,bus,shape,purpose",
            "norad_id",
        ),
        (
            "discos_objects",
            "norad_id,name,cospar_id,object_class,mass,x_sect_avg,x_sect_max,x_sect_min,shape,span,diameter,pred_decay_date",
            "norad_id",
        ),
        (
            "satcat",
            "norad_id,name,intl_id,object_type,owner,launch_site,launch_date,decay_date,period,inclination,apogee,perigee,rcs_size",
            "norad_id",
        ),
        (
            "ct_satcat",
            "norad,name,owner,kind,perigee,apogee,center,orbit_type,decay",
            "norad",
        ),
    ] {
        let mut read = snapshot.prepare(&format!("SELECT {columns} FROM {table}"))?;
        let n = read.column_count();
        let fields = columns.strip_prefix(key).unwrap();
        tx.execute_batch(&format!(
            "CREATE TABLE {table}({key} INTEGER{fields}); CREATE INDEX i_{table} ON {table}({key})"
        ))?;
        let mut insert = tx.prepare(&format!(
            "INSERT INTO {table} VALUES({}?)",
            "?,".repeat(n - 1)
        ))?;
        let mut rows = read.query([])?;
        while let Some(row) = rows.next()? {
            for i in 0..n {
                insert.raw_bind_parameter(i + 1, row.get::<_, rusqlite::types::Value>(i)?)?;
            }
            insert.raw_execute()?;
        }
    }
    tx.commit()?;
    snapshot.commit()?;
    let run = |args: &[&str]| -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .current_dir(root)
            .env("SPACE_SAFETY_BASE_DB", &base)
            .env("SPACE_SAFETY_DB", &base)
            .env("SPACE_SAFETY_WIDE_DB", &wide)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout)
            .unwrap()
            .get_mut("result")
            .expect("missing CLI result")
            .take()
    };
    let load = run(&["sources-load", "--only", "spacebook-satcat-details"]);
    assert!(
        load["sources"]["spacebook-satcat-details"]["physics"]
            .as_u64()
            .unwrap()
            > 0
    );
    eprintln!("observed load {load}");
    let check = run(&["wide-build", "--projected", "--check"]);
    assert!(!wide.exists());
    let result = run(&["wide-build", "--projected"]);
    assert_eq!(result["sources"], check["sources"]);
    assert_eq!(result["fields"], check["fields"]);
    assert!(result["coverage"]["mass_kg"]["spacebook"].as_u64().unwrap() > 0);
    let overlap = run(&["catalogue-overlap", "--wide"]);
    assert_eq!(overlap["objects"], result["objects"]);
    assert_eq!(
        overlap["contribution"]["fields"].as_object().unwrap().len(),
        24
    );
    let class = run(&["catalogue-classify", "--wide", "--apply"]);
    assert_eq!(class["rows"], result["objects"]);
    eprintln!(
        "observed objects {} sources {} gaps {} mass {} LEO {}",
        result["objects"],
        result["sources"],
        result["missing_sources"],
        result["coverage"]["mass_kg"],
        class["in_orbit_leo"]
    );
    assert_eq!(result, run(&["wide-build", "--projected"]));
    assert_eq!(class, run(&["catalogue-classify", "--wide", "--apply"]));
    db.execute("ATTACH ? AS w", [wide.to_str().unwrap()])?;
    db.execute_batch("CREATE TEMP TABLE expected(id INTEGER PRIMARY KEY);
INSERT OR IGNORE INTO expected SELECT norad_id FROM space_track_satcat WHERE norad_id>0;
INSERT OR IGNORE INTO expected SELECT norad_id FROM keeptrack_object WHERE norad_id>0;
INSERT OR IGNORE INTO expected SELECT norad_id FROM discos_objects WHERE norad_id>0;
INSERT OR IGNORE INTO expected SELECT norad_id FROM satcat WHERE norad_id>0 AND name LIKE '%Analyst Sat%'")?;
    let folder = root.join("data/archive/spacebook-satcat-details-csv");
    let csv = std::fs::read_dir(folder)?
        .filter_map(Result::ok)
        .filter(|d| d.path().is_dir())
        .flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten())
        .map(|d| d.path())
        .filter(|p| p.extension().is_some_and(|s| s == "csv"))
        .max()
        .unwrap();
    let mut reader = csv::Reader::from_path(csv)?;
    let id = reader
        .headers()?
        .iter()
        .position(|s| s.trim() == "NORAD Id")
        .unwrap();
    let tx = db.transaction()?;
    for record in reader.records() {
        tx.execute(
            "INSERT OR IGNORE INTO expected VALUES(?)",
            [record?[id].trim().parse::<i64>()?],
        )?;
    }
    tx.commit()?;
    for table in ["w.catalogue_wide", "object_classification"] {
        let sql = format!(
            "SELECT EXISTS(SELECT id FROM expected EXCEPT SELECT norad_id FROM {table}) OR EXISTS(SELECT norad_id FROM {table} EXCEPT SELECT id FROM expected)"
        );
        assert!(!db.query_row(&sql, [], |r| r.get::<_, bool>(0))?);
    }
    Ok(())
}
