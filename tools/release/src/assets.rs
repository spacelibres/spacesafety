//! Prepare Cesium without evaluating JavaScript or unpacking arbitrary archive paths.
use super::*;
use flate2::read::GzDecoder;
use sha2::{Digest, Sha512};
use std::{collections::BTreeSet, io::Read, path::PathBuf};
#[cfg(test)]
mod tests;

const SHA512: &str = "86F2A45119E673C399F2A28DAF06B097F6228F0008B5A58B6E901D21534051738308B323A687783DB74BBB0A3C01BE844CBF75E4C5065763687071424427AAA8";
const SIZE: u64 = 23_325_866;
const NOTICES: [&str; 3] = ["LICENSE.md", "ThirdParty.json", "ThirdParty.extra.json"];

fn selected(name: &[u8]) -> Option<&'static str> {
    let path = std::str::from_utf8(name).ok()?.strip_prefix("package/")?;
    if let Some(rel) = path.strip_prefix("Build/Cesium/") {
        return viewer::FILES
            .iter()
            .find(|(file, _)| *file == rel)
            .map(|p| p.0);
    }
    NOTICES.into_iter().find(|file| *file == path)
}

fn extract(data: &[u8], dir: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(GzDecoder::new(data));
    let mut seen = BTreeSet::new();
    for item in archive.entries()? {
        let mut entry = item?;
        let Some(name) = selected(&entry.path_bytes()) else {
            continue;
        };
        if !entry.header().entry_type().is_file()
            || entry.size() > 8 * 1024 * 1024
            || !seen.insert(name)
        {
            return Err(format!("invalid archive member {name}").into());
        }
        let dest = dir.join(name);
        fs::create_dir_all(dest.parent().unwrap())?;
        let mut file = fs::File::create_new(dest)?;
        if std::io::copy(&mut entry, &mut file)? != entry.size() {
            return Err("short asset".into());
        }
    }
    if seen.len() != viewer::FILES.len() + NOTICES.len() {
        return Err("incomplete Cesium distribution".into());
    }
    Ok(())
}

fn validate(dir: &Path) -> Result<usize> {
    let mut size = 0;
    for (name, digest) in viewer::FILES {
        size += viewer::read(dir, name, digest)?.len()
    }
    Ok(size)
}
struct Stage(PathBuf);
impl Stage {
    fn new(dest: &Path) -> Result<Self> {
        let parent = dest.parent().ok_or("invalid output directory")?;
        let stage = parent.join(format!(
            ".ss-viewer-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&stage)?;
        Ok(Self(stage))
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn prepare(input: &Path, dest: &Path) -> Result<()> {
    if dest.try_exists()? {
        return Err("viewer-assets requires a new output directory".into());
    }
    let file = fs::File::open(input)?;
    if file.metadata()?.len() != SIZE {
        return Err("unexpected Cesium archive length".into());
    }
    let mut data = Vec::with_capacity(SIZE as usize);
    file.take(SIZE + 1).read_to_end(&mut data)?;
    if format!("{:X}", Sha512::digest(&data)) != SHA512 {
        return Err("Cesium archive SHA-512 mismatch".into());
    }
    let stage = Stage::new(dest)?;
    let next = stage.0.join("new");
    fs::create_dir(&next)?;
    extract(&data, &next)?;
    let size = validate(&next)?;
    if dest.try_exists()? {
        return Err("destination appeared during preparation".into());
    }
    fs::rename(next, dest)?;
    println!(
        "CesiumJS 1.146.0 · 10 assets · {size} bytes + notices · {}",
        dest.display()
    );
    Ok(())
}

fn copy_tree(src: &Path, dest: &Path) -> Result<()> {
    let ty = src.symlink_metadata()?.file_type();
    if ty.is_file() {
        fs::copy(src, dest)?;
    } else if ty.is_dir() {
        fs::create_dir(dest)?;
        for child in fs::read_dir(src)? {
            let entry = child?;
            copy_tree(&entry.path(), &dest.join(entry.file_name()))?;
        }
    } else {
        return Err(format!("unsupported Cesium file {}", src.display()).into());
    }
    Ok(())
}

fn switch(next: &Path, dest: &Path, backup: &Path) -> Result<()> {
    if !dest.try_exists()? {
        fs::rename(next, dest)?;
        return Ok(());
    }
    if !dest.symlink_metadata()?.is_dir() {
        return Err("invalid legacy destination".into());
    }
    fs::rename(dest, backup)?;
    if let Err(err) = fs::rename(next, dest) {
        if fs::rename(backup, dest).is_err() {
            return Err(format!(
                "restore previous viewer from {} after {err}",
                backup.display()
            )
            .into());
        }
        return Err(err.into());
    }
    fs::remove_dir_all(backup)?;
    Ok(())
}

pub(super) fn legacy(package: &Path, dest: &Path) -> Result<()> {
    let pkg: Value = serde_json::from_slice(&fs::read(package.join("package.json"))?)?;
    if pkg["name"] != "cesium" || pkg["version"] != "1.146.0" {
        return Err("expected cesium 1.146.0".into());
    }
    let src = package.join("Build/Cesium");
    if !src.canonicalize()?.starts_with(package.canonicalize()?) {
        return Err("unexpected Cesium source".into());
    }
    let stage = Stage::new(dest)?;
    let next = stage.0.join("new");
    fs::create_dir(&next)?;
    for name in ["Workers", "Assets", "ThirdParty", "Widgets", "Cesium.js"] {
        let path = src.join(name);
        if name != "Cesium.js" && !path.symlink_metadata()?.is_dir() {
            return Err(format!("missing directory {name}").into());
        }
        copy_tree(&path, &next.join(name))?;
    }
    validate(&next)?;
    // Keep rollback data outside the temporary tree, even if restoring it fails.
    let backup = stage.0.with_extension("previous");
    switch(&next, dest, &backup)?;
    println!("Legacy Cesium runtime · {}", dest.display());
    Ok(())
}
