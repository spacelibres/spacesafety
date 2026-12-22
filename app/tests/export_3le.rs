use rusqlite::{Connection, params};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn pair(id: u32) -> String {
    let checksum = |s: String| {
        let sum = s
            .bytes()
            .map(|b| {
                if b.is_ascii_digit() {
                    u32::from(b - b'0')
                } else {
                    u32::from(b == b'-')
                }
            })
            .sum::<u32>();
        format!("{s}{}", sum % 10)
    };
    let a = checksum(format!(
        "1 {id:05}U 58002B   00179.78495062  .00000023  00000-0  28098-4 0  475"
    ));
    let b = checksum(format!(
        "2 {id:05}  34.2682 348.7242 1859667 331.7664  19.3264 10.8241915741366"
    ));
    format!("{a}\n{b}\n")
}

fn setup(dir: &Path, split: bool) -> Connection {
    fs::create_dir(dir.join("data")).unwrap();
    let base = if split {
        "data/spacesafety-base.sqlite"
    } else {
        "data/spacesafety.sqlite"
    };
    let db = Connection::open(dir.join(base)).unwrap();
    db.execute_batch(
        "CREATE TABLE trajectories(id TEXT PRIMARY KEY,state_source TEXT,file_format TEXT);
        CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT);
        INSERT INTO trajectories VALUES('ignored','operator_ephemeris','oem')",
    )
    .unwrap();
    if split {
        let path = dir.join("data/spacesafety-orbits.sqlite");
        db.execute("ATTACH DATABASE ?1 AS other", [path.to_str().unwrap()])
            .unwrap();
        db.execute_batch(
            "CREATE TABLE other.trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT)",
        )
        .unwrap();
    }
    db
}

fn invoke(dir: &Path, split: bool, args: &[&str], success: bool) -> Value {
    invoke_command(dir, split, "export-3le", args, success)
}

fn invoke_command(dir: &Path, split: bool, command: &str, args: &[&str], success: bool) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_spacesafety"));
    cmd.current_dir(dir).arg(command).args(args);
    for key in [
        "SPACE_SAFETY_DB",
        "SPACE_SAFETY_BASE_DB",
        "SPACE_SAFETY_ORBIT_DB",
        "SPACE_SAFETY_DATA_DIR",
    ] {
        cmd.env_remove(key);
    }
    if split {
        cmd.env("SPACE_SAFETY_DATA_DIR", "data");
    }
    let out = cmd.output().unwrap();
    assert_eq!(
        out.status.success(),
        success,
        "{:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    if !success {
        assert!(!String::from_utf8_lossy(&out.stderr).contains("PRIVATE"));
        return Value::Null;
    }
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone()
}

#[test]
fn ordered_pairs_keep_names_duplicates_and_bytes() {
    for split in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let db = setup(dir, split);
        let table = if split {
            "other.trajectory_files"
        } else {
            "trajectory_files"
        };
        for (id, text) in [
            (
                "z",
                format!("   NAME   \r\n{}", pair(42).replace('\n', "\r\n")),
            ),
            ("a", pair(5)),
            ("b", format!("\n0 SECOND\n\n{}", pair(42))),
        ] {
            db.execute("INSERT INTO trajectories VALUES(?1,'tle','tle')", [id])
                .unwrap();
            db.execute(
                &format!("INSERT INTO {table} VALUES(?1,?2)"),
                params![id, text],
            )
            .unwrap();
        }
        let out = dir.join("data/starlink-3le.txt");
        let report = invoke(dir, split, &["--check"], true);
        assert_eq!(report["count"], 3);
        assert_eq!(report["first_norad"], 5);
        assert_eq!(report["last_norad"], 42);
        assert!(!out.exists());
        let expected = format!(
            "0 00005\n{}NAME\n{}0 SECOND\n{}",
            pair(5),
            pair(42),
            pair(42)
        );
        invoke(dir, split, &[], true);
        assert_eq!(fs::read_to_string(out).unwrap(), expected);
        fs::write(dir.join("chosen.txt"), "previous").unwrap();
        invoke(dir, split, &["--out", "chosen.txt"], true);
        assert_eq!(
            fs::read_to_string(dir.join("chosen.txt")).unwrap(),
            expected
        );
        if split {
            invoke(
                dir,
                true,
                &["--out", "data/spacesafety-orbits.sqlite"],
                false,
            );
        }
    }
}

#[test]
fn invalid_or_missing_never_replaces_existing_output() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let db = setup(dir, false);
    let out = dir.join("old.txt");
    fs::write(&out, "preserved").unwrap();
    let fails = || {
        invoke(dir, false, &["--out", "old.txt"], false);
        assert_eq!(fs::read_to_string(&out).unwrap(), "preserved");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    };
    fails();
    db.execute_batch("INSERT INTO trajectories VALUES('a','tle','tle')")
        .unwrap();
    fails();
    for invalid in [
        pair(5).replace("4753", "4754"),
        format!("PRIVATE\n{}extra", pair(5)),
        format!("bad\0title\n{}", pair(5)),
        pair(5).replace("2 00005", "2 00006"),
        "x".repeat(4097),
    ] {
        db.execute(
            "INSERT OR REPLACE INTO trajectory_files VALUES('a',?1)",
            [invalid],
        )
        .unwrap();
        fails();
    }
    db.execute("UPDATE trajectory_files SET file_text=?1", [pair(5)])
        .unwrap();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        invoke(
            dir,
            false,
            &["--out", &format!("data/spacesafety.sqlite{suffix}")],
            false,
        );
    }
    invoke(dir, false, &["--out"], false);
    invoke(dir, false, &["--check", "--out", "old.txt"], false);
    invoke(dir, false, &["--out", "data"], false);
    invoke(dir, false, &["--check"], true);
    db.execute(
        "UPDATE trajectories SET file_format='other' WHERE id='a'",
        [],
    )
    .unwrap();
    fails();
}

