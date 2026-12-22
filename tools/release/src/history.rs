use super::*;
use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader, Write},
    process::Stdio,
};

fn versions(log: &str) -> impl Iterator<Item = &str> {
    log.lines()
        .filter_map(|line| line.strip_prefix("## [")?.split_once(']').map(|(v, _)| v))
}
fn patch(s: &str) -> Result<u32> {
    let n: u32 = s.strip_prefix("0.1.").ok_or("expected 0.1.x")?.parse()?;
    if s != format!("0.1.{n}") {
        return Err(format!("invalid patch {s}").into());
    }
    Ok(n)
}
pub(super) fn entries(log: &str, version: &str, tags: &[&str], mode: Mode) -> Result<()> {
    let list: Vec<_> = versions(log).collect();
    if tags.is_empty() || list.first() != Some(&version) {
        return Err("missing history or newest CHANGELOG entry mismatch".into());
    }
    let mut seen = BTreeSet::new();
    let mut expected = Some(patch(version)?);
    for v in &list {
        let n = patch(v)?;
        if expected != Some(n) || !seen.insert(*v) {
            return Err(format!("duplicate or out-of-order CHANGELOG at {v}").into());
        }
        expected = n.checked_sub(1);
    }
    if expected.is_some() {
        return Err("incomplete CHANGELOG".into());
    }
    for tag in tags {
        if !seen.contains(tag) {
            return Err(format!("missing entry for v{tag}").into());
        }
    }
    for v in list {
        if tags.contains(&v) || matches!(v, "0.1.0" | "0.1.15" | "0.1.17") {
            continue;
        }
        if v == version
            && mode == Mode::Candidate
            && tags.contains(&format!("0.1.{}", patch(v)? - 1).as_str())
        {
            continue;
        }
        return Err(format!("missing tag v{v}").into());
    }
    if mode != Mode::Candidate && !tags.contains(&version) {
        return Err(format!("missing HEAD tag v{version}").into());
    }
    Ok(())
}

// Keep only one blob in memory, including on Windows with CRLF checkouts.
fn blob(input: &mut impl Write, output: &mut impl BufRead, path: &str) -> Result<String> {
    writeln!(input, "{path}")?;
    input.flush()?;
    let mut header = String::new();
    output.read_line(&mut header)?;
    let parts: Vec<_> = header.split_whitespace().collect();
    let [_, "blob", size] = parts.as_slice() else {
        return Err(format!("missing blob {path}").into());
    };
    let len: usize = size.parse()?;
    if len > 16 * 1024 * 1024 {
        return Err(format!("oversized release metadata {path}").into());
    }
    let mut bytes = vec![0; len + 1];
    output.read_exact(&mut bytes)?;
    if bytes.pop() != Some(b'\n') {
        return Err("invalid batch delimiter".into());
    }
    Ok(String::from_utf8(bytes)?)
}
impl Repo<'_> {
    pub(super) fn blobs(
        &self,
        inspect: impl FnOnce(&mut dyn FnMut(&str) -> Result<String>) -> Result<()>,
    ) -> Result<()> {
        let mut child = self
            .command()
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let result = (|| -> Result<()> {
            let mut input = child.stdin.take().ok_or("missing git stdin")?;
            let mut output = BufReader::new(child.stdout.take().ok_or("missing git stdout")?);
            inspect(&mut |path| blob(&mut input, &mut output, path))
        })();
        let status = child.wait()?;
        result?;
        if !status.success() {
            return Err("git cat-file failed".into());
        }
        Ok(())
    }
    pub(super) fn history(&self, tags: &[&str]) -> Result<()> {
        self.blobs(|read| {
            for v in tags {
                let path = format!("refs/tags/v{v}");
                let package: Value = serde_json::from_str(&read(&format!("{path}:package.json"))?)?;
                if package["version"] != *v {
                    return Err(format!("{path}: package.json mismatch").into());
                }
                let log = read(&format!("{path}:CHANGELOG.md"))?;
                if versions(&log).next() != Some(*v) {
                    return Err(format!("{path}: CHANGELOG mismatch").into());
                }
            }
            Ok(())
        })
    }
}
