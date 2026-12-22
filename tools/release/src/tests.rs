use super::*;

const LOG: &str = "## [0.1.2]\n## [0.1.1]\n## [0.1.0]\n";
#[test]
fn candidate_only_allows_the_next_patch() {
    let check = |s: &str, tags: &[&str], m| history::entries(s, "0.1.2", tags, m);
    assert!(check(LOG, &["0.1.1"], Mode::Candidate).is_ok());
    assert!(check(LOG, &["0.1.1"], Mode::Release).is_err());
    assert!(check(LOG, &["0.1.2"], Mode::Candidate).is_err());
    assert!(check(LOG, &["0.1.1", "0.1.3"], Mode::Candidate).is_err());
    assert!(check(&format!("{LOG}## [0.1.1]"), &["0.1.1"], Mode::Candidate).is_err());
    assert!(check("## [0.1.2]\n## [0.1.0]", &["0.1.1"], Mode::Candidate).is_err());
}
#[test]
fn malformed_and_extra_refs_fail() {
    assert!(refs("junk").is_err());
    let line = format!("{}\trefs/tags/v0.1.1", "a".repeat(40));
    assert!(refs(&format!("{line}\n{line}")).is_err());
    let tags = refs(&line).unwrap();
    assert!(compare(&Refs::new(), &tags).is_err());
    assert!(compare(&tags, &Refs::new()).is_err());
}
#[test]
fn real_git_checks_local_and_live_remote() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "spacesafety-release-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&dir)?;
    let repo = Repo(&dir);
    repo.git(&["init", "-b", "main"])?;
    repo.git(&["config", "user.name", "Test"])?;
    repo.git(&["config", "user.email", "test@example.invalid"])?;
    repo.git(&["config", "commit.gpgSign", "false"])?;
    repo.git(&["config", "tag.gpgSign", "false"])?;
    repo.git(&["init", "--bare", "remote.git"])?;
    fs::write(dir.join(".gitignore"), "/remote.git/\n")?;
    repo.git(&["remote", "add", "origin", "./remote.git"])?;
    let commit = |v: &str, log: &str| -> Result<()> {
        fs::write(dir.join("package.json"), format!(r#"{{"version":"{v}"}}"#))?;
        fs::write(dir.join("CHANGELOG.md"), log)?;
        repo.git(&["add", ".gitignore", "package.json", "CHANGELOG.md"])?;
        repo.git(&["commit", "-m", v])?;
        Ok(())
    };
    commit("0.1.1", LOG.split_once('\n').unwrap().1)?;
    repo.git(&["tag", "v0.1.1"])?;
    repo.git(&["push", "-u", "origin", "main", "--tags"])?;
    commit("0.1.2", LOG)?;
    let verify = || repo.check(Mode::Verify, "0.1.2");
    assert_eq!(repo.check(Mode::Candidate, "0.1.2")?, 1);
    assert!(verify().is_err());
    repo.git(&["tag", "-a", "v0.1.2", "-m", "two"])?;
    assert_eq!(repo.check(Mode::Release, "0.1.2")?, 2);
    assert!(verify().unwrap_err().to_string().contains("origin/main"));
    repo.git(&["push", "origin", "main", "--tags"])?;
    assert_eq!(verify()?, 2);
    fs::write(dir.join("dirty.txt"), "untracked")?;
    assert!(verify().unwrap_err().to_string().contains("dirty"));
    fs::remove_file(dir.join("dirty.txt"))?;
    // Change only the bare remote. The local tracking branch stays unchanged.
    let change = |name: &str, id: &str| repo.git(&["--git-dir=remote.git", "update-ref", name, id]);
    let first = repo.git(&["rev-parse", "HEAD~1"])?;
    let head = repo.git(&["rev-parse", "HEAD"])?;
    change("refs/heads/main", &first)?;
    assert!(
        verify()
            .unwrap_err()
            .to_string()
            .contains("refs/heads/main")
    );
    change("refs/heads/main", &head)?;
    change("refs/tags/v0.1.1", &head)?;
    assert!(
        verify()
            .unwrap_err()
            .to_string()
            .contains("refs/tags/v0.1.1")
    );
    change("refs/tags/v0.1.1", &first)?;
    repo.git(&["remote", "set-url", "origin", "./unreachable.git"])?;
    assert!(verify().unwrap_err().to_string().contains("ls-remote"));
    repo.git(&["tag", "-f", "v0.1.1", "HEAD"])?;
    assert!(
        repo.check(Mode::Release, "0.1.2")
            .unwrap_err()
            .to_string()
            .contains("package.json mismatch")
    );
    repo.git(&["tag", "-f", "v0.1.1", "HEAD~1"])?;
    repo.git(&["commit", "--allow-empty", "-m", "untagged"])?;
    assert!(
        repo.check(Mode::Release, "0.1.2")
            .unwrap_err()
            .to_string()
            .contains("HEAD")
    );
    commit("0.1.2", "## [0.1.1]")?;
    repo.git(&["tag", "-f", "v0.1.2"])?;
    commit("0.1.2", LOG)?;
    assert!(
        repo.check(Mode::Release, "0.1.2")
            .unwrap_err()
            .to_string()
            .contains("CHANGELOG mismatch")
    );
    fs::remove_dir_all(dir)?;
    Ok(())
}
