//! Exercise the actual CLI against an isolated file with no trajectory file table.
#[path = "../src/screening_schema.rs"]
mod schema;
use rusqlite::Connection;
use std::process::Command;

#[test]
fn candidate_command_requires_explicit_apply_and_survives_restart() {
    let path = std::env::temp_dir().join(format!(
        "ss-cli-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::File::create_new(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch("INSERT INTO objects(id,operator_id,object_name,hard_body_radius,maneuverability,created_at,updated_at)
        VALUES('alpha','op','first',1,0,'t','t'),('beta','op','second',1,0,'t','t');
        INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,screened_status,file_format,
         start_at,end_at,uploaded_at,created_at,auto_relinquish_pc_threshold,seq)
        VALUES('active','alpha','op','definitive','s','screened','itc','2025-01-01','2025-01-02','2024-12-30','t',NULL,1),
              ('new','alpha','op','candidate','s','screened','itc','2025-01-01','2025-01-02','2024-12-31','t',0,2),
              ('partner','beta','op','definitive','s','screened','itc','2025-01-01','2025-01-02','2024-12-31','t',NULL,3);
        INSERT INTO catalog VALUES('alpha','s','active','t');
        INSERT INTO screening_jobs(id,trajectory_id,against_trajectory_id,status,created_at,seq)
        VALUES('j','new','partner','completed','t',1);").unwrap();
    drop(db);
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .env("SPACE_SAFETY_DB", &path)
            .arg("candidate-review")
            .args(args)
            .output()
            .unwrap()
    };
    let report = |args: &[&str]| {
        let out = invoke(args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()["result"].clone()
    };
    let reference = || {
        Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT trajectory_id FROM catalog WHERE object_id='alpha'",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap()
    };
    let preview = report(&[]);
    assert_eq!(preview["eligible"], 1);
    assert_eq!(preview["promoted"], 0);
    assert!(!invoke(&["--apply", "extra"]).status.success());
    assert_eq!(reference(), "active");
    assert_eq!(report(&["--apply"])["promoted"], 1);
    assert_eq!(reference(), "new");
    assert_eq!(report(&["--apply"])["promoted"], 0);
    assert_eq!(report(&[])["reviewed"], 0);
    std::fs::remove_file(path).unwrap();
}