#[test]
fn large_sample_is_complete_and_sorted() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut db = setup(dir, false);
    let tx = db.transaction().unwrap();
    {
        let mut meta = tx
            .prepare("INSERT INTO trajectories VALUES(?1,'tle','tle')")
            .unwrap();
        let mut files = tx
            .prepare("INSERT INTO trajectory_files VALUES(?1,?2)")
            .unwrap();
        for i in (1..=32791).rev() {
            meta.execute([i]).unwrap();
            files.execute(params![i, pair(i)]).unwrap();
        }
    }
    tx.commit().unwrap();
    assert_eq!(invoke(dir, false, &[], true)["count"], 32791);
    use std::io::{BufRead, BufReader};
    let mut lines =
        BufReader::new(fs::File::open(dir.join("data/starlink-3le.txt")).unwrap()).lines();
    for i in 1..=32791 {
        assert_eq!(lines.next().unwrap().unwrap(), format!("0 {i:05}"));
        for expected in pair(i).lines() {
            assert_eq!(lines.next().unwrap().unwrap(), expected);
        }
    }
    assert!(lines.next().is_none());
}

#[test]
fn protected_snapshot_is_explicit_and_never_synthesizes_lines() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let db = setup(dir, false);
    db.execute_batch("CREATE TABLE space_track_gp(norad_id INTEGER PRIMARY KEY,name TEXT NOT NULL,line1 TEXT NOT NULL,line2 TEXT NOT NULL);
        INSERT INTO space_track_gp VALUES(100001,'no raw pair','','');").unwrap();
    let body = pair(5);
    let mut lines = body.lines();
    db.execute(
        "INSERT INTO space_track_gp VALUES(5,'SIMULATED',?,?)",
        params![lines.next().unwrap(), lines.next().unwrap()],
    )
    .unwrap();
    invoke(dir, false, &["--check"], false);
    invoke(dir, false, &["--source", "space-track"], false);
    let check = ["--source", "space-track", "--check"];
    let report = invoke(dir, false, &check, true);
    assert_eq!(report["count"], 1);
    assert_eq!(report["tle_unavailable"], 1);
    assert_eq!(report["source"], "space-track");
    assert!(!dir.join("data/starlink-3le.txt").exists());
    let export = ["--source", "space-track", "--out", "raw.txt"];
    invoke(dir, false, &export, true);
    let out = dir.join("raw.txt");
    assert_eq!(
        fs::read_to_string(&out).unwrap(),
        format!("0 SIMULATED\n{body}")
    );
    db.execute("UPDATE space_track_gp SET norad_id=7 WHERE norad_id=5", [])
        .unwrap();
    invoke(dir, false, &export, false);
    db.execute(
        "UPDATE space_track_gp SET norad_id=5,line2='' WHERE norad_id=7",
        [],
    )
    .unwrap();
    invoke(dir, false, &export, false);
    assert_eq!(
        fs::read_to_string(out).unwrap(),
        format!("0 SIMULATED\n{body}")
    );
}

#[test]
fn ingest_to_export_round_trip_in_both_db_layouts() {
    for split in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let db = setup(dir, split);
        db.execute_batch("DROP TABLE trajectories;
            CREATE TABLE trajectories(id TEXT PRIMARY KEY,object_id TEXT,operator_id TEXT,upload_type TEXT,state_source TEXT,file_format TEXT,start_at TEXT,end_at TEXT,point_count INTEGER,uploaded_at TEXT,created_at TEXT,seq INTEGER,has_covariance INTEGER);
            CREATE TABLE objects(id TEXT PRIMARY KEY,operator_id TEXT,norad_id INTEGER);
            CREATE TABLE stream_seq(name TEXT PRIMARY KEY,value INTEGER);
            INSERT INTO objects VALUES('first','op',10),('second','op',5);").unwrap();
        let path = dir.join("data/archive/space-track-gp/day");
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("input.tle"),
            format!("0 TEST 10\n{}0 TEST 5\n{}", pair(10), pair(5)),
        )
        .unwrap();
        let run = |args: &[&str]| invoke_command(dir, split, "ingest-tle", args, true);
        assert_eq!(run(&["--check", "--limit", "1"])["created"], 1);
        assert_eq!(
            db.query_row("SELECT count(*) FROM trajectories", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(run(&[])["created"], 2);
        assert_eq!(run(&[])["unchanged"], 2);
        assert_eq!(invoke(dir, split, &["--out", "out.tle"], true)["count"], 2);
        assert_eq!(
            fs::read_to_string(dir.join("out.tle")).unwrap(),
            format!("0 TEST 5\n{}0 TEST 10\n{}", pair(5), pair(10))
        );
        if split {
            assert_eq!(
                db.query_row("SELECT count(*) FROM main.trajectory_files", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
    }
}
