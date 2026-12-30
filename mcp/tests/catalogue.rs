use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn rpc(db: Option<&Path>, name: &str, requests: Vec<Value>) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_spacesafety-mcp"));
    command
        .env_remove("SPACE_SAFETY_MCP_DB")
        .env_remove("SPACE_SAFETY_MCP_WIDE_DB");
    if let Some(path) = db {
        command.env("SPACE_SAFETY_MCP_DB", path);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for msg in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    ] {
        writeln!(input, "{msg}").unwrap()
    }
    for (i, args) in requests.into_iter().enumerate() {
        let msg = json!({"jsonrpc":"2.0","id":i+3,"method":"tools/call","params":{"name":name,"arguments":args}});
        writeln!(input, "{msg}").unwrap()
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .skip(1)
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
fn advertised(list: &Value, name: &str) -> bool {
    list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["name"] == name && v["inputSchema"]["additionalProperties"] == false)
}
#[test]
fn supplied_only_and_conflicts() {
    let mut input = json!({"norad_id":42,"preferences":{"name":"keeptrack_object"},"records":[
        {"table":"space_track_satcat","values":{"norad_id":42,"cospar_id":"2000-001A","name":"TRACK","launch_date":"2020-02-29"}},
        {"table":"keeptrack_object","values":{"norad_id":42,"cospar_id":"2000-001A","name":"KT","launch_mass_kg":100,"length_m":2.8,"diameter_m":0.2}},
        {"table":"object_launch_info","values":{"norad_id":42,"length_m":0.2,"diameter_m":2.8}},
        {"table":"discos_objects","values":{"norad_id":42,"mass_kg":80}},
        {"table":"sb_reference","values":{"norad_id":42,"inclination_deg":0,"launch_date":"2/29/2020 12:00:00 AM"}}
    ]});
    let good = input.clone();
    input["records"][1]["values"]["cospar_id"] = json!("2000-001B");
    let out = rpc(
        None,
        "fuse_catalogue",
        vec![
            json!({"norad_id":42,"records":[],"path":"secret"}),
            json!({"norad_id":42,"records":[{"table":"sqlite_schema","values":{}}]}),
            good,
            input,
        ],
    );
    assert!(advertised(&out[0], "fuse_catalogue"));
    assert!(!advertised(&out[0], "catalogue_object"));
    assert!(!advertised(&out[0], "catalogue_source"));
    for msg in &out[1..3] {
        assert_eq!(msg["result"]["isError"], true);
        assert!(!msg.to_string().contains("secret"));
    }
    let data = &out[3]["result"]["structuredContent"];
    assert_eq!(data["selected_providers"].as_array().unwrap().len(), 4);
    assert_eq!(data["fields"]["name"]["value"], "KT");
    assert_eq!(data["fields"]["length_m"]["value"], "0.2");
    assert_eq!(data["fields"]["diameter_m"]["value"], "2.8");
    assert_eq!(data["fields"]["diameter_m"]["reason"], "paired_dimensions");
    let providers = &data["enrichment"]["providers"];
    assert_eq!(
        data["enrichment"]["audit"]["discos"]["unverified"]["name"],
        "keeptrack"
    );
    assert_eq!(
        providers["discos"]["filled"]["name"],
        data["fields"]["name"]["selected_index"]
    );
    assert_eq!(providers["keeptrack"]["extended"]["mass_kg"], 0);
    assert_eq!(providers["space-track"]["native"]["name"], 0);
    assert_eq!(data["fields"]["launch_date"]["difference"], "same_day");
    assert_eq!(data["fields"]["launch_date"]["needs_review"], false);
    assert_eq!(data["fields"]["name"]["difference"], "different_value");
    assert_eq!(data["review_fields"], 3);
    assert_eq!(data["differing_fields"], 4);
    assert_eq!(data["fields"]["inclination_deg"]["value"], "0");
    assert_eq!(data["fields"]["inclination_deg"]["reason"], "orbit_record");
    assert_eq!(
        out[4]["result"]["structuredContent"]["quarantine"]["keeptrack"],
        "cospar_conflict"
    );
    let disabled = rpc(
        Some(Path::new("relative.sqlite")),
        "catalogue_object",
        vec![json!({"norad_id":42})],
    );
    assert_eq!(disabled[1]["error"]["code"], -32602);
}
#[cfg(feature = "catalogue")]
#[test]
fn host_database_only() {
    let dir = std::env::temp_dir().join(format!(
        "ss-mcp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("private.sqlite");
    let absent = rpc(
        Some(&path),
        "catalogue_object",
        vec![json!({"norad_id":42})],
    );
    assert_eq!(absent[1]["result"]["isError"], true);
    assert!(!absent[1].to_string().contains("private.sqlite"));
    assert!(!path.exists());
    rusqlite::Connection::open(&path).unwrap().execute_batch("CREATE TABLE ct_satcat(norad INTEGER PRIMARY KEY,name,kind,center,orbit_type,decay,perigee,apogee,intl); INSERT INTO ct_satcat VALUES (42,'A','PAY','EA','ORB',NULL,390,410,'2000-001A');").unwrap();
    let review = rpc(
        Some(&path),
        "leo_assessment",
        vec![json!({}), json!({"path":"private.sqlite"})],
    );
    assert!(advertised(&review[0], "leo_assessment"));
    assert_eq!(
        review[1]["result"]["structuredContent"]["population"].get("recent_providers"),
        Some(&Value::Null)
    );
    assert_eq!(
        review[1]["result"]["structuredContent"]["debris_families"],
        json!([])
    );
    assert_eq!(
        review[1]["result"]["structuredContent"].get("cdm_windows"),
        Some(&serde_json::Value::Null)
    );
    let feeds = review[1]["result"]["structuredContent"]["feed_checks"]
        .as_array()
        .unwrap();
    assert!(
        feeds
            .iter()
            .any(|c| c["id"] == "space-track-tip" && c["state"] == "unconfirmed")
    );
    assert_eq!(
        review[1]["result"]["structuredContent"].get("keeptrack_summary"),
        Some(&serde_json::Value::Null)
    );
    assert_eq!(
        review[1]["result"]["structuredContent"].get("participant_positions"),
        Some(&serde_json::Value::Null)
    );
    assert_eq!(
        review[1]["result"]["structuredContent"].get("participant_epochs"),
        Some(&serde_json::Value::Null)
    );
    assert_eq!(
        review[1]["result"]["structuredContent"].get("solar_xray"),
        Some(&serde_json::Value::Null)
    );
    assert_eq!(
        review[1]["result"]["structuredContent"]["participant_coverage"],
        json!({"sources":0,"distinct":null,"shared":null,"triple":null})
    );
    assert_eq!(
        review[1]["result"]["structuredContent"]["population"]["objects"],
        1
    );
    assert_eq!(review[2]["result"]["isError"], true);
    let preview = rpc(
        Some(&path),
        "leo_assessment",
        vec![
            json!({"preview":true}),
            json!({"preview":true,"norad_id":42}),
            json!({"preview":false}),
        ],
    );
    let data = &preview[1]["result"]["structuredContent"];
    assert_eq!(data["marker_pairs"], json!([]));
    assert_eq!(data.get("spacebook_analyst_ids"), Some(&Value::Null));
    assert_eq!(data.get("tip"), Some(&Value::Null));
    assert_eq!(data["tip_clock"]["state"], "unconfirmed");
    assert_eq!(data.get("last_observed"), Some(&Value::Null));
    assert_eq!(data.get("solar_xray"), Some(&Value::Null));
    assert_eq!(data["feed_summary"]["primary_total"], 11);
    assert_eq!(data["feed_summary"]["primary_attention"], 11);
    assert!(data.get("feed_checks").is_none());
    assert!(data.get("cdm").unwrap().is_null() && data.get("population").is_none());
    assert_eq!(preview[2]["result"]["isError"], true);
    assert_eq!(preview[3]["result"]["isError"], true);
    let positions = rpc(
        Some(&path),
        "leo_assessment",
        vec![
            json!({"positions":true}),
            json!({"positions":true,"preview":true}),
            json!({"positions":true,"norad_id":42}),
        ],
    );
    for invalid in &positions[1..] {
        assert_eq!(invalid["result"]["isError"], true);
    }
    rusqlite::Connection::open(&path).unwrap().execute_batch("CREATE TABLE ct_gp(norad INTEGER PRIMARY KEY,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar);").unwrap();
    let scan = rpc(
        Some(&path),
        "leo_assessment",
        vec![json!({"positions":true})],
    );
    let result = &scan[1]["result"]["structuredContent"];
    assert_eq!(result["objects"], 1);
    assert_eq!(result["recent"]["unavailable"], 1);
    assert_eq!(result["all"]["as_of"], result["recent"]["as_of"]);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE ct_gp;")
        .unwrap();
    let target = rpc(
        Some(&path),
        "leo_assessment",
        vec![
            json!({"norad_id":42}),
            json!({"norad_id":null}),
            json!({"norad_id":0}),
            json!({"norad_id":1000000000}),
            json!({"norad_id":42,"path":"private.sqlite"}),
            json!({"norad_id":"42"}),
        ],
    );
    let data = &target[1]["result"]["structuredContent"];
    assert_eq!(data["norad"], 42);
    let comparison = &data["orbit_comparison"];
    assert_eq!(comparison["frame"], "TEME");
    assert_eq!(comparison["as_of"], data["as_of"]);
    assert_eq!(comparison["groups"], json!([]));
    assert!(comparison["max_separation_km"].is_null());
    assert!(data.get("population").is_none() && data.get("local").unwrap().is_null());
    assert_eq!(target.len(), 7);
    for invalid in &target[2..] {
        assert_eq!(invalid["result"]["isError"], true);
    }

    rusqlite::Connection::open(&path).unwrap().execute_batch("CREATE TABLE space_track_satcat(norad_id INTEGER PRIMARY KEY,sat_name TEXT,private TEXT);INSERT INTO space_track_satcat VALUES(42,'Example','never-print');
        ALTER TABLE space_track_satcat ADD COLUMN intl_des;
        ALTER TABLE space_track_satcat ADD COLUMN object_number TEXT;
        UPDATE space_track_satcat SET intl_des='2000-001A',object_number='00042';
        CREATE TABLE keeptrack_object(norad_id,cospar_id,purpose,vmag,mass_raw);
        INSERT INTO keeptrack_object VALUES(0,'2000-001A','Science',-1.25,'2 t');
        CREATE TABLE discos_objects(discos_id,norad_id,cospar_id,active);
        INSERT INTO discos_objects VALUES('123',42,'2000-001A',0);
        CREATE TABLE keeptrack_pending(source_key,name,vmag);
        INSERT INTO keeptrack_pending VALUES('pending:'||lower(hex(zeroblob(32))),'review only',-7);
        CREATE TABLE sb_reference(norad_id,cospar_id,comspoc_id);
        INSERT INTO sb_reference VALUES(42,'2000-001A',NULL);
        CREATE TABLE sb_details(norad_id,spacebook_id,updated_at);
        INSERT INTO sb_details VALUES(99,'book','2024-01-01T00:00:00Z');
        CREATE TABLE object_physics(norad_id,hbr_mean_m,updated_at);
        INSERT INTO object_physics VALUES(99,2,'2024-01-01T00:00:00Z');
        ").unwrap();
    let before = std::fs::read(&path).unwrap();
    let out = rpc(
        Some(&path),
        "catalogue_object",
        vec![
            json!({"norad_id":42,"path":"private.sqlite"}),
            json!({"norad_id":42,"sql":"select 1"}),
            json!({"norad_id":0}),
            json!({"norad_id":43}),
            json!({"norad_id":42}),
        ],
    );
    assert!(advertised(&out[0], "catalogue_object"));
    for m in &out[1..5] {
        assert_eq!(m["result"]["isError"], true)
    }
    assert_eq!(
        out[5]["result"]["structuredContent"]["fields"]["name"]["value"],
        "Example"
    );
    assert!(!out[5].to_string().contains("never-print"));
    let linked = &out[5]["result"]["structuredContent"];
    assert!(!linked.to_string().contains("review only"));
    let pending = rpc(
        Some(&path),
        "catalogue_source",
        vec![
            json!({"provider":"keeptrack","source_key":format!("pending:{}", "0".repeat(64))}),
            json!({"provider":"keeptrack","source_key":"pending:0"}),
        ],
    );
    let row = &pending[1]["result"]["structuredContent"]["records"][0];
    assert_eq!(row["table"], "keeptrack_pending");
    assert_eq!(row["fields"]["name"]["value"], "review only");
    assert_eq!(row["fields"]["keeptrack_vmag"]["value"], "-7");
    assert_eq!(pending[2]["result"]["isError"], true);
    assert_eq!(linked["identity_link"]["original_norad_id"], 0);
    assert_eq!(linked["fields"]["purpose"]["value"], "Science");
    assert!(linked["fields"]["mass_kg"].is_null());
    for (provider, source_key, field, source_path, value) in [
        (
            "space-track",
            "42",
            "space_track_object_number",
            "OBJECT_NUMBER",
            "00042",
        ),
        ("keeptrack", "2000-001A", "keeptrack_vmag", "vmag", "-1.25"),
        (
            "keeptrack",
            "2000-001A",
            "keeptrack_mass_raw",
            "Mass",
            "2 t",
        ),
        ("discos", "123", "discos_active", "attributes.active", "0"),
    ] {
        let source = rpc(
            Some(&path),
            "catalogue_source",
            vec![json!({"provider":provider,"source_key":source_key})],
        );
        let raw = &source[1]["result"]["structuredContent"]["records"][0]["fields"][field];
        assert_eq!(raw["path"], source_path);
        assert_eq!(raw["value"], value);
        let merged = &linked["fields"][field];
        assert_eq!(merged["value"], raw["value"]);
        assert_eq!(merged["evidence"][0]["provider"], provider);
        assert_eq!(merged["evidence"][0]["path"], raw["path"]);
    }
    let rows = rpc(
        Some(&path),
        "catalogue_source",
        vec![
            json!({"provider":"space-track","source_key":"42"}),
            json!({"provider":"keeptrack","source_key":"2000-001A"}),
            json!({"provider":"discos","source_key":"a","path":"private.sqlite"}),
            json!({"provider":"keeptrack","source_key":"2000-001"}),
            json!({"provider":"bad","source_key":"42"}),
            json!({"provider":"discos","source_key":"a","sql":"select 1"}),
        ],
    );
    assert!(advertised(&rows[0], "catalogue_source"));
    assert_eq!(
        rows[1]["result"]["structuredContent"]["records"][0]["fields"]["name"]["value"],
        "Example"
    );
    assert!(!rows[1].to_string().contains("never-print"));
    assert_eq!(
        rows[2]["result"]["structuredContent"]["records"][0]["fields"]["norad_id"]["value"],
        "0"
    );
    for r in &rows[3..] {
        assert_eq!(r["result"]["isError"], true);
    }
    let book = rpc(
        Some(&path),
        "catalogue_source",
        vec![
            json!({"provider":"spacebook","source_key":"book","include_details":true}),
            json!({"provider":"discos","source_key":"book","include_details":true}),
            json!({"provider":"spacebook","source_key":"book","include_details":"true"}),
        ],
    );
    assert_eq!(
        book[1]["result"]["structuredContent"]["records"][1]["fields"]["hbr_mean_m"]["value"],
        "2"
    );
    for row in &book[2..] {
        assert_eq!(row["result"]["isError"], true);
    }
    assert_eq!(std::fs::read(&path).unwrap(), before);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
