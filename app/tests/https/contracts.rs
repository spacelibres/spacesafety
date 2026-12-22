//! B2 HTTP replay through the shipped TLS listener, isolated from the operator DB.
use super::*;
use std::{collections::BTreeSet, fs};

// The distributed CLI replays a snapshot. Only the local scheduler may commit to the HTTP queue.
fn distributed_replay(path: &Path, pki: &Path, primary: &str, secondary: &str) {
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let launch = |args: &[&str], role: &str| {
        let child = Command::new(env!("CARGO_BIN_EXE_spacesafety"))
            .args(args)
            .env("SPACE_SAFETY_DB", path)
            .env_remove("SPACE_SAFETY_BASE_DB")
            .env_remove("SPACE_SAFETY_GRPC_INSECURE")
            .env_remove("SPACE_SAFETY_SPACETRACK_USER")
            .env_remove("SPACE_SAFETY_SPACETRACK_PASS")
            .env("SPACE_SAFETY_GRPC_CA", pki.join("ca.crt"))
            .env("SPACE_SAFETY_GRPC_CERT", pki.join(format!("{role}.crt")))
            .env("SPACE_SAFETY_GRPC_KEY", pki.join(format!("{role}.key")))
            .env("SPACE_SAFETY_GRPC_BIND", addr.to_string())
            .env("SPACE_SAFETY_GRPC_HOST", addr.to_string())
            .env("SPACE_SAFETY_WORKER_ID", "b2-node")
            .env("SPACE_SAFETY_WORKER_CONCURRENCY", "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Server(child, addr)
    };
    let mut coordinator = launch(&["coordinate-stored", primary, secondary], "server");
    let mut worker = launch(&["worker"], "client");
    for process in [&mut coordinator, &mut worker] {
        pipeline::wait_for(|| process.0.try_wait().unwrap().is_some());
        assert!(process.0.wait().unwrap().success());
    }
    let report: Value = serde_json::from_reader(coordinator.0.stdout.take().unwrap()).unwrap();
    assert_eq!(report["completed_by"]["b2-node"], 1);
    assert_eq!(report["cdms"], 1);
    assert_eq!(report["event_groups"], 1);
    assert_eq!(report["input_mismatches"], 0);
    let pair = &report["pairs"][0];
    assert_eq!(pair["primary_trajectory_id"], primary);
    assert_eq!(pair["secondary_trajectory_id"], secondary);
    assert_eq!(pair["events"][0].get("pc"), Some(&Value::Null));
}

const METHODS: &str = "GET /v1/operator
POST /v1/operator
GET /v1/operator/:id
PATCH /v1/operator/:id
GET /v1/object
POST /v1/object
GET /v1/object/:id
PATCH /v1/object/:id
PUT /v1/object/:id
PATCH /v1/catalogue/choice
GET /v1/tle
POST /v1/trajectory
GET /v1/trajectory
GET /v1/trajectory/:id
GET /v1/trajectory/:id/metadata
GET /v1/cdm
GET /v1/cdm/:id
GET /v1/cdm/:id/metadata
GET /v1/event
GET /v1/event/:id/cdms
GET /v2/cdm
GET /v2/event/:id
GET /v2/trajectory/:id/cdms";

fn legacy(dir: &Path, prefix: &str, keys: &mut BTreeSet<String>) {
    for file in fs::read_dir(dir).unwrap() {
        let file = file.unwrap();
        let name = file.file_name().into_string().unwrap();
        if file.file_type().unwrap().is_dir() {
            legacy(
                &file.path(),
                &format!("{prefix}/{}", name.replace("[id]", ":id")),
                keys,
            );
        } else if name == "route.ts" {
            for line in fs::read_to_string(file.path()).unwrap().lines() {
                let line = line.trim();
                if let Some(decl) = line
                    .strip_prefix("export const ")
                    .or_else(|| line.strip_prefix("export async function "))
                {
                    let verb = decl
                        .split(|c: char| !c.is_ascii_uppercase())
                        .next()
                        .unwrap();
                    if matches!(verb, "GET" | "POST" | "PATCH" | "PUT" | "DELETE") {
                        keys.insert(format!("{verb} {prefix}"));
                    }
                }
            }
        }
    }
}
#[test]
fn method_inventory() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/app/api");
    let expected = METHODS.lines().map(String::from).collect::<BTreeSet<_>>();
    assert_eq!(expected.len(), 23);
    if base.exists() {
        let mut actual = BTreeSet::new();
        for v in ["v1", "v2"] {
            legacy(&base.join(v), &format!("/{v}"), &mut actual)
        }
        assert_eq!(actual, expected);
    }
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap()
    }
}
struct Replay {
    server: Server,
    pki: PathBuf,
    seen: BTreeSet<String>,
}
impl Replay {
    fn call(&mut self, verb: &str, path: &str, payload: Value, expected: u16) -> Value {
        let url = format!("/api{path}");
        let raw = if payload.is_null() {
            String::new()
        } else {
            payload.to_string()
        };
        let (code, h, text) = exchange(&self.server, &self.pki, true, &url, verb, &raw);
        assert_eq!(code, expected, "{verb} {path} {text}");
        let value = if h.contains("content-type: application/json") {
            serde_json::from_str(&text).unwrap()
        } else {
            Value::String(text)
        };
        if code == 201 {
            let id = value.as_str().or_else(|| value["id"].as_str()).unwrap();
            assert_eq!(id.len(), 36);
            assert!(
                h.lines()
                    .any(|line| line == format!("location: {url}/{id}"))
            );
        }
        if code < 300 {
            let route = path
                .split('?')
                .next()
                .unwrap()
                .split('/')
                .map(|p| {
                    if p.len() == 36 || p == "owner" {
                        ":id"
                    } else {
                        p
                    }
                })
                .collect::<Vec<_>>()
                .join("/");
            let key = format!("{verb} {route}");
            if self.seen.insert(key.clone()) {
                let denied = exchange(&self.server, &self.pki, false, &url, verb, &raw);
                assert_eq!(denied.0, 401, "{key}");
                println!("{key} {code} / {}", denied.0);
            }
        }
        value
    }
    fn get(&mut self, path: &str) -> Value {
        self.call("GET", path, Value::Null, 200)
    }
}

