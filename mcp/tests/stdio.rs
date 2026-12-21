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
    assert_eq!(receive()["result"]["tools"].as_array().unwrap().len(), 3);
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
    drop(input);
    assert!(child.wait().unwrap().success());
    assert!(output.next().is_none());
}
