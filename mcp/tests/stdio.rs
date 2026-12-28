use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn stdio_process() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_spacesafety-mcp"))
        .env_remove("SPACE_SAFETY_MCP_DB")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut send = |m: Value| {
        writeln!(input, "{m}").unwrap();
        input.flush().unwrap()
    };
    let mut receive = || serde_json::from_str::<Value>(&output.next().unwrap().unwrap()).unwrap();
    send(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"integration","version":"1"}}}),
    );
    assert_eq!(receive()["result"]["serverInfo"]["name"], "spacesafety");
    send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    send(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    let list = receive();
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15);
    let inspect = tools.iter().find(|t| t["name"] == "inspect_tle").unwrap();
    assert_eq!(
        inspect["inputSchema"]["required"],
        json!(["line1", "line2"])
    );
    assert_eq!(inspect["inputSchema"]["additionalProperties"], false);
    assert_eq!(inspect["annotations"]["readOnlyHint"], true);
    assert!(
        tools
            .iter()
            .any(|t| t["name"] == "screen_batch" && t["annotations"]["readOnlyHint"] == true)
    );
    assert!(tools.iter().any(
        |t| t["name"] == "classify_satcat" && t["inputSchema"]["additionalProperties"] == false
    ));
    let point = |t, y| json!({"epoch_ms":t,"position_km":[6900,y,0],"velocity_km_s":[0,7.5,0]});
    let pair =
        json!({"primary":[point(0,0),point(60000,0)],"secondary":[point(0,-300),point(60000,300)]});
    for (name, args) in [
        ("closest", pair.clone()),
        ("screen", pair),
        (
            "propagate",
            json!({"position_km":[6900,0,0],"velocity_km_s":[0,5.3,5.4],"elapsed_s":600}),
        ),
    ] {
        send(
            json!({"jsonrpc":"2.0","id":name,"method":"tools/call","params":{"name":name,"arguments":args}}),
        );
        let result = receive();
        assert_eq!(result["id"], name);
        let data = &result["result"]["structuredContent"];
        assert_eq!(result["result"]["isError"], false);
        match name {
            "closest" => assert_eq!(data["approach"]["tca_epoch_ms"], 30000),
            "screen" => {
                assert_eq!(data["events"][0]["distance_m"], 0.);
                assert_eq!(data["radial"]["secondary_km"]["min"], 6900.);
                assert_eq!(data["radial"]["excluded"], false);
            }
            _ => assert!((data["position_km"][0].as_f64().unwrap() - 5443.93713047).abs() < 1e-6),
        }
    }
    let tle = json!({"line1":"1 00005U 58002B   00179.78495062  .00000023  00000-0  28098-4 0  4753","line2":"2 00005  34.2682 348.7242 1859667 331.7664  19.3264 10.82419157413667"});
    let mut invoke = |name: &str, args: Value| {
        send(
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":name,"arguments":args}}),
        );
        receive()["result"].clone()
    };
    let mut group = json!({"frame":"EME2000","tracks":[
        {"id":"one","samples":[point(0,0),point(60000,0)]},
        {"id":"two","samples":[point(0,-300),point(60000,300)]},
        {"id":"three","samples":[point(0,900),point(60000,900)]},
        {"id":"late","samples":[point(60000,0),point(120000,0)]}
    ]});
    let out = invoke("screen_batch", group.clone());
    assert_eq!(out["isError"], false, "{out}");
    let data = &out["structuredContent"];
    assert_eq!(data["pairs"].as_array().unwrap().len(), 6);
    assert_eq!(data["event_count"], 1);
    assert_eq!(data["no_overlap"], 3);
    assert_eq!(data["excluded"], 2);
    assert_eq!(data["screened"], 1);
    assert_eq!(data["pairs"][0]["events"][0]["tca_epoch_ms"], 30000);
    assert_eq!(data["pairs"][1]["status"], "excluded");
    assert!(data["pairs"][1].get("minimum_m").is_none());
    assert_eq!(data["pairs"][2]["status"], "no_overlap");
    assert!(data["pairs"][2]["overlap_ms"].is_null());
    let single = invoke(
        "screen",
        json!({"primary":group["tracks"][0]["samples"],"secondary":group["tracks"][1]["samples"]}),
    );
    assert_eq!(
        single["structuredContent"]["events"],
        data["pairs"][0]["events"]
    );
    group["window_ms"] = json!(0);
    assert_eq!(
        invoke("screen_batch", group.clone())["structuredContent"]["screened"],
        3
    );
    for (key, value) in [
        ("frame", json!("ITRF")),
        ("window_ms", json!(-1)),
        ("file", json!("path")),
    ] {
        let mut bad = group.clone();
        bad[key] = value;
        assert_eq!(invoke("screen_batch", bad)["isError"], true);
    }
    group["tracks"][1]["id"] = json!("one");
    assert_eq!(invoke("screen_batch", group)["isError"], true);
    let both = invoke("compare_gp", json!({"first":tle,"second":tle}));
    assert_eq!(both["isError"], false, "{both}");
    let data = &both["structuredContent"];
    assert_eq!(data["comparison"]["separation_m"], 0.);
    assert!(data["comparison"]["separation_km_per_day"].is_null());
    assert_eq!(data["same_epoch_differences"], json!([]));
    let mut xp = json!({"line1":"1 00005U 58002B   26361.23922388 +.00000000 -17124-1  11816 0 4 00016","line2":"2 00005  34.2562  78.4009 1835409 289.1086  81.7478 10.85587406000000"});
    let info = invoke("inspect_tle", xp.clone());
    assert_eq!(info["structuredContent"]["model"], "unsupported_xp");
    assert_eq!(info["structuredContent"]["record"]["norad_id"], 5);
    assert_eq!(
        invoke("propagate_gp", json!({"elements":xp}))["isError"],
        true
    );
    xp["extra"] = json!(true);
    assert_eq!(invoke("inspect_tle", xp)["isError"], true);
    let first = json!({"norad_id":42,"epoch":"2026-04-03T00:00:00.123456789Z","ephemeris_type":0,
        "inclination_deg":53.,"raan_deg":15.,"arg_perigee_deg":50.,"mean_anomaly_deg":22.,
        "mean_motion_rev_per_day":15.5,"eccentricity":0.001,"bstar":0.0001});
    let mut second = first.clone();
    let sample = invoke(
        "propagate_gp",
        json!({"elements":first,"start_epoch_ms":1775174401000_i64,"count":2}),
    );
    let mut pts = sample["structuredContent"]["states"].clone();
    for p in pts.as_array_mut().unwrap() {
        p.as_object_mut().unwrap().remove("velocity_km_s");
    }
    let arc = json!({"operator_norad_id":42,"frame":"EME2000","elements":first,"points":pts});
    let out = invoke("compare_arc", arc.clone());
    assert_eq!(
        out["structuredContent"]["profile"]["all"]["samples"], 2,
        "{out}"
    );
    assert_eq!(out["structuredContent"]["profile"]["all"]["rms_km"], 0.);
    for (k, v) in [
        ("frame", json!("TEME")),
        ("operator_norad_id", json!(43)),
        ("points", json!([])),
        ("points", json!([pts[0], pts[0]])),
    ] {
        let mut bad = arc.clone();
        bad[k] = v;
        assert_eq!(invoke("compare_arc", bad)["isError"], true);
    }
    second["epoch"] = json!("2026-04-03T00:00:00.123456790Z");
    let data = invoke("compare_gp", json!({"first":first,"second":second}));
    assert_eq!(
        data["structuredContent"]["comparison"]["epoch_offset_ns"],
        1
    );
    assert!(data["structuredContent"]["same_epoch_differences"].is_null());
    let mut params = json!({"sources":[{"id":"old","elements":first},{"id":"new","elements":second},{"id":"more","elements":first}]});
    let multi = invoke("compare_sources", params.clone());
    let report = &multi["structuredContent"]["comparison"];
    assert_eq!(report["reference_source"], "new", "{multi}");
    assert_eq!(report["verdict"], "agree");
    assert_eq!(report["entries"].as_array().unwrap().len(), 3);
    params["sources"][2]["id"] = json!("old");
    assert_eq!(invoke("compare_sources", params.clone())["isError"], true);
    params["sources"][2]["id"] = json!("third");
    params["sources"][2]["elements"]["norad_id"] = json!(43);
    assert_eq!(invoke("compare_sources", params)["isError"], true);
    second["norad_id"] = json!(43);
    assert_eq!(
        invoke("compare_gp", json!({"first":first,"second":second}))["isError"],
        true
    );
    let file = "MEME_50001_STARLINK-7_003_Operational_123_UNCLASSIFIED.txt";
    let mut request = json!({"object_name":"DEMO","states":[point(0,0),point(60000,0)],"candidates":[{"name":"demo","norad_id":12,"decayed":false,"inclination_deg":0,"apogee_km":530,"perigee_km":510}]});
    assert_eq!(
        invoke("check_norad_candidates", request.clone())["structuredContent"]["norad_id"],
        12
    );
    request["states"][1]["epoch_ms"] = json!(0);
    assert_eq!(invoke("check_norad_candidates", request)["isError"], true);
    let info = invoke(
        "inspect_starlink_manifest",
        json!({"manifest":file,"object_name":"STARLINK-7"}),
    );
    assert_eq!(info["structuredContent"]["target"]["norad_id"], 50001);
    assert_eq!(info["structuredContent"]["target"]["delivery"], "003");
    for bad in [
        json!({"manifest":file,"path":"local"}),
        json!({"manifest":file,"object_name":"STARLINK-8"}),
        json!({"manifest":format!("{file}\n{file}")}),
    ] {
        assert_eq!(invoke("inspect_starlink_manifest", bad)["isError"], true);
    }
    let sample = json!({"source":"celestrak_satcat","snapshot_received_ms":123,"missing":[4],"records":[
        {"norad_id":1,"center":"EA","orbit_type":"ORB","decay_date":"","kind":"DEB","perigee_km":400,"apogee_km":500},
        {"norad_id":2,"center":"EA","orbit_type":"ORB","decay_date":"2020-01-01","perigee_km":400,"apogee_km":500},
        {"norad_id":3,"center":"EA","orbit_type":"ORB","decay_date":"","perigee_km":400}]});
    for (key, value) in [
        ("missing", json!([1])),
        ("path", json!("test.ocm")),
        ("source", json!("private")),
        ("snapshot_received_ms", json!(-1)),
    ] {
        let mut bad = sample.clone();
        bad[key] = value;
        assert_eq!(invoke("classify_satcat", bad)["isError"], true);
    }
    for (key, value) in [
        ("norad_id", json!(2)),
        ("norad_id", json!(0)),
        ("ocm", json!("file")),
        ("decay_date", Value::Null),
    ] {
        let mut bad = sample.clone();
        bad["records"][0][key] = value;
        assert_eq!(invoke("classify_satcat", bad)["isError"], true);
    }
    let report = invoke("classify_satcat", sample);
    let data = &report["structuredContent"];
    assert_eq!(data["in_orbit_leo_classes"], json!({"DEBRIS":1}));
    assert_eq!(data["records"][1]["leo_status"], "decay_reported");
    assert_eq!(data["records"][2]["leo_status"], "missing_heights");
    assert_eq!(data["missing"], json!([4]));
    assert_eq!(data["snapshot_received_ms"], 123);
    let mut comparison = json!({"frame":"EME2000","reference":[point(0,0),point(60000,0)],"predictions":[[point(0,0),point(60000,2)]],"horizon_ms":30000});
    let report = invoke("compare_predictions", comparison.clone());
    let data = &report["structuredContent"];
    assert_eq!(data["compared"], 1);
    assert_eq!(data["rtn"][1]["mean_m"], 1000.);
    assert!(data["rtn"][1]["mean_absolute_z"].is_null());
    comparison["max_gap_ms"] = json!(0);
    let missing = invoke("compare_predictions", comparison.clone());
    assert_eq!(
        missing["structuredContent"]["evaluations"][0]["unavailable"],
        "prediction_gap"
    );
    assert!(missing["structuredContent"]["rtn"].is_null());
    for (key, v) in [
        ("frame", json!("TEME")),
        ("predictions", json!([])),
        ("horizon_ms", json!(-1)),
        ("file", json!("test.ocm")),
    ] {
        let mut invalid = comparison.clone();
        invalid[key] = v;
        assert_eq!(invoke("compare_predictions", invalid)["isError"], true);
    }
    for (args, band) in [
        (json!({"pc":null}), "unknown"),
        (json!({"pc":0}), "low"),
        (json!({"pc":0.0001}), "high"),
        (json!({"pc":0.001,"high":0.01}), "medium"),
    ] {
        assert_eq!(
            invoke("classify_pc", args)["structuredContent"]["band"],
            band
        );
    }
    assert_eq!(invoke("classify_pc", json!({"high":0}))["isError"], true);
    for bad in [
        json!({"elements":tle,"count":1025}),
        json!({"elements":tle,"offset_ms":604800000,"count":2}),
        json!({"elements":tle,"offset_ms":0,"start_epoch_ms":0}),
        json!({"elements":tle,"start_epoch_ms":i64::MIN}),
        json!({"elements":tle,"frame":"ITRF"}),
        json!({"elements":tle,"path":"ignored"}),
        json!({"elements":{"line1":tle["line1"],"line2":tle["line1"]}}),
    ] {
        assert_eq!(invoke("propagate_gp", bad)["isError"], true)
    }
    let sample = invoke(
        "propagate_gp",
        json!({"elements":tle,"offset_ms":21600000,"frame":"TEME"}),
    );
    let first = &sample["structuredContent"]["states"][0];
    assert!((first["position_km"][0].as_f64().unwrap() + 7154.03120202).abs() < 1e-6);
    let full = invoke("propagate_gp", json!({"elements":tle,"count":1024}));
    assert!(full.to_string().len() < 1024 * 1024);
    let prediction = &full["structuredContent"];
    assert_eq!(prediction["states"].as_array().unwrap().len(), 1024);
    assert_eq!(prediction["frame"], "EME2000");
    assert_eq!(prediction["has_covariance"], false);
    let start = prediction["states"][0]["epoch_ms"].as_i64().unwrap();
    let a = invoke(
        "propagate_gp",
        json!({"elements":tle,"start_epoch_ms":start,"count":3}),
    );
    let b = invoke(
        "propagate_gp",
        json!({"elements":tle,"start_epoch_ms":start,"count":3,"step_ms":30000}),
    );
    let pair = json!({"primary":a["structuredContent"]["states"],"secondary":b["structuredContent"]["states"]});
    for name in ["closest", "screen"] {
        let r = invoke(name, pair.clone());
        assert_eq!(r["isError"], false, "{r}");
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    assert!(output.next().is_none());
}
