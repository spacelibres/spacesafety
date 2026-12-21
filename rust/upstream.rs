use crate::Result;
use serde_json::{Value, json};
use std::process::Command;

const REPO: &str = "https://github.com/spacelibres/STKCraft-SpaceEnv.git";

pub fn check() -> Result<Value> {
    let output = Command::new("git")
        .args([
            "ls-remote",
            "--exit-code",
            REPO,
            "refs/heads/main",
            "refs/tags/v*",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()?;
    if !output.status.success() {
        return Err("unable to read SpaceEnv refs, upstream status unknown".into());
    }
    compare(
        std::str::from_utf8(&output.stdout)?,
        env!("SPACEENV_COMMIT"),
    )
}
fn compare(refs: &str, locked: &str) -> Result<Value> {
    let mut head = None;
    let mut versions = std::collections::BTreeMap::new();
    for line in refs.lines() {
        let (oid, name) = line.split_once('\t').ok_or("malformed git ref")?;
        if oid.len() != 40 || !oid.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("invalid object id".into());
        }
        if name == "refs/heads/main" {
            head = Some(oid)
        }
        if let Some(raw) = name.strip_prefix("refs/tags/v") {
            let tag = raw.trim_end_matches("^{}");
            let Ok(nums) = tag
                .split('.')
                .map(str::parse::<u64>)
                .collect::<std::result::Result<Vec<_>, _>>()
            else {
                continue;
            };
            let Ok(key) = <[u64; 3]>::try_from(nums) else {
                continue;
            };
            let entry = versions.entry(key).or_insert((tag, oid));
            if raw != tag {
                entry.1 = oid
            }
        }
    }
    let head = head.ok_or("missing main")?;
    let (_, (version, commit)) = versions.last_key_value().ok_or("no stable tags")?;
    Ok(
        json!({"repository":REPO,"main":head,"latest_release":version,"release_commit":commit,"review_required":head!=locked||*commit!=locked,"compare":format!("https://github.com/spacelibres/STKCraft-SpaceEnv/compare/{locked}...{head}")}),
    )
}

#[test]
fn annotated_tag_and_unreleased_head() {
    let old = "a".repeat(40);
    let new = "b".repeat(40);
    let refs = format!(
        "{old}\trefs/tags/v0.1.9\n{old}\trefs/tags/v0.1.10\n{new}\trefs/tags/v0.1.10^{{}}\n{old}\trefs/tags/v0.1.11-rc1\n{new}\trefs/heads/main"
    );
    let status = compare(&refs, &new).unwrap();
    assert_eq!(status["latest_release"], "0.1.10");
    assert_eq!(status["review_required"], false);
    assert_eq!(
        compare(
            &refs.replace(&format!("{new}\trefs/heads"), &format!("{old}\trefs/heads")),
            &new
        )
        .unwrap()["review_required"],
        true
    );
    assert!(compare("", &new).is_err());
}
