//! B1. Run the import path in a fresh test process so peak RSS excludes unrelated tests.
use super::*;
use notify::{RecursiveMode, Watcher};
use rusqlite::types::Value as Cell;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    process::Command,
    time::{Duration, Instant},
};
use sysinfo::{Disks, System};

const MIB: u64 = 1024 * 1024;
const EPOCH: &str = "2032-01-01T00:00:00Z";
const OBJECTS: i64 = 8;
const POINTS: i64 = 181;
const STEP: i64 = 60;
const REFRESH: i64 = 3600;
const RSS: u64 = 384 * MIB;
const DISK: u64 = 16 * MIB;
const ROUND_MS: u128 = 15000;

pub(super) fn database(dir: &Path) -> Result<Connection> {
    let db = Connection::open(dir.join("base.sqlite"))?;
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA temp_store=MEMORY;")?;
    db.execute_batch(crate::screening_schema::SCHEMA)?;
    db.execute_batch("CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT NOT NULL);
      CREATE TABLE itc_origins(trajectory_id TEXT PRIMARY KEY,norad_id INTEGER NOT NULL,manifest_file TEXT NOT NULL,epoch TEXT NOT NULL,received_at TEXT NOT NULL);
      CREATE INDEX trajectories_object_idx ON trajectories(object_id);
      CREATE INDEX trajectories_seq_idx ON trajectories(seq);")?;
    Ok(db)
}

pub(super) fn fixture(index: i64, hour: i64) -> String {
    let mut body = format!(
        "created:2032-01-01 {hour:02}:00:00 UTC\nephemeris_start:2032-01-01 {hour:02}:00:00 UTC ephemeris_stop:2032-01-01 {:02}:00:00 UTC step_size:60\nephemeris_source:blend\nUVW\n",
        hour + 3
    );
    let radius = 6900. + index as f64;
    let speed = (398600.4418_f64 / radius).sqrt();
    for i in 0..POINTS {
        let seconds = hour * REFRESH + i * STEP;
        let (y, x) = (index as f64 + seconds as f64 * speed / radius).sin_cos();
        writeln!(body,"2032001{:02}{:02}00.000 {} {} 0 {} {} 0\n0.01 0 0.01 0 0 0.01 0\n0 0 1e-8 0 0 0 0\n1e-8 0 0 0 0 0 1e-8",seconds/3600,seconds/60%60,radius*x,radius*y,-speed*y,speed*x).unwrap();
    }
    body
}

fn manifest(i: i64, hour: i64, start: i64) -> String {
    format!(
        "MEME_{}_STARLINK-{}_{}_Operational_{}_UNCLASSIFIED.txt",
        50001 + i,
        12345 + i,
        hour + 1,
        start / 1000
    )
}

fn allowed(name: &str) -> bool {
    matches!(
        name,
        "MANIFEST.txt"
            | "base.sqlite"
            | "base.sqlite-wal"
            | "base.sqlite-shm"
            | "base.sqlite-journal"
    ) || (0..OBJECTS).any(|i| name == format!("STARLINK-{}.itc", 12345 + i))
}
fn inventory(dir: &Path) -> Result<BTreeMap<String, u64>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(dir)? {
        let file = entry?;
        let name = file.file_name().into_string().expect("unexpected path");
        assert!(
            allowed(&name) && file.file_type()?.is_file(),
            "unexpected artifact {name}"
        );
        files.insert(name, file.metadata()?.len());
    }
    assert!(files.values().sum::<u64>() <= DISK);
    Ok(files)
}

fn recover(dir: &Path, db: &Connection) -> Result<()> {
    let path = dir.join("recovery.sqlite");
    db.backup("main", &path, None)?;
    let copy = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(
        copy.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?,
        "ok"
    );
    for table in ["catalog", "trajectories", "trajectory_files", "itc_origins"] {
        let sql = format!("SELECT * FROM {table} ORDER BY rowid");
        let mut source = db.prepare(&sql)?;
        let mut restored = copy.prepare(&sql)?;
        let columns = source.column_count();
        assert_eq!(columns, restored.column_count());
        let mut a = source.query([])?;
        let mut b = restored.query([])?;
        while let Some(row) = a.next()? {
            let other = b.next()?.ok_or("missing restored row")?;
            for col in 0..columns {
                assert!(
                    row.get::<_, Cell>(col)? == other.get::<_, Cell>(col)?,
                    "{table} column {col}"
                );
            }
        }
        assert!(b.next()?.is_none());
    }
    println!("B1 recovery integrity ok, four tables match");
    Ok(())
}

