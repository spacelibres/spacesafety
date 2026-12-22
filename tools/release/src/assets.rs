//! Extract only the audited Rust core from the pinned SpaceEyes archive.
use super::*;
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::io::Read;
const REV: &str = "7abf098a95a49bcb52e322ffe4b857652591da42";
const SHA: &str = "FAA4A549B137DFAE495A305DE546BAE40981F341BB65AFBBD43734D4E80AC710";

pub fn prepare(input: &Path, out: &Path) -> Result<()> {
    let mut bytes = Vec::new();
    fs::File::open(input)?
        .take(102_123_954)
        .read_to_end(&mut bytes)?;
    if bytes.len() != 102_123_953 || format!("{:X}", Sha256::digest(&bytes)) != SHA {
        return Err("unverified SpaceEyes archive".into());
    }
    let mut archive = tar::Archive::new(GzDecoder::new(bytes.as_slice()));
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
    println!("SpaceEyes {REV} · {}", out.display());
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
        fs::remove_dir_all(out)?;
        Ok(())
    }
}
