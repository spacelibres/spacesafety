// Admission and enqueue tests.
use super::*;
use crate::feeds::tests::fixture;
const NOW: i64 = 1_735_689_600_000;
const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const C: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";

fn init(db: &Connection) {
    db.execute_batch(crate::screening_schema::SCHEMA).unwrap();
    db.execute_batch("CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT NOT NULL);
        CREATE TABLE itc_origins(trajectory_id TEXT PRIMARY KEY,norad_id INTEGER);
        INSERT INTO operators(id,name,created_at,updated_at) VALUES('op','test','t','t');
        INSERT INTO objects(id,operator_id,object_name,hard_body_radius,maneuverability,created_at,updated_at)
        VALUES('x','op','X',1,0,'t','t'),('y','op','Y',2,1,'t','t'),('z','op','Z',2,0,'t','t');").unwrap();
}
fn db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    init(&db);
    db
}
fn payload(obj: &str) -> Value {
    json!({"object_id":obj,"file":fixture("utc"),"upload_type":"definitive"})
}
fn submit(db: &mut Connection, v: &Value, id: &str) -> Result<Value> {
    Upload::parse("op", v)?.submit(db, Some(id), NOW)
}
fn scalar(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn admission_and_byte_exact_roundtrip() {
    for format in ["utc", "nasa", "jspoc", "itc", "oem"] {
        let mut db = db();
        let mut v = payload("x");
        let raw = fixture(format).replace('\n', "\r\n");
        v["file"] = json!(raw);
        let preview = Upload::parse("op", &v)
            .unwrap()
            .submit(&mut db, None, NOW)
            .unwrap();
        assert_eq!(preview["format"], format);
        assert_eq!(scalar(&db, "SELECT count(*) FROM trajectories"), 0);
        let first = submit(&mut db, &v, A).unwrap();
        assert_eq!(first["jobs"], 0);
        assert_eq!(submit(&mut db, &v, A).unwrap()["status"], "existing");
        assert_eq!(crate::feeds::load(&db, A, "x").unwrap().samples.len(), 6);
        let file: String = db
            .query_row("SELECT file_text FROM trajectory_files", [], |r| r.get(0))
            .unwrap();
        assert_eq!(raw, file);
        assert_eq!(scalar(&db, "SELECT count(*) FROM trajectories"), 1);
        assert_eq!(
            scalar(
                &db,
                "SELECT value FROM stream_seq WHERE name='trajectories'"
            ),
            1
        );
    }
}

#[test]
fn invalid_submissions_write_nothing() {
    let mut db = db();
    let v = payload("x");
    assert!(
        Upload::parse("other", &v)
            .unwrap()
            .submit(&mut db, Some(A), NOW)
            .is_err()
    );
    assert!(
        Upload::parse("op", &v)
            .unwrap()
            .submit(&mut db, Some(A), NOW + 86_700_001)
            .is_err()
    );
    assert!(submit(&mut db, &v, "wrong").is_err());
    for (field, bad) in [
        ("upload_type", json!("bad")),
        ("auto_relinquish_pc_threshold", json!(1.1)),
        ("state_source", Value::Null),
        ("file", json!(fixture("ocm"))),
        (
            "file",
            json!(format!("comment cCsDs_OcM_vErS\n{}", fixture("utc"))),
        ),
        ("file", json!(fixture("itc").replace("1 0 2", "0 0 2"))),
        ("file", json!(fixture("utc").replace("6900", "6100"))),
        ("file", json!(fixture("utc").replace("0 0 7", "0 0 71"))),
        ("file", json!("a".repeat(MAX_FILE + 1))),
    ] {
        let mut bad_v = v.clone();
        bad_v[field] = bad;
        assert!(submit(&mut db, &bad_v, A).is_err(), "{field}");
    }
    assert_eq!(scalar(&db, "SELECT count(*) FROM trajectory_files"), 0);
    assert_eq!(scalar(&db, "SELECT count(*) FROM stream_seq"), 0);
}

#[test]
fn ranked_partners_and_atomic_rollback() {
    let mut db = db();
    let mut optical = payload("y");
    optical["state_source"] = json!("spacex_optical");
    submit(&mut db, &optical, A).unwrap();
    let mut candidate = payload("y");
    candidate["upload_type"] = json!("candidate");
    candidate["auto_relinquish_pc_threshold"] = json!(0.01);
    assert_eq!(submit(&mut db, &candidate, B).unwrap()["queued"], 0);
    let mut v = payload("x");
    v["upload_type"] = json!("hypothetical");
    db.execute_batch("CREATE TRIGGER stop_job AFTER INSERT ON screening_jobs BEGIN SELECT RAISE(ABORT,'full'); END;").unwrap();
    assert!(submit(&mut db, &v, C).is_err());
    assert_eq!(scalar(&db, "SELECT count(*) FROM trajectory_files"), 2);
    assert_eq!(
        scalar(
            &db,
            "SELECT value FROM stream_seq WHERE name='trajectories'"
        ),
        2
    );
    assert_eq!(scalar(&db, "SELECT count(*) FROM screening_jobs"), 0);
    db.execute_batch("DROP TRIGGER stop_job;").unwrap();
    assert_eq!(submit(&mut db, &v, C).unwrap()["queued"], 1);
    assert_eq!(submit(&mut db, &v, C).unwrap()["queued"], 0);
    assert_eq!(
        scalar(&db, "SELECT count(*) FROM catalog WHERE object_id='x'"),
        0
    );
    let partner:String=db.query_row("SELECT against_trajectory_id FROM screening_jobs WHERE seq=1 AND status='pending' AND attempts=0",[],|r|r.get(0)).unwrap();
    assert_eq!(partner, B);
    assert!(submit(&mut db, &payload("x"), C).is_err());
    db.execute_batch("UPDATE trajectories SET upload_type='definitive',screened_status='candidate_to_definitive' WHERE upload_type='candidate';").unwrap();
    assert_eq!(
        submit(&mut db, &candidate, B).unwrap()["status"],
        "existing"
    );
    db.execute_batch("UPDATE objects SET operator_id='other' WHERE id='y';")
        .unwrap();
    let id = store::uuid(&db).unwrap();
    assert!(submit(&mut db, &payload("z"), &id).is_err());
}

#[test]
fn simultaneous_retry_creates_one_job() {
    let path = std::env::temp_dir().join(format!("{}.sqlite", store::uuid(&db()).unwrap()));
    let mut db = Connection::open(&path).unwrap();
    init(&db);
    submit(&mut db, &payload("x"), A).unwrap();
    let barrier = std::sync::Barrier::new(2);
    let mut results = std::thread::scope(|scope| {
        let run = || {
            let mut db = Connection::open(&path).unwrap();
            barrier.wait();
            submit(&mut db, &payload("y"), B).unwrap()["queued"]
                .as_i64()
                .unwrap()
        };
        let a = scope.spawn(run);
        let b = scope.spawn(run);
        [a.join().unwrap(), b.join().unwrap()]
    });
    results.sort();
    assert_eq!(results, [0, 1]);
    assert_eq!(submit(&mut db, &payload("z"), C).unwrap()["jobs"], 2);
    assert_eq!(
        scalar(
            &db,
            "SELECT count(DISTINCT seq) FROM screening_jobs WHERE seq BETWEEN 1 AND 3"
        ),
        3
    );
    assert_eq!(scalar(&db, "SELECT count(*) FROM trajectories"), 3);
    drop(db);
    std::fs::remove_file(path).unwrap();
}

#[cfg(feature = "worker")]
pub(crate) fn queued() -> Connection {
    let mut db = db();
    submit(&mut db, &payload("x"), A).unwrap();
    let mut y = payload("y");
    y["file"] = json!(fixture("oem").replace("6900", "7100"));
    submit(&mut db, &y, B).unwrap();
    db
}

#[test]
fn stale_reference_and_failed_catalog_update_never_publish() {
    let mut db = db();
    submit(&mut db, &payload("x"), A).unwrap();
    let v = payload("x");
    assert!(
        Upload::parse("op", &v)
            .unwrap()
            .submit(&mut db, Some(B), NOW - 10)
            .is_err()
    );
    db.execute_batch("CREATE TRIGGER stop_catalog BEFORE UPDATE ON catalog BEGIN SELECT RAISE(ABORT,'full'); END;").unwrap();
    assert!(submit(&mut db, &v, B).is_err());
    assert_eq!(scalar(&db, "SELECT count(*) FROM trajectories"), 1);
    assert_eq!(scalar(&db, "SELECT count(*) FROM trajectory_files"), 1);
    assert_eq!(
        scalar(
            &db,
            "SELECT value FROM stream_seq WHERE name='trajectories'"
        ),
        1
    );
}

#[test]
fn preliminary_partners_do_not_block_or_spawn_screening_jobs() -> Result<()> {
    let mut db = db();
    db.execute_batch("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,point_count,uploaded_at,created_at,seq)
        VALUES('gp','y','op','catalog','tle','tle',1,'2025-01-01T00:00:00Z','t',1);
        INSERT INTO catalog VALUES('y','tle','gp','t')")?;
    assert_eq!(submit(&mut db, &payload("x"), A)?["jobs"], 0);
    let preview = Upload::parse("op", &payload("z"))?.submit(&mut db, None, NOW)?;
    assert_eq!(preview["jobs"], 1);
    assert_eq!(preview["preliminary_only"], 1);
    let mut automatic = payload("z");
    automatic["upload_type"] = json!("candidate");
    automatic["auto_relinquish_pc_threshold"] = json!(0.01);
    assert!(submit(&mut db, &automatic, B).is_err());
    assert_eq!(submit(&mut db, &payload("z"), B)?["queued"], 1);
    assert_eq!(
        scalar(
            &db,
            "SELECT count(*) FROM screening_jobs WHERE against_trajectory_id='gp'"
        ),
        0
    );
    db.execute_batch("UPDATE trajectories SET operator_id='foreign' WHERE id='gp'")?;
    assert!(submit(&mut db, &payload("z"), C).is_err());
    Ok(())
}
