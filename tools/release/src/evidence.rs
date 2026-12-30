//! Offline release gate. Live measurements run separately against authorized inputs.
use super::{Repo, Result, Value};
use std::collections::BTreeSet;

const SYSTEMS: [&str; 5] = ["catalogue", "orbit", "environment", "weather", "debris"];

pub(super) fn check(repo: &Repo<'_>, version: &str) -> Result<()> {
    let path = format!("docs/acceptance/{version}.json");
    repo.git(&["ls-files", "--error-unmatch", "--", &path])?;
    let raw = repo.read(&path)?;
    let doc: Value = serde_json::from_str(&raw)?;
    validate(&doc, version)?;
    println!("Stage evidence OK · {path}");
    Ok(())
}

fn required<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    let s = value[key].as_str().unwrap_or_default().trim();
    if s.is_empty()
        || matches!(
            s.to_ascii_lowercase().as_str(),
            "todo" | "tbd" | "待定" | "待补" | "-"
        )
    {
        return Err(format!("missing stage evidence: {key}").into());
    }
    Ok(s)
}

fn validate(doc: &Value, version: &str) -> Result<()> {
    if doc["version"] != version {
        return Err("stage evidence version mismatch".into());
    }
    let mut systems = BTreeSet::new();
    for stage in doc["stages"].as_array().ok_or("missing stages")? {
        let system = required(stage, "system")?;
        if !SYSTEMS.contains(&system) || !systems.insert(system) {
            return Err(format!("invalid or repeated system {system}").into());
        }
        for k in ["scope", "data", "algorithm", "reproduce", "limitations"] {
            required(stage, k)?;
        }
        let mut names = BTreeSet::new();
        for test in stage["checks"].as_array().ok_or("missing checks")? {
            let name = required(test, "metric")?;
            required(test, "unit")?;
            let actual = test["actual"]
                .as_f64()
                .ok_or("missing numeric measurement")?;
            let limit = test["limit"].as_f64().ok_or("missing numeric criterion")?;
            let pass = match required(test, "op")? {
                "eq" => test["actual"] == test["limit"],
                "le" => actual <= limit,
                "ge" => actual >= limit,
                _ => return Err("invalid comparison".into()),
            };
            if !pass || !names.insert(name) {
                return Err(format!("{system}: failed or repeated metric {name}").into());
            }
        }
        if names.is_empty() {
            return Err(format!("{system}: no measurements").into());
        }
    }
    if systems.is_empty() {
        return Err("no stage evidence".into());
    }
    Ok(())
}

#[test]
fn refuses_incomplete_or_failed_stages() {
    use serde_json::json;
    let valid = json!({"version":"0.1.311","stages":[{"system":"orbit","scope":"historical replay","data":"Sentinel","algorithm":"SGP4","reproduce":"leo-assessment","limitations":"two objects","checks":[{"metric":"samples","unit":"count","actual":8,"op":"ge","limit":2}]}]});
    let check = |v: &Value| validate(v, "0.1.311");
    check(&valid).unwrap();
    for (path, bad) in [
        ("/version", json!("0.1.310")),
        ("/stages", json!([])),
        ("/stages/0/system", json!("other")),
        ("/stages/0/data", json!(" ")),
        ("/stages/0/algorithm", json!("TODO")),
        ("/stages/0/checks", json!([])),
        ("/stages/0/checks/0/actual", json!(0)),
        ("/stages/0/checks/0/limit", Value::Null),
        ("/stages/0/checks/0/op", json!("le")),
        ("/stages/0/checks/0/op", json!("unknown")),
    ] {
        let mut doc = valid.clone();
        *doc.pointer_mut(path).unwrap() = bad;
        assert!(check(&doc).is_err(), "{path}");
    }
}
