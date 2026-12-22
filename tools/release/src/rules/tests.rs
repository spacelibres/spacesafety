use super::*;

fn words() -> Value {
    Value::Object(
        locales::LANGS
            .into_iter()
            .map(|lang| (lang.to_owned(), serde_json::json!({"title":"OK"})))
            .collect(),
    )
}
#[test]
fn language_inventory_and_direct_use() -> Result<()> {
    let load = |w: &Value| locales::Catalog::load(&w.to_string());
    let mut catalog = load(&words())?;
    let file = "app/src/http/web/page.rs";
    catalog.references(file, r#"self.t("title")"#)?;
    assert_eq!(catalog.used.len(), 1);
    assert!(catalog.references(file, r#"t("all.missing")"#).is_err());
    for invalid in [
        serde_json::json!({}),
        serde_json::json!({"title":" "}),
        serde_json::json!({"title":"ok","extra":"x"}),
    ] {
        let mut w = words();
        w["fr"] = invalid;
        assert!(load(&w).is_err());
    }
    let mut w = words();
    w.as_object_mut().unwrap().remove("he");
    assert!(load(&w).is_err());
    Ok(())
}

fn fake_token() -> String {
    ["eyJabcdefghij", "eyJabcdefghij", "1234567890"].join(".")
}
#[test]
fn scripts_paths_and_redaction() {
    for name in [
        ".env.local",
        "certs/dev.key",
        "data/ephemeris-cache/sample",
        "test.sqlite-wal",
        "test.sqlite",
        "lib/task.py",
        "src/__pycache__/test",
    ] {
        assert!(path_policy(name).is_err(), "{name}");
    }
    for suffix in [" -c", " -m", "3.11 a.py", "3 - <<EOF"] {
        assert!(inspect("tools/code.rs", &format!("python{suffix}")).is_err())
    }
    assert!(inspect("app/build.rs", &format!("Command::new(\"{}\")", "python3")).is_err());
    assert!(inspect("tools/readme.md", "Python is a language").is_ok());
    assert!(
        !inspect("lib/lib.rs", &fake_token())
            .unwrap_err()
            .to_string()
            .contains("eyJ")
    );
    assert!(ignore_rules("core/").is_err());
    assert!(ignore_rules("lib").is_err());
    assert!(ignore_rules("# app\n/data/\napp/target/").is_ok());
}

#[test]
fn staged_content_is_checked_even_after_worktree_edit() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "spacesafety-rules-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::create_dir(&dir)?;
    let repo = Repo(&dir);
    repo.git(&["init", "-b", "main"])?;
    for name in REQUIRED.iter().copied().chain([
        "src/lib/core/1.ts",
        "src/lib/core/2.ts",
        "src/lib/core/3.ts",
        "src/lib/core/4.ts",
        "app/src/http/web/words.json",
        ".gitignore",
    ]) {
        let p = dir.join(name);
        fs::create_dir_all(p.parent().unwrap())?;
        fs::write(
            p,
            if name.ends_with("words.json") {
                words().to_string()
            } else {
                String::new()
            },
        )?;
    }
    let file = dir.join("lib/lib.rs");
    fs::write(&file, fake_token())?;
    repo.git(&["add", "-f", "."])?;
    fs::write(&file, "")?;
    assert!(repo.rules().unwrap_err().to_string().contains("credential"));
    repo.git(&["add", "lib/lib.rs"])?;
    repo.rules()?;
    fs::write(&file, fake_token())?;
    assert!(repo.rules().unwrap_err().to_string().contains("credential"));
    fs::write(&file, "")?;
    fs::write(dir.join(".gitignore"), "core/")?;
    assert!(repo.rules().unwrap_err().to_string().contains("unanchored"));
    fs::write(dir.join(".gitignore"), "")?;
    fs::write(dir.join("lib/test.py"), "")?;
    assert!(repo.rules().unwrap_err().to_string().contains("Python"));
    fs::remove_file(dir.join("lib/test.py"))?;
    repo.git(&["rm", "--cached", "lib/lib.rs"])?;
    assert!(
        repo.rules()
            .unwrap_err()
            .to_string()
            .contains("missing tracked")
    );
    fs::remove_dir_all(dir)?;
    Ok(())
}
