#![cfg(feature = "worker")]
#[path = "../src/screening_schema.rs"]
mod schema;
use rusqlite::Connection;
use serde_json::Value;
use std::{fs, process::Command};

fn fixture() -> (Connection, std::path::PathBuf) {
    // Parallel tests may see the same Windows system clock tick.
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let file = std::env::temp_dir().join(format!(
        "ss-handoff-{}-{}-{}.sqlite",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::File::create_new(&file).unwrap();
    let db = Connection::open(&file).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL;
        CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT);
        CREATE TABLE itc_origins(trajectory_id TEXT,norad_id INTEGER);
        INSERT INTO operators(id,name,created_at,updated_at) VALUES('op','test','t','t');
        INSERT INTO objects(id,operator_id,object_name,hard_body_radius,maneuverability,created_at,updated_at)
        VALUES('x','op','X',1,0,'t','t'),('y','op','Y',1,1,'t','t');
        INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,
            start_at,end_at,point_count,uploaded_at,created_at,seq)
        SELECT id,id,'op','definitive','operator_ephemeris','utc','2025-01-01T00:00:00Z','2025-01-01T00:05:00Z',6,'t','t',rowid FROM objects;
        INSERT INTO screening_jobs(id,trajectory_id,against_trajectory_id,created_at,seq)
        VALUES('one','x','y','t',1),('two','y','x','t',2);").unwrap();
    let track = |x| {
        (0..6)
            .map(|n| format!("2025/01/01 00:0{n}:00.000 {x} 0 0 0 0 7\n"))
            .collect::<String>()
    };
    db.execute(
        "INSERT INTO trajectory_files VALUES('x',?1),('y',?2)",
        [track(6900), track(7000)],
    )
    .unwrap();
    (db, file)
}

#[test]
fn only_one_process_can_commit_the_confirmed_head() {
    let (db, file) = fixture();
    let cmd = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_spacesafety"));
        c.env("SPACE_SAFETY_DB", &file).arg("screen-next");
        c
    };
    let preview = cmd().output().unwrap();
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let v: Value = serde_json::from_slice(&preview.stdout).unwrap();
    let key = v["result"]["confirmation"].as_str().unwrap();
    assert_eq!(v["result"]["job_id"], "one");
    let apply = || {
        cmd()
            .args(["--apply", key])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let children = [apply(), apply()];
    assert_eq!(
        children
            .into_iter()
            .map(|mut c| c.wait().unwrap())
            .filter(|s| s.success())
            .count(),
        1
    );
    let state = |id: &str| {
        db.query_row(
            "SELECT status,attempts FROM screening_jobs WHERE id=?1",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .unwrap()
    };
    assert_eq!(state("one"), ("completed".to_string(), 1));
    assert_eq!(state("two"), ("pending".to_string(), 0));
    drop(db);
    fs::remove_file(file).unwrap();
}

use std::{
    path::Path,
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

fn cli(file: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_spacesafety"));
    c.env("SPACE_SAFETY_DB", file).arg("scheduler");
    c
}
fn status(file: &Path) -> Value {
    let out = cli(file).arg("status").output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone()
}
fn wait_for(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(12);
    while !done() {
        assert!(Instant::now() < deadline, "scheduler state timed out");
        thread::sleep(Duration::from_millis(50));
    }
}
struct Watch(Child);
impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Watch {
    fn launch(path: &Path, args: &[&str]) -> Self {
        Self(cli(path).args(args).stdout(Stdio::null()).spawn().unwrap())
    }
    fn expect_exit(&mut self, success: bool) {
        wait_for(|| self.0.try_wait().unwrap().is_some());
        assert_eq!(self.0.wait().unwrap().success(), success);
    }
}

#[test]
fn persistent_routing_restart_and_return() {
    let (db, file) = fixture();
    let legacy =
        "UPDATE screening_jobs SET status='dispatched',attempts=attempts+1,worker_id='legacy'
        WHERE id IN (SELECT id FROM screening_jobs WHERE status='pending' ORDER BY seq LIMIT 1)";
    let start = ["start", "--apply"];
    assert_eq!(status(&file)["routing"], "legacy");
    assert_eq!(db.execute(legacy, []).unwrap(), 1);
    Watch::launch(&file, &start).expect_exit(false);
    assert_eq!(status(&file)["owner"], Value::Null);
    db.execute_batch(
        "UPDATE screening_jobs SET status='pending',worker_id=NULL WHERE status='dispatched'",
    )
    .unwrap();
    let mut first = Watch::launch(&file, &start);
    wait_for(|| status(&file)["owner"]["completed"] == 2);
    let g = status(&file)["owner"]["generation"]
        .as_str()
        .unwrap()
        .to_owned();
    Watch::launch(&file, &start).expect_exit(false);
    let add = |id: &str, n: i64| {
        db.execute(
            "INSERT INTO screening_jobs(id,trajectory_id,against_trajectory_id,created_at,seq)
        VALUES(?1,'x','y','t',?2)",
            rusqlite::params![id, n],
        )
        .unwrap()
    };
    add("live", 3);
    wait_for(|| status(&file)["owner"]["completed"] == 3);
    first.0.kill().unwrap();
    first.expect_exit(false);
    add("after", 4);
    assert_eq!(db.execute(legacy, []).unwrap(), 0);
    assert_eq!(status(&file)["rust_pending"], 1);
    assert!(
        !Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .env("SPACE_SAFETY_DB", &file)
            .arg("screen-next")
            .output()
            .unwrap()
            .status
            .success()
    );
    let mut second = Watch::launch(&file, &["resume", "--apply", &g]);
    wait_for(|| status(&file)["owner"]["completed"] == 1);
    let g2 = status(&file)["owner"]["generation"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(g, g2);
    Watch::launch(&file, &["release", "--apply", &g]).expect_exit(false);
    Watch::launch(&file, &["resume", "--apply", &g]).expect_exit(false);
    let mut third = Watch::launch(&file, &["resume", "--apply", &g2]);
    second.expect_exit(true);
    let g3 = status(&file)["owner"]["generation"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(g2, g3);
    db.execute_batch("UPDATE trajectory_files SET file_text='' WHERE trajectory_id='y'")
        .unwrap();
    add("broken", 5);
    third.expect_exit(false);
    let pending = status(&file);
    assert_eq!(pending["fault"]["job_id"], "broken");
    assert_eq!(pending["fault"]["reason"], "input_unavailable");
    assert_eq!(pending["rust_pending"], 1);
    assert_eq!(pending["failed"], 0);
    assert_eq!(db.execute(legacy, []).unwrap(), 0);
    assert_eq!(
        db.query_row(
            "SELECT attempts FROM screening_jobs WHERE id='broken'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    Watch::launch(&file, &["release", "--apply", &g3]).expect_exit(true);
    let released = status(&file);
    assert!(released["fault"].is_null());
    assert_eq!(released["routing"], "legacy");
    assert_eq!(released["legacy_pending"], 1);
    assert_eq!(db.execute(legacy, []).unwrap(), 1);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name LIKE 'ss_scheduler%'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    drop(db);
    fs::remove_file(file).unwrap();
}
