//! Extract only the audited Rust core from the pinned SpaceEyes archive.
use super::*;
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::io::{Read, Seek};
const REV: &str = "7abf098a95a49bcb52e322ffe4b857652591da42";
const SHA: &str = "FAA4A549B137DFAE495A305DE546BAE40981F341BB65AFBBD43734D4E80AC710";

pub fn prepare(input: &Path, out: &Path) -> Result<()> {
    let mut input = fs::File::open(input)?;
    let mut hash = Sha256::new();
    if std::io::copy(&mut (&mut input).take(102_123_954), &mut hash)? != 102_123_953
        || format!("{:X}", hash.finalize()) != SHA
    {
        return Err("unverified SpaceEyes archive".into());
    }
    input.rewind()?;
    let mut archive = tar::Archive::new(GzDecoder::new(input));
    fs::create_dir(out)?;
    let root = format!("spaceeyes-{REV}");
    for entry in archive.entries()? {
        let mut file = entry?;
        if !file.header().entry_type().is_file() {
            continue;
        }
        let path = file.path()?.strip_prefix(&root)?.to_owned();
        if path
            .components()
            .any(|p| !matches!(p, std::path::Component::Normal(_)))
        {
            return Err("invalid path".into());
        }
        if path.starts_with("core/src")
            || path == Path::new("core/Cargo.toml")
            || path == Path::new("LICENSE")
        {
            let dest = out.join(path);
            fs::create_dir_all(dest.parent().ok_or("missing parent")?)?;
            let mut f = fs::File::create_new(dest)?;
            std::io::copy(&mut file, &mut f)?;
        }
    }
    for p in ["core/Cargo.toml", "core/src/lib.rs", "LICENSE"] {
        if !out.join(p).is_file() {
            return Err(format!("missing {p}").into());
        }
    }
    verify(out)?;
    println!("SpaceEyes {REV} · {}", out.display());
    Ok(())
}

// Sorted slash-separated paths and uppercase content hashes from the verified archive.
const TREE: &str = "E723620F8FEED9B5E75275565E994EDE54E44A745EE34D2ECDE6863BF4CCAB8A";
pub fn verify(root: &Path) -> Result<()> {
    let mut pending = vec![root.to_owned()];
    let mut lines = Vec::new();
    let mut total = 0;
    while let Some(dir) = pending.pop() {
        if !dir.symlink_metadata()?.is_dir() {
            return Err("invalid SpaceEyes directory".into());
        }
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let relative = path.strip_prefix(root)?;
            let meta = path.symlink_metadata()?;
            if meta.is_dir()
                && (relative == Path::new("core") || relative.starts_with("core/src"))
                && relative.components().count() < 12
            {
                pending.push(path);
                continue;
            }
            if !meta.is_file() || lines.len() >= 47 || meta.len() > 724803 - total {
                return Err("unexpected SpaceEyes entry".into());
            }
            total += meta.len();
            let key = relative
                .to_str()
                .ok_or("invalid source path")?
                .replace(std::path::MAIN_SEPARATOR, "/");
            lines.push(format!("{key} {:X}", Sha256::digest(fs::read(path)?)));
        }
    }
    lines.sort();
    if format!("{:X}", Sha256::digest(lines.join("\n"))) != TREE {
        return Err("SpaceEyes sources or license differ from the verified archive".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unverified_input_before_creating_output() {
        let out = std::env::temp_dir().join(format!("eyes-reject-{}", std::process::id()));
        assert!(prepare(Path::new("Cargo.toml"), &out).is_err());
        assert!(!out.exists());
    }
    #[test]
    #[ignore = "requires original SpaceEyes tarball"]
    fn verified_archive() -> Result<()> {
        let out = std::env::temp_dir().join(format!("eyes-check-{}", std::process::id()));
        prepare(Path::new(&std::env::var("SS_TEST_SPACEEYES")?), &out)?;
        assert!(out.join("core/src/runtime.rs").is_file());
        assert!(!out.join("web").exists());
        assert!(prepare(Path::new(&std::env::var("SS_TEST_SPACEEYES")?), &out).is_err());
        fs::write(out.join("core/build.rs"), "")?;
        assert!(verify(&out).is_err());
        fs::remove_file(out.join("core/build.rs"))?;
        fs::write(out.join("core/src/lib.rs"), "changed")?;
        assert!(verify(&out).is_err());
        fs::remove_dir_all(out)?;
        Ok(())
    }
}