#[path = "oem.rs"]
mod fixture;
use fixture::oem;

#[test]
#[ignore = "requires SS_TEST_PKI"]
fn method_replay() {
    let pki = PathBuf::from(std::env::var_os("SS_TEST_PKI").unwrap())
        .canonicalize()
        .unwrap();
    let dir = std::env::temp_dir().join(format!(
        "ss-b2-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let temp = Temp(dir);
    let path = temp.0.join("db.sqlite");
    let wide = temp.0.join("wide.sqlite");
    let side = Connection::open(&wide).unwrap();
    side.execute_batch("CREATE TABLE catalogue_wide(norad_id INTEGER PRIMARY KEY,name__spacetrack TEXT,name__chosen TEXT);INSERT INTO catalogue_wide VALUES(25544,'ISS',NULL)").unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(schema::SCHEMA).unwrap();
    db.execute_batch(include_str!("../../src/environment.sql"))
        .unwrap();
    db.execute_batch(include_str!("contracts.sql")).unwrap();
    let fp = format!(
        "{:x}",
        Sha256::digest(
            CertificateDer::from_pem_file(pki.join("client.crt"))
                .unwrap()
                .as_ref()
        )
    );
    db.execute(
        "INSERT INTO credentials VALUES('cert','owner',?,NULL,NULL)",
        [&fp],
    )
    .unwrap();
    let server = launch_with(&path, &pki, true, 600, Some(&fp), Some(&fp), |cmd| {
        cmd.current_dir(&temp.0).env("SPACE_SAFETY_WIDE_DB", &wide);
    });
    let mut r = Replay {
        server,
        pki,
        seen: BTreeSet::new(),
    };
    assert!(r.get("/v1/operator").is_array());
    let other = r.call(
        "POST",
        "/v1/operator",
        json!({"name":"Peer","max_objects":8}),
        201,
    );
    r.call("POST", "/v1/operator", json!({}), 400);
    assert_eq!(r.get("/v1/operator/owner")["id"], "owner");
    assert_eq!(
        r.call(
            "PATCH",
            "/v1/operator/owner",
            json!({"name":"Updated"}),
            200
        )["name"],
        "Updated"
    );
    let switch = |who: &str| {
        db.execute("UPDATE credentials SET operator_id=?", [who])
            .unwrap();
    };
    let make = |name: &str, radius: u32| json!({"object_name":name,"hard_body_radius":radius,"maneuverability":true});
    switch(other.as_str().unwrap());
    let peer = r.call("POST", "/v1/object", make("PEER", 1), 201);
    switch("owner");
    let id = r.call("POST", "/v1/object", make("PRIMARY", 2), 201);
    r.call("POST", "/v1/object", make("PRIMARY", 2), 400);
    let obj = format!("/v1/object/{}", id.as_str().unwrap());
    assert_eq!(r.get(&obj)["hard_body_radius"].as_f64(), Some(2.));
    assert!(r.get("/v1/object").is_array());
    for verb in ["PATCH", "PUT"] {
        let update = json!({"maneuverability":true});
        switch(other.as_str().unwrap());
        r.call(verb, &obj, update.clone(), 403);
        switch("owner");
        assert_eq!(r.call(verb, &obj, update, 200)["maneuverability"], true);
    }
    for source in [Some("spacetrack"), None] {
        let v = r.call(
            "PATCH",
            "/v1/catalogue/choice",
            json!({"norad_id":25544,"field":"name","source":source}),
            200,
        );
        assert_eq!(v["source"], json!(source));
        assert_eq!(
            side.query_row("SELECT name__chosen FROM catalogue_wide", [], |row| row
                .get::<_, Option<
                String,
            >>(
                0
            ))
            .unwrap()
            .as_deref(),
            source
        );
    }
    let tle = r.get("/v1/tle?norad_id=25544");
    assert_eq!(tle["norad_id"], 25544);
    assert!(tle["epoch"].as_str().unwrap().starts_with("2026-10-26T"));
    assert_eq!(
        r.get("/v1/tle?norad_id=25544&format=3le"),
        format!(
            "0 ISS (ZARYA)\n{}\n{}\n",
            tle["tle"]["line1"].as_str().unwrap(),
            tle["tle"]["line2"].as_str().unwrap()
        )
    );
    let day: String = db
        .query_row("SELECT date('now','+1 day')", [], |row| row.get(0))
        .unwrap();
    let upload =
        |obj: &Value, file: &str| json!({"object_id":obj,"file":file,"upload_type":"definitive"});
    r.call(
        "POST",
        "/v1/trajectory",
        upload(&id, "CCSDS_OCM_VERS = 3.0"),
        400,
    );
    assert_eq!(
        db.query_row(
            "SELECT (SELECT count(*) FROM trajectories)+(SELECT count(*) FROM trajectory_files)",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    switch(other.as_str().unwrap());
    let peer_upload = r.call(
        "POST",
        "/v1/trajectory",
        upload(&peer, &oem(&day, true)),
        201,
    );
    switch("owner");
    let primary = r.call(
        "POST",
        "/v1/trajectory",
        upload(&id, &oem(&day, false)),
        201,
    );
    let tid = primary["id"].as_str().unwrap();
    let tr = format!("/v1/trajectory/{tid}");
    assert_eq!(r.get(&tr), oem(&day, false));
    assert!(
        r.get(&format!("{tr}?reference_frame=itrf"))
            .as_str()
            .unwrap()
            .contains("REF_FRAME = ITRF")
    );
    r.call(
        "GET",
        &format!("{tr}?reference_frame=bad"),
        Value::Null,
        400,
    );
    let batch = "/api/internal/trajectory/batch";
    let ids = json!({"ids":[tid]}).to_string();
    assert_eq!(
        exchange(&r.server, &r.pki, true, batch, "POST", &ids).0,
        403
    );
    let (status, _, raw) = send(
        &r.server,
        &r.pki,
        true,
        batch,
        "POST",
        &ids,
        "x-worker-token: test-secret\r\n",
    );
    assert_eq!(status, 200);
    let data: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(data["trajectories"][0]["file"], oem(&day, false));
    assert_eq!(data["trajectories"][0]["hard_body_radius_km"], 0.002);
    distributed_replay(&path, &r.pki, tid, peer_upload["id"].as_str().unwrap());
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM screening_jobs WHERE attempts=0 AND status='pending'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    let worker = pipeline::scheduler(&path, &["start", "--apply"]);
    pipeline::wait_for(|| {
        db.query_row(
            "SELECT count(*) FROM screening_jobs WHERE status='completed'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
            == 1
    });
    drop(worker);
    assert_eq!(
        r.get(&format!("{tr}/metadata"))["screened_status"],
        "screened"
    );
    assert_eq!(
        r.get("/v1/trajectory")["result"].as_array().unwrap().len(),
        2
    );
    let events = r.get("/v1/event");
    let eid = events["result"][0]["id"].as_str().unwrap();
    let detail = request(
        &r.server,
        &r.pki,
        true,
        &format!("/conjunctions/{eid}?lang=en"),
        None,
        200,
    )
    .1;
    assert!(detail.contains("Unknown"));
    let event = r.get(&format!("/v2/event/{eid}"));
    let cid = event["cdms"][0]["id"].as_str().unwrap();
    assert_eq!(
        r.get(&format!("/v1/event/{eid}/cdms"))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(r.get(&format!("/v1/cdm/{cid}"))["CCSDS_CDM_VERS"], "1.0");
    assert!(
        r.get(&format!("/v1/cdm/{cid}?format=kvn"))
            .as_str()
            .unwrap()
            .contains("CCSDS_CDM_VERS")
    );
    assert_eq!(
        r.get(&format!("/v1/cdm/{cid}/metadata"))
            .get("probability_of_collision"),
        Some(&Value::Null)
    );
    for url in [
        "/v1/cdm".to_owned(),
        format!("/v2/cdm?trajectory_id={tid}"),
        format!("/v2/trajectory/{tid}/cdms"),
    ] {
        let page = r.get(&url);
        assert_eq!(page["result"].as_array().unwrap().len(), 1);
        assert_eq!(
            page["result"][0].get("probability_of_collision"),
            Some(&Value::Null)
        );
        let sep = if url.contains('?') { '&' } else { '?' };
        assert_eq!(
            r.get(&format!(
                "{url}{sep}token={}",
                page["token"].as_str().unwrap()
            ))["result"],
            json!([])
        );
    }
    pagination(&mut r, &db);
    db.execute(
        "UPDATE trajectories SET upload_type='hypothetical' WHERE id=?",
        [tid],
    )
    .unwrap();
    db.execute(
        "UPDATE cdms SET is_hypothetical=1,event_id=NULL WHERE id=?",
        [cid],
    )
    .unwrap();
    let private = format!("/v2/trajectory/{tid}/cdms");
    assert_eq!(r.get(&tr), oem(&day, false));
    assert_eq!(r.get(&private)["result"][0]["id"], cid);
    assert_eq!(
        r.get(&format!("/v2/cdm?trajectory_id={tid}"))["result"],
        json!([])
    );
    switch(other.as_str().unwrap());
    r.call("GET", &tr, Value::Null, 403);
    r.call("GET", &format!("{tr}/metadata"), Value::Null, 404);
    r.call("GET", &private, Value::Null, 404);
    assert_eq!(
        r.get("/v1/trajectory?upload_type=hypothetical")["result"],
        json!([])
    );
    assert_eq!(r.seen, METHODS.lines().map(String::from).collect());
}

fn pagination(r: &mut Replay, db: &Connection) {
    db.execute_batch("UPDATE trajectories SET uploaded_at='2032-01-01T00:00:00.000Z';
    WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1000)
    INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,uploaded_at,created_at,seq)
    SELECT printf('sample-%04d',i),object_id,operator_id,'definitive','operator_ephemeris','oem',uploaded_at,created_at,100+i
    FROM n JOIN trajectories t ON t.seq=(SELECT MIN(seq) FROM trajectories)").unwrap();
    let first = r.get("/v1/trajectory");
    assert_eq!(first["result"].as_array().unwrap().len(), 1000);
    db.execute_batch("INSERT INTO trajectories(id,object_id,operator_id,upload_type,state_source,file_format,uploaded_at,created_at,seq)
    SELECT 'late-arrival',object_id,operator_id,'definitive','operator_ephemeris','oem','2031-12-01T00:00:00.000Z',created_at,1101
    FROM trajectories ORDER BY seq LIMIT 1").unwrap();
    let next = |page: &Value| format!("/v1/trajectory?token={}", page["token"].as_str().unwrap());
    let second = r.get(&next(&first));
    let ids = first["result"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second["result"].as_array().unwrap())
        .map(|v| v["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(ids.len(), 1002);
    assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
    let late = r.get(&next(&second));
    assert_eq!(late["result"].as_array().unwrap().len(), 1);
    assert_eq!(late["result"][0]["id"], "late-arrival");
    let empty = r.get(&next(&late));
    assert_eq!(empty["result"], json!([]));
    db.execute(
        "UPDATE pagination_tokens SET last_used_at='2000-01-01' WHERE token=?",
        [empty["token"].as_str().unwrap()],
    )
    .unwrap();
    assert_eq!(
        r.call("GET", &next(&empty), Value::Null, 400)["error_type"],
        "pagination_too_old"
    );
}
