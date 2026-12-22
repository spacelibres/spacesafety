use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn stdio_process() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_spacesafety-mcp"))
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
    assert_eq!(receive()["result"]["tools"].as_array().unwrap().len(), 6);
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
            "screen" => assert_eq!(data["events"][0]["distance_m"], 0.),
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
