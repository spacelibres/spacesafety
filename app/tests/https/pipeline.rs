//! Exercise real mTLS requests and a separate foreground scheduler, with no
//! direct calls to the screening algorithm or insertion of calculated events.
use super::*;
use std::{thread, time::Instant};

pub(super) struct Scheduler(Child);
impl Drop for Scheduler {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub(super) fn scheduler(path: &Path, args: &[&str]) -> Scheduler {
    Scheduler(
        Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .env("SPACE_SAFETY_DB", path)
            .arg("scheduler")
            .args(args)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    )
}
pub(super) fn wait_for(mut ready: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(15);
    while !ready() {
        assert!(Instant::now() < until, "screening timeout");
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "requires SS_TEST_PKI"]
fn upload_to_event_and_recover() {
    let pki = PathBuf::from(std::env::var_os("SS_TEST_PKI").unwrap());
    let path = std::env::temp_dir().join(format!(
        "ss-pipeline-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::File::create_new(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL;
        CREATE TABLE credentials(id TEXT PRIMARY KEY,operator_id TEXT NOT NULL,fingerprint TEXT NOT NULL,revoked_at TEXT,last_seen_at TEXT);
        CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT NOT NULL);
        CREATE TABLE itc_origins(trajectory_id TEXT PRIMARY KEY,norad_id INTEGER);
        CREATE TABLE pagination_tokens(token TEXT PRIMARY KEY,stream TEXT NOT NULL,cursor INTEGER NOT NULL,page_boundary TEXT,
            filter_hash TEXT NOT NULL,created_at TEXT NOT NULL,last_used_at TEXT NOT NULL);
        INSERT INTO operators(id,name,max_objects,created_at,updated_at) VALUES('a','A',1,'t','t'),('b','B',1,'t','t');").unwrap();
    let fp = format!(
        "{:x}",
        Sha256::digest(
            CertificateDer::from_pem_file(pki.join("client.crt"))
                .unwrap()
                .as_ref()
        )
    );
    db.execute(
        "INSERT INTO credentials VALUES('key','a',?1,NULL,NULL)",
        [fp],
    )
    .unwrap();
    let server = start(&path, &pki, true, 600);
    let get = |path: &str, code| -> Value {
        serde_json::from_str(&request(&server, &pki, true, path, None, code).1).unwrap()
    };
    let progress = |id: &str| get(&format!("trajectory/{id}/screening"), 200);
    let upload = |object: &str, kind: &str, file: &str, jobs: u32| {
        let data = json!({"object_id":object,"upload_type":kind,"file":file}).to_string();
        let (header, raw) = request(&server, &pki, true, "trajectory", Some(&data), 201);
        assert!(header.contains(&format!("x-screening-jobs-queued: {jobs}")));
        serde_json::from_str::<Value>(&raw).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let day: String = db
        .query_row("SELECT strftime('%Y/%m/%d','now','+1 day')", [], |r| {
            r.get(0)
        })
        .unwrap();
    let fixed: String = (0..6)
        .map(|n| format!("{day} 00:0{n}:00.000 6900 0 0 0 0 7\n"))
        .collect();
    let crossing: String = (0..6)
        .map(|n| format!("{day} 00:0{n}:00.000 6900.01 {} 0 0 0.1 7\n", 6 * n - 15))
        .collect();
    let create = |name: &str, can_move: bool| -> String {
        let payload =
            json!({"object_name":name,"hard_body_radius":1,"maneuverability":can_move}).to_string();
        serde_json::from_str(&request(&server, &pki, true, "object", Some(&payload), 201).1)
            .unwrap()
    };
    let x = create("X", true);
    let first = upload(&x, "definitive", &fixed, 0);
    assert_eq!(progress(&first)["state"], "no_jobs");
    assert!(progress(&first)["cdms"].is_null());
    db.execute_batch("UPDATE credentials SET operator_id='b'")
        .unwrap();
    get(&format!("trajectory/{first}/screening"), 404);
    let y = create("Y", false);
    let id = upload(&y, "definitive", &crossing, 1);
    let pending = progress(&id);
    assert_eq!(pending["state"], "queued");
    assert!(pending["cdms"].is_null());
    let mut worker = scheduler(&path, &["start", "--apply"]);
    wait_for(|| progress(&id)["state"] == "completed");
    let result = progress(&id);
    assert_eq!(result["jobs"]["completed"], 1);
    assert_eq!(result["cdms"], json!({"total":1,"unknown_pc":1}));
    let events = get("event", 200);
    assert_eq!(events["result"].as_array().unwrap().len(), 1);
    let eid = events["result"][0]["id"].as_str().unwrap();
    let event = get(&format!("/api/v2/event/{eid}"), 200);
    let cdm = &event["cdms"][0];
    assert_eq!(cdm["trajectory1_id"], id);
    assert_eq!(cdm["trajectory2_id"], first);
    let cid = cdm["id"].as_str().unwrap();
    let file = request(&server, &pki, true, &format!("cdm/{cid}"), None, 200).1;
    assert_eq!(cdm["file"], file);
    let message: Value = serde_json::from_str(&file).unwrap();
    assert!(message["COLLISION_PROBABILITY"].is_null());
    assert_eq!(message["MESSAGE_ID"], cid);
    assert_eq!(get(&format!("cdm/{cid}/metadata"), 200)["event_id"], eid);
    let far = upload(&y, "definitive", &fixed.replace("6900", "7000"), 1);
    wait_for(|| progress(&far)["state"] == "completed");
    assert_eq!(progress(&far)["cdms"], json!({"total":0,"unknown_pc":0}));
    let private = upload(&y, "hypothetical", &crossing, 1);
    wait_for(|| progress(&private)["state"] == "completed");
    assert_eq!(progress(&private)["cdms"]["total"], 1);
    assert_eq!(
        get(&format!("/api/v2/event/{eid}"), 200)["cdms"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    db.execute_batch("UPDATE credentials SET operator_id='a'")
        .unwrap();
    get(&format!("trajectory/{private}/screening"), 404);
    get(&format!("/api/v2/trajectory/{private}/cdms"), 404);
    db.execute_batch("UPDATE credentials SET operator_id='b'")
        .unwrap();
    db.execute(
        "UPDATE trajectory_files SET file_text='broken' WHERE trajectory_id=?1",
        [&first],
    )
    .unwrap();
    let blocked = upload(&y, "definitive", &crossing, 1);
    wait_for(|| worker.0.try_wait().unwrap().is_some());
    assert!(!worker.0.wait().unwrap().success());
    let error = progress(&blocked);
    assert_eq!(error["state"], "blocked");
    assert_eq!(error["fault"]["reason"], "input_unavailable");
    assert!(error["cdms"].is_null());
    assert!(!error.to_string().contains(&first));
    let behind = upload(&y, "hypothetical", &crossing, 1);
    assert_eq!(
        progress(&behind)["fault"],
        json!({"reason":"scheduler_paused"})
    );
    let generation: String = db
        .query_row("SELECT generation FROM ss_scheduler", [], |r| r.get(0))
        .unwrap();
    db.execute(
        "UPDATE trajectory_files SET file_text=?1 WHERE trajectory_id=?2",
        [&fixed, &first],
    )
    .unwrap();
    let mut resumed = scheduler(&path, &["resume", "--apply", &generation]);
    wait_for(|| progress(&behind)["state"] == "completed");
    let recovered = progress(&blocked);
    assert_eq!(recovered["state"], "completed");
    assert!(recovered["fault"].is_null());
    assert_eq!(recovered["cdms"]["total"], 1);
    let new_generation: String = db
        .query_row("SELECT generation FROM ss_scheduler", [], |r| r.get(0))
        .unwrap();
    assert!(
        scheduler(&path, &["release", "--apply", &new_generation])
            .0
            .wait()
            .unwrap()
            .success()
    );
    wait_for(|| resumed.0.try_wait().unwrap().is_some());
    assert!(resumed.0.wait().unwrap().success());
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM screening_jobs WHERE attempts!=1 OR status!='completed'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    drop(server);
    drop(db);
    std::fs::remove_file(path).unwrap();
}
