//! Local JSON-RPC over stdio. Optional host-configured catalogue, no network.
#![forbid(unsafe_code)]
mod catalogue;
mod gp;
mod satcat;
mod tools;
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
const LIMIT: u64 = 1024 * 1024;

#[derive(Default)]
enum Session {
    #[default]
    New,
    Negotiated,
    Ready,
}
fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
impl Session {
    fn handle(&mut self, message: Value) -> Option<Value> {
        let id = message["id"].clone();
        if message["jsonrpc"] != "2.0"
            || !message["method"].is_string()
            || !(id.is_null() || id.is_string() || id.is_i64() || id.is_u64())
        {
            return Some(error(Value::Null, -32600, "Invalid Request"));
        }
        let method = message["method"].as_str()?;
        if message.get("id").is_none() {
            if method == "notifications/initialized" && matches!(self, Self::Negotiated) {
                *self = Self::Ready
            }
            return None;
        }
        let params = &message["params"];
        let result = match method {
            "initialize" if matches!(self, Self::New) => {
                let Some(version) = params["protocolVersion"].as_str() else {
                    return Some(error(id, -32602, "Missing protocolVersion"));
                };
                let protocol = match version {
                    "2025-06-18" | "2025-03-26" | "2024-11-05" => version,
                    _ => "2025-11-25",
                };
                *self = Self::Negotiated;
                json!({"protocolVersion":protocol,"capabilities":{"tools":{"listChanged":false}},
 "serverInfo":{"name":"spacesafety","version":env!("CARGO_PKG_VERSION")}})
            }
            "ping" => json!({}),
            _ if !matches!(self, Self::Ready) => {
                return Some(error(id, -32002, "Initialize first"));
            }
            "tools/list" => tools::list(),
            "tools/call" => {
                let name = match params["name"].as_str() {
                    Some(
                        n @ ("propagate_gp"
                        | "inspect_starlink_manifest"
                        | "check_norad_candidates"
                        | "propagate"
                        | "closest"
                        | "screen"
                        | "screen_batch"
                        | "compare_gp"
                        | "compare_sources"
                        | "compare_arc"
                        | "inspect_tle"
                        | "classify_pc"
                        | "classify_satcat"
                        | "fuse_catalogue"
                        | "compare_predictions"),
                    ) => n,
                    Some(n @ ("catalogue_object" | "catalogue_source" | "leo_assessment"))
                        if catalogue::enabled() =>
                    {
                        n
                    }
                    _ => return Some(error(id, -32602, "Unknown tool")),
                };
                if !params["arguments"].is_object() {
                    return Some(error(id, -32602, "Expected arguments object"));
                }
                match tools::call(name, params["arguments"].clone()) {
                    Ok(value) => {
                        json!({"content":[{"type":"text","text":value.to_string()}],"structuredContent":value,"isError":false})
                    }
                    Err(e) => {
                        json!({"content":[{"type":"text","text":e.to_string()}],"isError":true})
                    }
                }
            }
            _ => return Some(error(id, -32601, "Method not found")),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}
fn serve(mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut session = Session::New;
    let mut line = Vec::new();
    loop {
        line.clear();
        if input
            .by_ref()
            .take(LIMIT + 1)
            .read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(());
        }
        let response = if line.len() as u64 > LIMIT {
            if line.last() != Some(&b'\n') {
                input.skip_until(b'\n')?;
            }
            Some(error(Value::Null, -32600, "Message exceeds 1 MiB"))
        } else {
            match serde_json::from_slice(&line) {
                Ok(value) => session.handle(value),
                Err(_) => Some(error(Value::Null, -32700, "Parse error")),
            }
        };
        if let Some(value) = response {
            serde_json::to_writer(&mut output, &value)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}
fn main() -> io::Result<()> {
    serve(io::stdin().lock(), io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lifecycle_and_recovery() {
        let mut input = vec![b'a'; LIMIT as usize + 2];
        input.extend_from_slice(br#"
{
{"jsonrpc":"2.0","id":1,"method":"tools/list"}
{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":3,"method":"tools/list"}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"propagate","arguments":{"position_km":[6900,0,0],"velocity_km_s":[0,5.3,5.4],"elapsed_s":600}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"propagate","arguments":{"path":"local"}}}
{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"other","arguments":{}}}
"#);
        let mut output = Vec::new();
        serve(input.as_slice(), &mut output).unwrap();
        let rows: Vec<Value> = output
            .lines()
            .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
            .collect();
        assert_eq!(rows.len(), 8);
        for (index, code) in [(0, -32600), (1, -32700), (2, -32002), (7, -32602)] {
            assert_eq!(rows[index]["error"]["code"], code)
        }
        assert_eq!(rows[3]["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(
            rows[4]["result"]["tools"].as_array().unwrap().len(),
            15 + 3 * usize::from(catalogue::enabled())
        );
        assert!(
            (rows[5]["result"]["structuredContent"]["position_km"][0]
                .as_f64()
                .unwrap()
                - 5443.93713047)
                .abs()
                < 1e-6
        );
        assert_eq!(rows[6]["result"]["isError"], true);
    }
    #[test]
    fn pair() {
        let point = |t, y| json!({"epoch_ms":t,"position_km":[6900,y,0],"velocity_km_s":[0,7.5,0]});
        let args = json!({"primary":[point(0,0),point(60000,0)],"secondary":[point(0,-300),point(60000,300)]});
        let a = tools::call("closest", args.clone()).unwrap();
        let b = tools::call("screen", args.clone()).unwrap();
        assert!(b.get("prefilter").is_none());
        let mut indexed = args;
        for ms in [0, 15000, 120000] {
            indexed["window_ms"] = json!(ms);
            let report = tools::call("screen", indexed.clone()).unwrap();
            assert_eq!(report["events"], b["events"]);
            assert_eq!(report["prefilter"]["excluded"], false);
            assert_eq!(report["prefilter"]["primary_windows"], usize::from(ms > 0));
        }
        assert!(tools::call("closest", indexed.clone()).is_err());
        for invalid in [json!(null), json!(-1), json!(0.5), json!(4294967296_u64)] {
            indexed["window_ms"] = invalid;
            assert!(tools::call("screen", indexed.clone()).is_err());
        }
        assert_eq!(a["approach"]["tca_epoch_ms"], 30000);
        assert_eq!(b["events"][0]["distance_m"], 0.);
        assert!(b["events"][0]["pc"].is_null());
    }
}
