//! Supervise only our own archive loop. Stale lock files have no authority.
use super::*;
use std::{
    fs::{self, File},
    io::Write,
    process::{Command, Stdio},
};
pub(super) const LOCK: &str = "data/archive/.schedule-loop.lock";

fn active(path: &Path) -> Result<bool> {
    let f = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    match f.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

fn quote(s: &str) -> Result<String> {
    if s.contains(['%', '\r', '\n']) {
        return Err("unsupported cron path".into());
    }
    Ok(format!("'{}'", s.replace('\'', "'\\''")))
}
fn entry(old: &str, dir: &str, exe: &str) -> Result<Option<String>> {
    let prefix = format!("* * * * * cd {} && ", quote(dir)?);
    let line = format!("{prefix}{} schedule-keepalive >/dev/null 2>&1", quote(exe)?);
    let legacy = format!(
        "* * * * * cd {dir} && /usr/bin/env npm run --silent schedule:keepalive >/dev/null 2>&1"
    );
    if old.lines().any(|s| s == line) {
        return Ok(None);
    }
    if old.lines().any(|s| s == legacy) {
        return Ok(Some(
            old.split_inclusive('\n')
                .map(|s| {
                    if s.trim_end() == legacy {
                        format!("{line}\n")
                    } else {
                        s.to_owned()
                    }
                })
                .collect(),
        ));
    }
    let separator = if old.is_empty() || old.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    Ok(Some(format!("{old}{separator}{line}\n")))
}
fn install() -> Result<()> {
    let read = Command::new("crontab")
        .env("LC_ALL", "C")
        .arg("-l")
        .output()?;
    let old = if read.status.success() {
        String::from_utf8(read.stdout)?
    } else if read.status.code() == Some(1)
        && String::from_utf8_lossy(&read.stderr)
            .trim()
            .starts_with("no crontab for ")
    {
        String::new()
    } else {
        return Err("cannot read crontab".into());
    };
    let dir = std::env::current_dir()?;
    let exe = std::env::current_exe()?;
    if let Some(text) = entry(
        &old,
        dir.to_str().ok_or("invalid directory")?,
        exe.to_str().ok_or("invalid executable")?,
    )? {
        let mut child = Command::new("crontab")
            .arg("-")
            .stdin(Stdio::piped())
            .spawn()?;
        let write = child
            .stdin
            .take()
            .ok_or("missing pipe")?
            .write_all(text.as_bytes());
        let status = child.wait()?;
        write?;
        if !status.success() {
            return Err("cannot install crontab".into());
        }
    }
    Ok(())
}
pub(crate) fn run(args: &[String]) -> Result<()> {
    let path = Path::new(LOCK);
    match args {
        [a] if a == "--status" => {
            let running = active(path)?;
            println!("{}", json!({"running":running}));
            if !running {
                return Err("archive loop inactive".into());
            }
            return Ok(());
        }
        [] => {}
        [a] if a == "--install" => {}
        _ => return Err("invalid keepalive option".into()),
    }
    if !cfg!(target_os = "linux") {
        return Err("keepalive launch and cron require Linux".into());
    }
    if !args.is_empty() {
        return install();
    }
    if active(path)? {
        return Ok(());
    }
    fs::create_dir_all("data/logs")?;
    let log = File::options()
        .create(true)
        .append(true)
        .open("data/logs/data-schedule.log")?;
    let mut cmd = Command::new(std::env::current_exe()?);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd
        .args(["data-schedule", "--archive", "--loop"])
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()?;
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(100));
        if active(path)? {
            return Ok(());
        }
        if child.try_wait()?.is_some() {
            break;
        }
    }
    Err("archive loop did not acquire its lock".into())
}

#[test]
fn lifetime_and_cron() -> Result<()> {
    let t = tempfile::tempdir()?;
    let path = t.path().join("lock");
    assert!(!active(&path)? && !path.exists());
    let guard = sweep::lock(&path)?;
    assert!(active(&path)?);
    drop(guard);
    assert!(!active(&path)?);
    let old = "# unrelated\n* * * * * cd /dir && /usr/bin/env npm run --silent schedule:keepalive >/dev/null 2>&1\n";
    let new = entry(old, "/dir", "/my exe")?.unwrap();
    assert!(new.starts_with("# unrelated\n") && !new.contains("npm"));
    assert!(entry(&new, "/dir", "/my exe")?.is_none());
    assert!(entry("", "/bad%", "/exe").is_err());
    assert_eq!(quote("a'b")?, "'a'\\''b'");
    Ok(())
}
