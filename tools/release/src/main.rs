//! Read-only audit. The core library has no dependency on Cargo, Git or this binary.
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    process::{Command, ExitCode},
};
mod assets;
mod evidence;
mod history;
mod rules;
#[cfg(test)]
mod tests;
mod validation;
mod vi;
mod viewer;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Refs = BTreeMap<String, String>;
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Candidate,
    Release,
    Verify,
}
struct Repo<'a>(&'a Path);

fn run(command: &mut Command) -> Result<String> {
    let output = command.output()?;
    if !output.status.success() {
        return Err(format!(
            "{command:?} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}
fn refs(raw: &str) -> Result<Refs> {
    let mut map = Refs::new();
    for line in raw.lines() {
        let (oid, name) = line.split_once('\t').ok_or("invalid Git ref response")?;
        if !matches!(oid.len(), 40 | 64)
            || !oid.bytes().all(|c| c.is_ascii_hexdigit())
            || map.insert(name.into(), oid.into()).is_some()
        {
            return Err(format!("invalid or duplicate ref {name}").into());
        }
    }
    Ok(map)
}
fn compare(local: &Refs, remote: &Refs) -> Result<()> {
    for (name, id) in local {
        if remote.get(name) != Some(id) {
            return Err(format!(
                "{name}: expected {id}, origin has {}",
                remote.get(name).map_or("no ref", String::as_str)
            )
            .into());
        }
    }
    if let Some(name) = remote.keys().find(|k| !local.contains_key(*k)) {
        return Err(format!("unexpected remote ref {name}").into());
    }
    Ok(())
}
impl Repo<'_> {
    fn command(&self) -> Command {
        let mut cmd = Command::new("git");
        cmd.current_dir(self.0).env("GIT_NO_REPLACE_OBJECTS", "1");
        for key in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        ] {
            cmd.env_remove(key);
        }
        cmd
    }
    fn git(&self, args: &[&str]) -> Result<String> {
        run(self.command().args(args))
    }
    fn read(&self, path: &str) -> Result<String> {
        Ok(fs::read_to_string(self.0.join(path))?)
    }
    fn manifests(&self) -> Result<String> {
        let package: Value = serde_json::from_str(&self.read("package.json")?)?;
        let version = package["version"]
            .as_str()
            .ok_or("missing package version")?;
        let lock: Value = serde_json::from_str(&self.read("package-lock.json")?)?;
        if lock["version"] != version || lock["packages"][""]["version"] != version {
            return Err("package-lock.json version mismatch".into());
        }
        for dir in [
            ".",
            "app",
            "catalogue",
            "gp",
            "mcp",
            "tools/release",
            "viewer",
        ] {
            let cwd = self.0.join(dir);
            let info: Value =
                serde_json::from_str(&run(Command::new("cargo").current_dir(&cwd).args([
                    "metadata",
                    "--format-version",
                    "1",
                    "--no-deps",
                    "--locked",
                    "--offline",
                ]))?)?;
            let pkg = &info["packages"][0];
            let name = pkg["name"].as_str().ok_or("missing Cargo package")?;
            if pkg["version"] != version {
                return Err(format!("{dir}/Cargo.toml expected {version}").into());
            }
            let lock = fs::read_to_string(cwd.join("Cargo.lock"))?.replace("\r\n", "\n");
            // Cargo-generated lock records put name and version first.
            if !lock.contains(&format!(
                "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n"
            )) {
                return Err(format!("{dir}/Cargo.lock expected {name} {version}").into());
            }
        }
        Ok(version.to_owned())
    }
    fn check(&self, mode: Mode, version: &str) -> Result<usize> {
        if mode != Mode::Candidate
            && !self
                .git(&["status", "--porcelain", "--untracked-files=all"])?
                .is_empty()
        {
            return Err("dirty worktree".into());
        }
        let mut local = refs(&self.git(&[
            "for-each-ref",
            "--format=%(objectname)%09%(refname)",
            "refs/tags/",
        ])?)?;
        let tags: Vec<_> = local
            .keys()
            .filter_map(|s| s.strip_prefix("refs/tags/v"))
            .collect();
        history::entries(&self.read("CHANGELOG.md")?, version, &tags, mode)?;
        self.history(&tags)?;
        let count = tags.len();
        let head = self.git(&["rev-parse", "HEAD"])?;
        if tags.contains(&version)
            && self.git(&["rev-parse", &format!("refs/tags/v{version}^{{commit}}")])? != head
        {
            return Err(format!("v{version} does not point to HEAD").into());
        }
        if mode == Mode::Verify {
            if self.git(&["symbolic-ref", "HEAD"])? != "refs/heads/main"
                || self.git(&["rev-parse", "--symbolic-full-name", "@{u}"])?
                    != "refs/remotes/origin/main"
            {
                return Err("expected main tracking origin/main".into());
            }
            if self.git(&["rev-parse", "@{u}"])? != head {
                return Err("local origin/main differs from HEAD".into());
            }
            local.insert("refs/heads/main".into(), head);
            let remote = refs(&self.git(&[
                "ls-remote",
                "--refs",
                "origin",
                "refs/heads/main",
                "refs/tags/*",
            ])?)?;
            compare(&local, &remote)?;
        }
        Ok(count)
    }
}
fn audit() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [cmd, input, out] = args.as_slice()
        && cmd == "viewer-assets"
    {
        return assets::prepare(Path::new(input), Path::new(out));
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    if args.first().is_some_and(|s| s == "viewer-build") && args.len() <= 2 {
        return viewer::build(&root, args.get(1).map(Path::new));
    }
    if args == ["check-rust"] {
        return validation::check(&root);
    }
    let repo = Repo(&root);
    if args == ["vi"] {
        return repo.vi();
    }
    let mode = match args.first().map(String::as_str).filter(|_| args.len() == 1) {
        Some("candidate") => Mode::Candidate,
        Some("release") => Mode::Release,
        Some("verify") => Mode::Verify,
        _ => return Err("usage: spacesafety-release candidate|release|verify|vi|check-rust|viewer-build [spaceeyes.tar.gz]|viewer-assets <spaceeyes.tar.gz> <new-dir>".into()),
    };
    let version = repo.manifests()?;
    evidence::check(&repo, &version)?;
    repo.rules()?;
    repo.vi()?;
    let count = repo.check(mode, &version)?;
    println!(
        "{} OK · v{version} · {count} historical tags{}",
        args[0],
        if mode == Mode::Verify {
            " · origin/main and all tag objects verified"
        } else {
            " · local only"
        }
    );
    Ok(())
}
fn main() -> ExitCode {
    match audit() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("release audit failed: {err}");
            ExitCode::FAILURE
        }
    }
}
