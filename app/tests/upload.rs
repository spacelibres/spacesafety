//! Opt-in, read-only preview of a local observation without copying it to a file.
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
#[ignore = "requires a recent local ITC observation and compatible catalog"]
fn preview_observed_itc() {
    let db = Connection::open_with_flags(
        std::env::var_os("SPACE_SAFETY_DB").unwrap(),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let (operator,object,file,points):(String,String,String,i64)=db.query_row(
        "SELECT t.operator_id,t.object_id,f.file_text,t.point_count FROM trajectories t
        JOIN itc_origins i ON i.trajectory_id=t.id JOIN trajectory_files f ON f.trajectory_id=t.id
        WHERE t.file_format='itc' AND length(CAST(f.file_text AS BLOB))<=4194304 ORDER BY t.end_at DESC,t.id LIMIT 1",
        [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    let partners: i64 = db
        .query_row(
            "SELECT count(DISTINCT object_id) FROM catalog WHERE object_id<>?1",
            [&object],
            |r| r.get(0),
        )
        .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_spacesafety"))
        .args(["trajectory-upload", &operator])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let payload = json!({"object_id":object,"file":file,"upload_type":"hypothetical"});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let response: Value = serde_json::from_slice(&out.stdout).unwrap();
    let preview = &response["result"];
    assert_eq!(preview["status"], "preview");
    assert_eq!(preview["format"], "itc");
    assert_eq!(preview["points"], points);
    assert_eq!(preview["jobs"], partners);
    assert_eq!(preview["queued"], 0);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM trajectories WHERE id=?1",
            [preview["id"].as_str().unwrap()],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    println!("observed ITC: {points} points, {partners} distinct partners, no writes");
}

#[path = "../src/screening_schema.rs"]
mod schema;

#[test]
fn cli_requires_explicit_apply_and_stable_id() {
    let file = std::env::temp_dir().join(format!(
        "ss-upload-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::File::create_new(&file).unwrap();
    let db = Connection::open(&file).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch("CREATE TABLE trajectory_files(trajectory_id TEXT PRIMARY KEY,file_text TEXT NOT NULL);
        INSERT INTO objects(id,operator_id,object_name,hard_body_radius,maneuverability,created_at,updated_at)
        VALUES('x','op','X',1,0,'t','t');").unwrap();
    let date: String = db
        .query_row("SELECT strftime('%Y/%m/%d','now','+1 day')", [], |r| {
            r.get(0)
        })
        .unwrap();
    let raw: String = (0..6)
        .map(|n| format!("{date} 00:0{n}:00.000 6900 0 0 0 0 7\r\n"))
        .collect();
    let invoke = |body: &str, flags: &[&str]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .env("SPACE_SAFETY_DB", &file)
            .args(["trajectory-upload", "op"])
            .args(flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let v = json!({"object_id":"x","upload_type":"definitive","file":body});
        child
            .stdin
            .take()
            .unwrap()
            .write_all(v.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let result = |out: std::process::Output| {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["result"].clone()
    };
    let preview = result(invoke(&raw, &[]));
    let args = ["--apply", preview["id"].as_str().unwrap()];
    assert_eq!(
        db.query_row("SELECT count(*) FROM trajectories", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let denied = invoke("CcSdS_OcM_VeRs = 3.0", &args);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("OCM storage disabled"));
    assert_eq!(result(invoke(&raw, &args))["status"], "created");
    assert_eq!(result(invoke(&raw, &args))["status"], "existing");
    assert!(!invoke(&raw.replace("6900", "7100"), &args).status.success());
    assert_eq!(
        db.query_row("SELECT file_text FROM trajectory_files", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        raw
    );
    drop(db);
    std::fs::remove_file(file).unwrap();
}
