//! Build the two Wasm features independently. Never publish half a pair.
use super::*;
const NAMES: [&str; 4] = [
    "spaceeyes.js",
    "spaceeyes_bg.wasm",
    "mesh.js",
    "mesh_bg.wasm",
];
const SOURCE: &str = "spaceeyes-7abf098a";
fn source(target: &Path, archive: Option<&Path>) -> Result<()> {
    let root = target.join(SOURCE);
    if root.try_exists()? {
        return assets::verify(&root);
    }
    let input = archive.ok_or("first viewer-build requires the SpaceEyes tar.gz")?;
    let tmp = target.join(format!(".eyes-{}", std::process::id()));
    if tmp.try_exists()? {
        return Err("source staging path is in use".into());
    }
    assets::prepare(input, &tmp)?;
    fs::rename(tmp, root)?;
    Ok(())
}
fn compile(root: &Path, out: &Path) -> Result<()> {
    if run(Command::new("wasm-bindgen").arg("--version"))? != "wasm-bindgen 0.2.129" {
        return Err("install wasm-bindgen-cli 0.2.129".into());
    }
    let target = root.join("target");
    let license = fs::read_to_string(target.join(SOURCE).join("LICENSE"))?;
    for (name, feature, class, limit) in [
        ("spaceeyes", "globe", "Globe", 2_621_440),
        ("mesh", "mesh", "Model", 524_288),
    ] {
        run(Command::new("cargo").current_dir(root).args([
            "build",
            "--manifest-path",
            "viewer/Cargo.toml",
            "--locked",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--no-default-features",
            "--features",
            feature,
            "--target-dir",
            "target",
        ]))?;
        run(Command::new("wasm-bindgen")
            .current_dir(root)
            .args([
                "--target",
                "web",
                "--no-typescript",
                "--out-name",
                name,
                "--out-dir",
            ])
            .arg(out)
            .arg("target/wasm32-unknown-unknown/release/spacesafety_viewer.wasm"))?;
        let wasm = out.join(format!("{name}_bg.wasm"));
        let js = out.join(format!("{name}.js"));
        let len = wasm.metadata()?.len();
        if len > limit || !fs::read(wasm)?.starts_with(b"\0asm\x01\0\0\0") {
            return Err(format!("invalid or oversized {name} Wasm").into());
        }
        let binding = fs::read_to_string(&js)?;
        if binding.len() > 96 * 1024
            || !binding.contains(&format!("export class {class} "))
            || !binding.contains(&format!("{name}_bg.wasm"))
        {
            return Err(format!("invalid {name} bindings").into());
        }
        if feature == "globe" {
            fs::write(js, format!("/*! SpaceEyes\n{license}\n*/\n{binding}"))?;
        }
        println!("{name} · {len} bytes Wasm");
    }
    Ok(())
}
fn known(dir: &Path) -> Result<()> {
    if !dir.symlink_metadata()?.is_dir() {
        return Err("unexpected viewer directory".into());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() || !NAMES.iter().any(|n| entry.file_name() == *n) {
            return Err("unexpected file in viewer directory, keeping original".into());
        }
    }
    Ok(())
}
fn publish(target: &Path, stage: &Path) -> Result<()> {
    known(stage)?;
    if NAMES.iter().any(|n| !stage.join(n).is_file()) {
        return Err("incomplete viewer build".into());
    }
    let live = target.join("viewer");
    let old = target.join(".viewer-previous");
    if !live.try_exists()? {
        return Ok(fs::rename(stage, live)?);
    }
    known(&live)?;
    if old.try_exists()? {
        return Err("previous viewer backup exists".into());
    }
    fs::rename(&live, &old)?;
    if let Err(e) = fs::rename(stage, &live) {
        fs::rename(old, live)?;
        return Err(e.into());
    }
    for n in NAMES {
        let p = old.join(n);
        if p.is_file() {
            fs::remove_file(p)?
        }
    }
    fs::remove_dir(old)?;
    Ok(())
}
pub fn build(root: &Path, archive: Option<&Path>) -> Result<()> {
    let target = root.join("target");
    fs::create_dir_all(&target)?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(target.join(".viewer.lock"))?;
    lock.try_lock().map_err(|_| "viewer build already active")?;
    let backup = target.join(".viewer-previous");
    let live = target.join("viewer");
    if backup.try_exists()? && !live.try_exists()? {
        known(&backup)?;
        fs::rename(backup, live)?;
    }
    source(&target, archive)?;
    let stage = target.join(format!(".viewer-{}", std::process::id()));
    fs::create_dir(&stage)?;
    let result = compile(root, &stage).and_then(|_| publish(&target, &stage));
    if result.is_err() && stage.is_dir() {
        fs::remove_dir_all(stage)?
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_previous_on_incomplete_build_and_foreign_files() -> Result<()> {
        let root = std::env::temp_dir().join(format!("ss-viewer-{}", std::process::id()));
        fs::create_dir(&root)?;
        let live = root.join("viewer");
        let stage = root.join("stage");
        fs::create_dir(&live)?;
        fs::create_dir(&stage)?;
        fs::write(live.join(NAMES[0]), "previous")?;
        assert!(publish(&root, &stage).is_err());
        for n in NAMES {
            fs::write(stage.join(n), "new")?
        }
        fs::write(live.join("user"), "keep")?;
        assert!(publish(&root, &stage).is_err());
        assert_eq!(fs::read_to_string(live.join(NAMES[0]))?, "previous");
        fs::remove_file(live.join("user"))?;
        publish(&root, &stage)?;
        for n in NAMES {
            assert_eq!(fs::read_to_string(live.join(n))?, "new")
        }
        fs::remove_dir_all(root)?;
        Ok(())
    }
    #[test]
    #[ignore = "requires original SpaceEyes tarball"]
    fn offline_cache_requires_license() -> Result<()> {
        let target = std::env::temp_dir().join(format!("ss-cache-{}", std::process::id()));
        fs::create_dir(&target)?;
        assert!(source(&target, None).is_err());
        source(
            &target,
            Some(Path::new(&std::env::var("SS_TEST_SPACEEYES")?)),
        )?;
        source(&target, None)?;
        fs::remove_file(target.join(SOURCE).join("LICENSE"))?;
        assert!(source(&target, None).is_err());
        fs::remove_dir_all(target)?;
        Ok(())
    }
}
