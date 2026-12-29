//! One private Cargo cache per verification run. Never clean the user's target.
use super::{Command, Path, Result};
use tempfile::{Builder, TempDir};

struct Validation {
    cache: TempDir,
}

impl Validation {
    fn new() -> Result<Self> {
        Ok(Self {
            cache: Builder::new().prefix("spacesafety-verify-").tempdir()?,
        })
    }

    fn command(&self, root: &Path, package: &str, step: &str, features: Option<&str>) -> Command {
        let mut cmd = Command::new("cargo");
        cmd.current_dir(root)
            .env("CARGO_TARGET_DIR", self.cache.path())
            .env("CARGO_BUILD_BUILD_DIR", self.cache.path())
            .env("CARGO_INCREMENTAL", "0")
            .arg(step)
            .arg("--manifest-path")
            .arg(Path::new(package).join("Cargo.toml"));
        if step == "fmt" {
            cmd.arg("--check");
            return cmd;
        }
        cmd.arg("--locked");
        if let Some(list) = features {
            cmd.args(["--features", list]);
        }
        if features == Some("http") {
            cmd.env("SPACE_SAFETY_WEB_ASSETS", "1");
        }
        if step == "clippy" {
            cmd.args(["--all-targets", "--", "-D", "warnings"]);
        }
        cmd
    }

    fn run(&self, root: &Path) -> Result<()> {
        for package in [
            ".",
            "catalogue",
            "gp",
            "app",
            "mcp",
            "viewer",
            "tools/release",
        ] {
            let extra = match package {
                "app" => Some("http"),
                "mcp" => Some("catalogue"),
                _ => None,
            };
            for features in std::iter::once(None).chain(extra.map(Some)) {
                for step in ["fmt", "test", "clippy"] {
                    if features.is_some() && step == "fmt" {
                        continue;
                    }
                    let label = format!("{package} {step} {}", features.unwrap_or("default"));
                    println!("checking {label}");
                    if !self
                        .command(root, package, step, features)
                        .status()?
                        .success()
                    {
                        return Err(format!("verification failed for {label}").into());
                    }
                }
            }
        }
        Ok(())
    }

    fn finish(self, result: Result<()>) -> Result<()> {
        let path = self.cache.path().to_owned();
        self.cache.close().map_err(|e| {
            format!(
                "could not reclaim verification cache {}: {e}",
                path.display()
            )
        })?;
        result
    }
}

pub(super) fn check(root: &Path) -> Result<()> {
    let job = Validation::new()?;
    println!(
        "temporary verification cache {}",
        job.cache.path().display()
    );
    let result = job.run(root);
    job.finish(result)?;
    println!("Rust verification OK, temporary cache removed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disposable_target_on_success_and_failure() -> Result<()> {
        let repo = tempfile::tempdir()?;
        let keep = repo.path().join("target/viewer");
        std::fs::create_dir_all(&keep)?;
        std::fs::write(keep.join("asset"), b"kept")?;
        for fail in [false, true] {
            let job = Validation::new()?;
            let dir = job.cache.path().to_owned();
            std::fs::write(dir.join("build"), b"test")?;
            let cmd = job.command(repo.path(), "app", "test", Some("http"));
            let vars = cmd.get_envs().collect::<std::collections::BTreeMap<_, _>>();
            for name in ["CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"] {
                assert_eq!(vars[std::ffi::OsStr::new(name)], Some(dir.as_os_str()));
            }
            assert_eq!(
                vars[std::ffi::OsStr::new("CARGO_INCREMENTAL")],
                Some(std::ffi::OsStr::new("0"))
            );
            let outcome = job.finish(if fail {
                Err("test failure".into())
            } else {
                Ok(())
            });
            assert_eq!(outcome.is_err(), fail);
            assert!(!dir.exists());
            assert_eq!(std::fs::read(keep.join("asset"))?, b"kept");
        }
        Ok(())
    }
}
