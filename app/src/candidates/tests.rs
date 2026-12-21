use super::*;
use crate::screening_schema as schema;

fn setup(db: &Connection) {
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch("INSERT INTO objects(id,operator_id,object_name,hard_body_radius,maneuverability,created_at,updated_at)
        VALUES('o','op','test',1,0,'t','t'),('p','op','partner',1,1,'t','t');
        INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,screened_status,file_format,
        start_at,end_at,uploaded_at,created_at,auto_relinquish_pc_threshold,seq)
        VALUES('b','p','op','definitive','s','screened','itc','2025-01-01T00:00:00Z','2025-01-01T01:00:00Z',
        '2025-01-01T00:00:00Z','t',NULL,1);").unwrap();
    add(db, "a", "s", 2);
}

fn add(db: &Connection, id: &str, source: &str, seq: i64) {
    db.execute("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,screened_status,file_format,
        start_at,end_at,uploaded_at,created_at,auto_relinquish_pc_threshold,seq)
        VALUES(?1,'o','op','candidate',?2,'screened','itc','2025-01-01T00:30:00Z','2025-01-01T01:30:00Z',
        '2025-01-01T00:00:00Z','t',0.01,?3)",params![id,source,seq]).unwrap();
    db.execute(
        "INSERT INTO screening_jobs(id,trajectory_id,against_trajectory_id,status,created_at,seq)
        VALUES(?1,?1,'b','completed','t',?2)",
        params![id, seq],
    )
    .unwrap();
}

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    setup(&db);
    db
}

fn cdm(db: &Connection, id: &str, pc: Option<f64>, reverse: bool, active: bool) {
    let (x, y) = if reverse { ("b", "a") } else { ("a", "b") };
    db.execute("INSERT INTO cdms(id,created_at,is_active,trajectory1_id,trajectory1_source,object1_id,object1_name,operator1_id,operator1_name,
        trajectory2_id,trajectory2_source,object2_id,object2_name,operator2_id,operator2_name,probability_of_collision,tca_gps_nanos,file_json,seq)
        VALUES(?1,'t',?2,?3,'s','o','o','op','op',?4,'s','p','p','op','op',?5,'1','{}',1)",
        params![id,active,x,y,pc]).unwrap();
}

#[test]
fn inactive_and_reverse_predictions_count() {
    for (pc, expected) in [
        (None, "unknown_or_invalid_pc"),
        (Some(-0.1), "unknown_or_invalid_pc"),
        (Some(f64::INFINITY), "unknown_or_invalid_pc"),
        (Some(0.011), "pc_above_threshold"),
        (Some(0.01), "eligible"),
    ] {
        let mut db = fixture();
        cdm(&db, "old", pc, true, false);
        cdm(&db, "new", Some(0.), false, true);
        let report = sweep(&mut db, true).unwrap();
        assert_eq!(report["examples"][0]["historical_cdms"], 2);
        assert_eq!(report["examples"][0]["decision"], expected);
        assert_eq!(report["promoted"], i64::from(expected == "eligible"));
    }
}

#[test]
fn rejects_incomplete_or_ambiguous_history() {
    for (sql, reason) in [
        ("DELETE FROM screening_jobs", "no_primary_jobs"),
        (
            "UPDATE screening_jobs SET status='failed'",
            "unfinished_jobs",
        ),
        (
            "UPDATE screening_jobs SET against_trajectory_id=NULL",
            "invalid_pair_or_window",
        ),
        (
            "UPDATE trajectories SET end_at='2025-01-01T00:30:00Z' WHERE id='b'",
            "invalid_pair_or_window",
        ),
        (
            "UPDATE trajectories SET start_at=NULL WHERE id='a'",
            "invalid_pair_or_window",
        ),
        (
            "UPDATE trajectories SET auto_relinquish_pc_threshold=NULL",
            "invalid_threshold",
        ),
        (
            "UPDATE trajectories SET auto_relinquish_pc_threshold=1.1",
            "invalid_threshold",
        ),
        (
            "UPDATE trajectories SET screened_status='superseded'",
            "not_screened",
        ),
        (
            "UPDATE trajectories SET file_format='ocm' WHERE id='a'",
            "historical_ocm",
        ),
        (
            "INSERT INTO catalog VALUES('o','s','missing','t')",
            "catalog_conflict",
        ),
        (
            "INSERT INTO catalog VALUES('o','s','b','t')",
            "catalog_conflict",
        ),
    ] {
        let mut db = fixture();
        db.execute_batch(sql).unwrap();
        let report = sweep(&mut db, true).unwrap();
        assert_eq!(report["promoted"], 0);
        assert_eq!(report["counts"][reason], 1, "{sql}");
    }
}

#[test]
fn catalog_never_rolls_back_to_older_upload() {
    let mut db = fixture();
    add(&db, "new", "s", 3);
    add(&db, "other", "another", 4);
    add(&db, "late", "s", 5);
    db.execute_batch(
        "UPDATE trajectories SET uploaded_at='2024-01-01T00:00:00Z' WHERE id='late';
        INSERT INTO catalog VALUES('o','s','new','t')",
    )
    .unwrap();
    let report = sweep(&mut db, true).unwrap();
    assert_eq!(report["counts"]["newer_trajectory"], 2);
    assert_eq!(report["promoted"], 2);
    assert_eq!(
        db.query_row(
            "SELECT trajectory_id FROM catalog WHERE state_source='s'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "new"
    );
    assert_eq!(sweep(&mut db, true).unwrap()["promoted"], 0);
}

#[test]
fn late_catalog_failure_rolls_back_across_pages() {
    let mut db = fixture();
    for i in 0..PAGE {
        let name = format!("s{i}");
        add(&db, &name, &name, i as i64 + 3);
    }
    db.execute_batch(
        "CREATE TRIGGER fail_last BEFORE INSERT ON catalog WHEN NEW.trajectory_id='s127'
        BEGIN SELECT RAISE(ABORT,'last page'); END;",
    )
    .unwrap();
    assert!(
        sweep(&mut db, true)
            .unwrap_err()
            .to_string()
            .contains("last page")
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM catalog", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    db.execute_batch("DROP TRIGGER fail_last").unwrap();
    let report = sweep(&mut db, true).unwrap();
    assert_eq!(report["examples"].as_array().unwrap().len(), EXAMPLES);
    assert_eq!(report["truncated"], true);
    assert_eq!(report["promoted"], PAGE + 1);
    assert_eq!(sweep(&mut db, true).unwrap()["reviewed"], 0);
}

#[test]
fn read_only_preview_does_not_authorize_stale_result() {
    let path = std::env::temp_dir().join(format!(
        "ss-candidates-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::File::create_new(&path).unwrap();
    {
        let mut db = Connection::open(&path).unwrap();
        setup(&db);
        let mut reader =
            Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let report = sweep(&mut reader, false).unwrap();
        assert_eq!(report["eligible"], 1);
        assert_eq!(report["promoted"], 0);
        assert_eq!(reader.total_changes(), 0);
        cdm(&db, "late", None, true, false);
        let report = sweep(&mut db, true).unwrap();
        assert_eq!(report["counts"]["unknown_or_invalid_pc"], 1);
        assert_eq!(report["promoted"], 0);
    }
    std::fs::remove_file(path).unwrap();
}