#[test]
fn resource_budget() -> Result<()> {
    if std::env::var_os("SS_B1_OFFLINE").is_none() {
        let mut child = Command::new(std::env::current_exe()?);
        for key in std::env::vars_os().map(|(k, _)| k) {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("SPACE_SAFETY_")
            {
                child.env_remove(key);
            }
        }
        let output = child
            .env("SS_B1_OFFLINE", "1")
            .args([
                "--exact",
                "itc::archive::resources::resource_budget",
                "--nocapture",
                "--test-threads=1",
            ])
            .output()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        print!("{stdout}");
        assert!(
            output.status.success() && stdout.contains("B1 recovery integrity ok"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let disks = Disks::new_with_refreshed_list();
    let disk = disks
        .list()
        .iter()
        .filter(|d| dir.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().components().count())
        .ok_or("temporary volume not found")?;
    let mut sys = System::new();
    sys.refresh_memory();
    sys.refresh_cpu_all();
    let cpu = sys.cpus().first().ok_or("no CPU")?.brand().to_owned();
    println!(
        "{}",
        json!({"cpu":cpu,"ram":sys.total_memory(),"disk_available":disk.available_space(),"epoch":EPOCH,"objects":OBJECTS,"points":POINTS,"step_seconds":STEP,"refresh_seconds":REFRESH,"concurrency":1,"rss_limit":RSS,"disk_limit":DISK,"round_ms_limit":ROUND_MS,"network_limit":0})
    );
    drop(sys);
    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher = notify::recommended_watcher(tx)?;
    watcher.watch(dir, RecursiveMode::NonRecursive)?;
    let mut db = database(dir)?;
    let mut previous = 0;
    for (round, hour) in [("initial", 0), ("repeat", 0), ("update", 1)] {
        let timer = Instant::now();
        let start = timestamp(EPOCH)?.1 + hour * REFRESH * 1000;
        let end = start + (POINTS - 1) * STEP * 1000;
        let entries = (0..OBJECTS)
            .map(|i| manifest(i, hour, start))
            .collect::<Vec<_>>();
        fs::write(dir.join("MANIFEST.txt"), entries.join("\n"))?;
        let before = db.total_changes();
        for (index, file) in entries.iter().enumerate() {
            let i = index as i64;
            let name = format!("STARLINK-{}", 12345 + i);
            fs::write(dir.join(format!("{name}.itc")), fixture(i, hour))?;
            let result = Delivery::read(dir, &name)?.import(&mut db, true)?;
            assert_eq!(
                result["status"],
                if round == "repeat" {
                    "reused"
                } else {
                    "created"
                }
            );
            assert_eq!(result["usable_covariance"], POINTS);
            let count:i64=db.query_row("SELECT count(*) FROM catalog c JOIN trajectories t ON t.id=c.trajectory_id
              JOIN itc_origins p ON p.trajectory_id=t.id JOIN objects o ON o.id=c.object_id AND t.object_id=o.id
              WHERE p.norad_id=?1 AND p.manifest_file=?2 AND t.start_at=?3 AND p.epoch=?3 AND t.end_at=?4
              AND o.object_name=?5 AND o.norad_id=p.norad_id AND t.point_count=?6",params![50001+i,file,store::utc(&db,start)?,store::utc(&db,end)?,name,POINTS],|r|r.get(0))?;
            assert_eq!(count, 1);
            let (samples, _) = super::super::track(&db, 50001 + i)?;
            assert_eq!(samples.len(), POINTS as usize);
            assert_eq!(samples[0].epoch_ms, start);
            assert_eq!(samples.last().unwrap().epoch_ms, end);
            inventory(dir)?;
        }
        let (rows,bytes,ocm):(i64,i64,i64)=db.query_row("SELECT count(*),sum(length(CAST(file_text AS BLOB))),sum(CASE WHEN t.file_format!='itc' OR instr(upper(f.file_text),'CCSDS_OCM_VERS') THEN 1 ELSE 0 END)
              FROM trajectory_files f LEFT JOIN trajectories t ON f.trajectory_id=t.id",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        assert_eq!(rows, OBJECTS * (hour + 1));
        assert_eq!(ocm, 0);
        if round == "repeat" {
            assert_eq!(bytes, previous);
            assert_eq!(before, db.total_changes());
        }
        // A unique filesystem event fences preceding temporary-file notifications.
        let marker = format!("barrier-{round}");
        fs::write(dir.join(&marker), [])?;
        let mut seen = BTreeSet::new();
        loop {
            let event = rx.recv_timeout(Duration::from_secs(3))??;
            assert!(!event.need_rescan(), "incomplete file observations");
            let mut reached = false;
            for path in event.paths {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or("unexpected file event")?;
                if name == marker {
                    reached = true;
                } else if !matches!(
                    name,
                    "barrier-initial" | "barrier-repeat" | "barrier-update"
                ) {
                    assert!(allowed(name), "unexpected transient {name}");
                    seen.insert(name.to_owned());
                }
            }
            if reached {
                break;
            }
            assert!(timer.elapsed().as_millis() < ROUND_MS);
        }
        fs::remove_file(dir.join(marker))?;
        let files = inventory(dir)?;
        let disk = files.values().sum::<u64>();
        let peak = proc_memstat::snapshot()
            .peak_rss
            .ok_or("OS peak RSS unavailable")?;
        let elapsed = timer.elapsed().as_millis();
        println!(
            "{}",
            json!({"round":round,"bodies":rows,"bytes":bytes,"delta":bytes-previous,"coverage_seconds":(end-start)/1000,"files":files,"observed":seen,"disk":disk,"peak_rss":peak,"elapsed_ms":elapsed,"network_bytes":0,"ocm":ocm})
        );
        assert!(peak > 0 && peak <= RSS && elapsed <= ROUND_MS);
        previous = bytes;
    }
    drop(watcher);
    recover(dir, &db)?;
    drop(db);
    tmp.close()?;
    Ok(())
}

#[test]
fn rejected_deliveries_and_rollback() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let mut db = database(dir)?;
    let start = timestamp(EPOCH)?.1;
    let name = "STARLINK-12345";
    let arc = dir.join("STARLINK-12345.itc");
    let list = dir.join("MANIFEST.txt");
    let line = manifest(0, 0, start);
    fs::write(&list, &line)?;
    fs::write(&arc, fixture(0, 0))?;
    for marker in ["ccsds_ocm_vers", "<OCM", "TRAJ_START", "TRAJ_REF_FRAME"] {
        assert!(crate::feeds::upload::detect(&format!("{}\n{marker}", fixture(0, 0))).is_err());
    }
    let delivery = Delivery::read(dir, name)?;
    assert_eq!(delivery.import(&mut db, false)?["status"], "preview");
    assert_eq!(db.total_changes(), 0);
    db.execute_batch("CREATE TRIGGER reject_origin BEFORE INSERT ON itc_origins BEGIN SELECT RAISE(ABORT,'fixture'); END;")?;
    assert!(delivery.import(&mut db, true).is_err());
    for table in [
        "operators",
        "objects",
        "trajectories",
        "trajectory_files",
        "itc_origins",
        "catalog",
        "stream_seq",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))?,
            0
        );
    }
    db.execute_batch("DROP TRIGGER reject_origin")?;
    delivery.import(&mut db, true)?;
    fs::write(
        &arc,
        fixture(0, 0).replacen("2032001000000.000", "2032001000100.000", 1),
    )?;
    assert!(Delivery::read(dir, name).is_err());
    fs::write(&arc, fixture(0, 1))?;
    fs::write(&list, format!("{line}\n{line}"))?;
    assert!(Delivery::read(dir, name).is_err());
    fs::write(&list, line.replace("50001", "50002"))?;
    assert!(Delivery::read(dir, name)?.import(&mut db, true).is_err());
    fs::write(&list, manifest(0, 1, start + REFRESH * 1000))?;
    Delivery::read(dir, name)?.import(&mut db, true)?;
    assert!(delivery.import(&mut db, true).is_err());
    assert_eq!(
        db.query_row("SELECT count(*) FROM trajectory_files", [], |r| r
            .get::<_, i64>(0))?,
        2
    );
    assert!(Delivery::read(dir, "../other").is_err());
    Ok(())
}

#[test]
fn preliminary_catalog_can_be_replaced_by_real_itc() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let mut db = database(dir)?;
    fs::write(
        dir.join("MANIFEST.txt"),
        manifest(0, 0, timestamp(EPOCH)?.1),
    )?;
    fs::write(dir.join("STARLINK-12345.itc"), fixture(0, 0))?;
    let delivery = Delivery::read(dir, "STARLINK-12345")?;
    delivery.import(&mut db, true)?;
    db.execute_batch("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,point_count,uploaded_at,created_at,seq)
        SELECT 'gp',id,operator_id,'catalog','tle','tle',1,'2025-01-01T00:00:00Z','t',2 FROM objects;
        UPDATE catalog SET state_source='tle',trajectory_id='gp';")?;
    db.execute_batch("UPDATE trajectories SET operator_id='foreign' WHERE id='gp'")?;
    assert!(delivery.import(&mut db, true).is_err());
    db.execute_batch(
        "UPDATE trajectories SET operator_id=(SELECT operator_id FROM objects) WHERE id='gp'",
    )?;
    assert_eq!(delivery.import(&mut db, false)?["status"], "preview");
    assert_eq!(delivery.import(&mut db, true)?["status"], "created");
    assert_eq!(
        db.query_row("SELECT group_concat(state_source) FROM catalog", [], |r| {
            r.get::<_, String>(0)
        })?,
        "operator_ephemeris"
    );
    Ok(())
}
