//! Legacy capture layout only. No network or payload writes.
use crate::{Result, store, utc};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

fn formats() -> impl Iterator<Item = (&'static str, &'static str)> {
    crate::schedule::download::formats().chain([("space-track-gp", "json")])
}

struct Options {
    root: PathBuf,
    manifest: PathBuf,
    db: Option<PathBuf>,
    apply: bool,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut root = None;
        let mut manifest = None;
        let mut db = None;
        let mut apply = false;
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let field = match arg.as_str() {
                "--apply" if !apply => {
                    apply = true;
                    continue;
                }
                "--root" => &mut root,
                "--manifest-dir" => &mut manifest,
                "--db" => &mut db,
                _ => return Err("unexpected archive-dedupe option".into()),
            };
            let val = args
                .next()
                .filter(|s| !s.trim().is_empty() && !s.starts_with('-'))
                .ok_or("expected path")?;
            if field.replace(PathBuf::from(val)).is_some() {
                return Err("duplicate option".into());
            }
        }
        Ok(Self {
            root: root.unwrap_or_else(|| "data/archive".into()),
            manifest: manifest.unwrap_or_else(|| "data/archive-dedupe".into()),
            db: db.or_else(|| std::env::var_os("SPACE_SAFETY_DB").map(PathBuf::from)),
            apply,
        })
    }
}

pub(crate) fn regular(path: &Path, dir: bool) -> Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        v => v?,
    };
    #[cfg(windows)]
    if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
        return Ok(false);
    }
    Ok(if dir { meta.is_dir() } else { meta.is_file() })
}

pub(crate) fn valid(day: &str, file: &str, ext: &str) -> bool {
    let Some((clock, hash)) = file
        .strip_suffix(&format!(".{ext}"))
        .and_then(|s| s.split_once('-'))
    else {
        return false;
    };
    if day.len() != 10
        || clock.len() != 6
        || !clock.bytes().all(|b| b.is_ascii_digit())
        || hash.len() != 12
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return false;
    }
    utc::timestamp(&format!(
        "{day}T{}:{}:{}Z",
        &clock[..2],
        &clock[2..4],
        &clock[4..]
    ))
    .is_ok()
}

pub(crate) fn digest(path: &Path) -> Result<(u64, String)> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    let mut size = 0;
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        size += n as u64;
    }
    Ok((size, format!("{:x}", hash.finalize())))
}

#[derive(Serialize)]
struct Removal {
    removed: String,
    kept: String,
    sha256: String,
    size: u64,
}

#[derive(Default)]
struct Plan {
    files: Vec<Removal>,
    survivors: BTreeMap<(String, String, String), String>,
    count: usize,
    bytes: u64,
}

pub(crate) mod retention;
fn captures(root: &Path, source: &str, ext: &str) -> Result<Vec<String>> {
    let base = root.join(source);
    if !regular(&base, true)? {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for day in fs::read_dir(&base)? {
        let day = day?;
        let Ok(date) = day.file_name().into_string() else {
            continue;
        };
        if date.len() != 10 || !regular(&day.path(), true)? {
            continue;
        }
        for entry in fs::read_dir(day.path())? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !valid(&date, &name, ext) || !regular(&entry.path(), false)? {
                continue;
            }
            files.push(format!("{source}/{date}/{name}"));
        }
    }
    files.sort();
    Ok(files)
}

fn scan(root: &Path) -> Result<Plan> {
    let mut plan = Plan::default();
    if !root.try_exists()? {
        return Ok(plan);
    }
    if !regular(root, true)? {
        return Err("invalid archive directory".into());
    }
    for (source, ext) in formats() {
        let mut groups = BTreeMap::new();
        for name in captures(root, source, ext)? {
            let key = digest(&root.join(&name))?;
            plan.count += 1;
            plan.bytes += key.0;
            groups.entry(key).or_insert_with(Vec::new).push(name);
        }
        for ((size, sha256), mut members) in groups {
            members.sort();
            let kept = members.pop().unwrap();
            plan.survivors
                .insert((source.into(), ext.into(), sha256.clone()), kept.clone());
            for removed in members {
                plan.files.push(Removal {
                    removed,
                    kept: kept.clone(),
                    sha256: sha256.clone(),
                    size,
                });
            }
        }
    }
    Ok(plan)
}

fn verify(root: &Path, relative: &str, entry: &Removal) -> Result<()> {
    verify_file(root, relative, entry.size, &entry.sha256)
}
fn verify_file(root: &Path, relative: &str, expected_size: u64, expected_hash: &str) -> Result<()> {
    let path = root.join(relative);
    let day = path.parent().unwrap();
    if !regular(root, true)?
        || !regular(day.parent().unwrap(), true)?
        || !regular(day, true)?
        || !regular(&path, false)?
    {
        return Err("archive path changed".into());
    }
    let (size, hash) = digest(&path)?;
    if size != expected_size || hash != expected_hash {
        return Err("archive contents changed".into());
    }
    Ok(())
}

fn reconcile(db: &mut Connection, root: &Path, plan: &Plan) -> Result<(usize, usize)> {
    let absolute = std::path::absolute(root)?;
    let paths: BTreeMap<_, _> = plan
        .files
        .iter()
        .map(|e| (root.join(&e.removed), e))
        .collect();
    let mut unresolved = 0usize;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut updates = Vec::new();
    {
        let mut query = tx.prepare(
            "SELECT id,source_id,path,sha256 FROM source_fetches WHERE path IS NOT NULL",
        )?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(2)?;
            let path = PathBuf::from(name.replace('\\', "/"));
            let path = std::path::absolute(path)?;
            let Ok(relative) = path.strip_prefix(&absolute) else {
                if name.replace('\\', "/").starts_with("data/spacebook/") && !path.try_exists()? {
                    unresolved += 1
                }
                continue;
            };
            let mut parts = relative.components();
            let (
                Some(std::path::Component::Normal(endpoint)),
                Some(std::path::Component::Normal(day)),
                Some(std::path::Component::Normal(file)),
                None,
            ) = (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let Some((_, ext)) = formats().find(|(id, e)| {
                endpoint == *id && valid(&day.to_string_lossy(), &file.to_string_lossy(), e)
            }) else {
                continue;
            };
            let source: String = row.get(1)?;
            let source = match source.as_str() {
                "public-spacebook-omm" => "spacebook-omm-json".to_owned(),
                "public-spacebook-satcat" => "spacebook-satcat".to_owned(),
                _ => source,
            };
            let hash: Option<String> = row.get(3)?;
            let kept = if let Some(entry) = paths.get(&root.join(relative)) {
                // Historical 304 rows only carry the twelve digits of the filename.
                if endpoint != source.as_str()
                    || !hash
                        .is_some_and(|h| matches!(h.len(), 12 | 64) && entry.sha256.starts_with(&h))
                {
                    return Err("conflicting archive ledger reference".into());
                }
                &entry.kept
            } else {
                if path.try_exists()? {
                    continue;
                }
                let digest = hash.unwrap_or_default();
                let Some(found) = plan
                    .survivors
                    .get(&(source.clone(), ext.into(), digest.clone()))
                else {
                    unresolved += 1;
                    continue;
                };
                if endpoint != source.as_str() || self::digest(&root.join(found))?.1 != digest {
                    return Err("invalid surviving archive reference".into());
                }
                found
            };
            updates.push((
                row.get::<_, String>(0)?,
                root.join(kept)
                    .to_str()
                    .ok_or("invalid archive path")?
                    .replace('\\', "/"),
            ));
        }
    }
    for (id, path) in &updates {
        if tx.execute(
            "UPDATE source_fetches SET path=? WHERE id=?",
            params![path, id],
        )? != 1
        {
            return Err("ledger update failed".into());
        }
    }
    tx.commit()?;
    Ok((updates.len(), unresolved))
}

fn execute(o: &Options, plan: Plan) -> Result<Value> {
    let bytes: u64 = plan.files.iter().map(|e| e.size).sum();
    let mut result = json!({"apply":o.apply,"files":plan.count,"bytes":plan.bytes,"reclaimFiles":plan.files.len(),"reclaimBytes":bytes,"deleted":0,"repointed":0,"duplicates":plan.files});
    if !o.apply || plan.files.is_empty() {
        return Ok(result);
    }
    let default = Path::new("data/catalogue.sqlite");
    let path = o.db.as_deref().unwrap_or(default);
    let mut db = if o.db.is_some() || path.try_exists()? {
        Some(Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?)
    } else {
        None
    };
    for item in &plan.files {
        verify(&o.root, &item.kept, item)?;
        verify(&o.root, &item.removed, item)?;
    }
    fs::create_dir_all(&o.manifest)?;
    if o.manifest
        .canonicalize()?
        .starts_with(o.root.canonicalize()?)
    {
        return Err("manifest must be outside archive".into());
    }
    let clock = Connection::open_in_memory()?;
    let at = store::utc(&clock, store::now_ms()?)?;
    let log = o.manifest.join(format!(
        "dedupe-{}-{}.json",
        at.replace([':', '.'], "-"),
        store::uuid(&clock)?
    ));
    let file = File::create_new(&log)?;
    serde_json::to_writer(&file, &json!({"at":at,"root":o.root,"files":plan.files}))?;
    file.sync_all()?;
    result["manifest"] = json!(log);
    // Commit references first. A subsequent I/O failure leaves extra copies.
    if let Some(db) = &mut db {
        let (updated, unresolved) = reconcile(db, &o.root, &plan)?;
        result["repointed"] = json!(updated);
        result["unresolved"] = json!(unresolved);
    }
    for item in &plan.files {
        verify(&o.root, &item.kept, item)?;
        verify(&o.root, &item.removed, item)?;
        fs::remove_file(o.root.join(&item.removed))?;
    }
    result["deleted"] = json!(plan.files.len());
    Ok(result)
}

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let options = Options::parse(args)?;
    execute(&options, scan(&options.root)?)
}
#[cfg(test)]
mod tests {
    use super::*;
    const OLD: &str = "space-track-tip/2026-02-28/235959-aaaaaaaaaaaa.json";
    const NEW: &str = "space-track-tip/2026-03-01/000000-bbbbbbbbbbbb.json";

    fn write(o: &Options, name: &str, bytes: &[u8]) {
        let file = o.root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
    }

    fn sample() -> (tempfile::TempDir, Options, Connection) {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("test.sqlite");
        let c = Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE source_fetches(id TEXT PRIMARY KEY, source_id TEXT, path TEXT, sha256 TEXT)").unwrap();
        let o = Options {
            root: tmp.path().join("archive"),
            manifest: tmp.path().join("reports"),
            db: Some(db),
            apply: true,
        };
        write(&o, NEW, b"same");
        write(&o, OLD, b"same");
        (tmp, o, c)
    }

    #[test]
    fn isolate_sources_and_ignore_other_files() {
        let (_tmp, mut o, _c) = sample();
        o.apply = false;
        write(&o, &OLD.replace("tip", "decay"), b"same");
        write(&o, &OLD.replace("235959", "210001"), b"diff");
        for file in [
            OLD.replace("02-28", "02-30"),
            OLD.replace("json", "ocm"),
            OLD.replace("tip", "ocm"),
            OLD.replace("235959", "255555"),
            OLD.replace("json", "json.part"),
        ] {
            write(&o, &file, b"same");
        }
        let result = execute(&o, scan(&o.root).unwrap()).unwrap();
        assert_eq!(result["files"], 4);
        assert_eq!(result["reclaimBytes"], 4);
        assert_eq!(result["duplicates"][0]["kept"], NEW);
        assert!(!o.manifest.exists());
        assert!(o.root.join(OLD).exists());
    }

    #[test]
    fn manifest_and_ledger_before_removal() {
        let (_tmp, o, c) = sample();
        let hash = digest(&o.root.join(OLD)).unwrap().1;
        let old = o.root.join(OLD).to_string_lossy().replace('/', "\\");
        for (id, path, digest) in [
            ("ok", old.clone(), &hash[..]),
            ("304", old.clone(), &hash[..12]),
            ("missing", old.replace("235959", "231111"), &hash[..]),
            ("unknown", old.replace("235959", "221111"), ""),
        ] {
            c.execute(
                "INSERT INTO source_fetches VALUES(?,'space-track-tip',?,?)",
                params![id, path, digest],
            )
            .unwrap();
        }
        let result = execute(&o, scan(&o.root).unwrap()).unwrap();
        assert_eq!(result["repointed"], 3);
        assert_eq!(result["unresolved"], 1);
        let n: i32 = c
            .query_row(
                "SELECT count(*) FROM source_fetches WHERE path=?",
                [o.root.join(NEW).to_string_lossy().replace('\\', "/")],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 3);
        let log: Value =
            serde_json::from_reader(File::open(result["manifest"].as_str().unwrap()).unwrap())
                .unwrap();
        assert_eq!(log["files"][0]["removed"], OLD);
        assert_eq!(log["files"][0]["sha256"], hash);
        assert!(!o.root.join(OLD).exists());
        assert_eq!(fs::read(o.root.join(NEW)).unwrap(), b"same");
        assert_eq!(execute(&o, scan(&o.root).unwrap()).unwrap()["deleted"], 0);
    }

    #[test]
    fn abort_on_conflict_or_failed_manifest() {
        let (_tmp, mut o, c) = sample();
        c.execute(
            "INSERT INTO source_fetches VALUES('bad','space-track-tip',?,'wrong')",
            [o.root.join(OLD).to_str().unwrap()],
        )
        .unwrap();
        assert!(execute(&o, scan(&o.root).unwrap()).is_err());
        assert!(o.root.join(OLD).exists());
        c.execute("DELETE FROM source_fetches", []).unwrap();
        o.manifest = o.root.join(NEW);
        assert!(execute(&o, scan(&o.root).unwrap()).is_err());
        assert!(o.root.join(OLD).exists());
    }

    #[test]
    fn spacebook_capture_aliases_repoint_to_same_endpoint() {
        let (_tmp, o, c) = sample();
        for (alias, source) in [
            ("public-spacebook-omm", "spacebook-omm-json"),
            ("public-spacebook-satcat", "spacebook-satcat"),
        ] {
            let old = OLD.replace("space-track-tip", source);
            let new = NEW.replace("space-track-tip", source);
            write(&o, &old, b"sample");
            write(&o, &new, b"sample");
            let file = o.root.join(&old);
            c.execute(
                "INSERT INTO source_fetches VALUES(?1,?1,?2,?3)",
                params![alias, file.to_str(), digest(&file).unwrap().1],
            )
            .unwrap();
        }
        let result = execute(&o, scan(&o.root).unwrap()).unwrap();
        assert_eq!(result["repointed"], 2);
    }
    #[test]
    fn changed_contents_never_deleted() {
        for file in [OLD, NEW] {
            let (_tmp, o, _c) = sample();
            let plan = scan(&o.root).unwrap();
            write(&o, file, b"oops");
            assert!(execute(&o, plan).is_err());
            assert!(o.root.join(OLD).exists() && o.root.join(NEW).exists());
        }
    }

    #[test]
    fn strict_flags_and_absent_directory() {
        assert!(Options::parse(&[]).is_ok_and(|o| !o.apply));
        for args in [
            vec!["--force"],
            vec!["--root", "--apply"],
            vec!["--apply", "--apply"],
            vec!["--db", "a", "--db", "b"],
        ] {
            assert!(
                Options::parse(&args.into_iter().map(String::from).collect::<Vec<_>>()).is_err()
            );
        }
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(scan(&tmp.path().join("missing")).unwrap().count, 0);
    }

    #[test]
    fn large_digest_and_multiple_copies() {
        let (_tmp, o, _c) = sample();
        let body = vec![42; 2_000_003];
        for file in [OLD, NEW, &OLD.replace("235959", "010101")] {
            write(&o, file, &body)
        }
        let plan = scan(&o.root).unwrap();
        assert_eq!(plan.files.len(), 2);
        assert_eq!(plan.files[0].sha256, format!("{:x}", Sha256::digest(&body)));
        assert!(plan.files.iter().all(|f| f.kept == NEW));
    }

    #[test]
    fn legacy_planner_preserves_each_newest_body_and_counts_only_removed_bytes() {
        let (_tmp, o, _c) = sample();
        fs::remove_file(o.root.join(OLD)).unwrap();
        assert!(scan(&o.root).unwrap().files.is_empty());
        write(&o, OLD, b"unique");
        assert!(scan(&o.root).unwrap().files.is_empty());
        let other = OLD.replace("tip", "decay");
        write(&o, &other, b"same");
        assert!(scan(&o.root).unwrap().files.is_empty());
        write(&o, &NEW.replace("tip", "decay"), b"same");
        write(&o, &OLD.replace("235959", "213000"), b"unique");
        let p = scan(&o.root).unwrap();
        assert_eq!(p.files.len(), 2);
        for f in &p.files {
            assert_ne!(f.removed, NEW);
            assert!(f.removed < f.kept);
            assert_eq!(
                digest(&o.root.join(&f.kept)).unwrap(),
                digest(&o.root.join(&f.removed)).unwrap()
            );
        }
        let result = execute(&o, p).unwrap();
        let remaining = scan(&o.root).unwrap();
        assert_eq!(
            result["reclaimBytes"],
            result["bytes"].as_u64().unwrap() - remaining.bytes
        );
        assert_eq!(
            result["reclaimFiles"],
            result["files"].as_u64().unwrap() - remaining.count as u64
        );
        assert!(o.root.join(NEW).exists());
    }

    #[test]
    fn legacy_missing_gp_json_can_use_a_single_surviving_copy() {
        let (_tmp, o, c) = sample();
        let gp = NEW.replace("tip", "gp");
        let missing = o.root.join(OLD.replace("tip", "gp"));
        write(&o, &gp, b"gp");
        let hash = digest(&o.root.join(&gp)).unwrap().1;
        c.execute(
            "INSERT INTO source_fetches VALUES('deleted','space-track-gp',?,?)",
            params![missing.to_str(), hash],
        )
        .unwrap();
        c.execute("INSERT INTO source_fetches VALUES('legacy','spacebook-xp-tle','data/spacebook/gone-2020-01-01.tle',?)",[&hash]).unwrap();
        c.execute(
            "INSERT INTO source_fetches VALUES('intact','space-track-gp',?,?)",
            params![o.root.join(&gp).to_str(), hash],
        )
        .unwrap();
        let summary = execute(&o, scan(&o.root).unwrap()).unwrap();
        assert_eq!(summary["repointed"], 1);
        assert_eq!(summary["unresolved"], 1);
        let read = |id: &str| {
            c.query_row("SELECT path FROM source_fetches WHERE id=?", [id], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
        };
        assert_eq!(
            read("deleted"),
            o.root.join(&gp).to_string_lossy().replace('\\', "/")
        );
        assert_eq!(read("legacy"), "data/spacebook/gone-2020-01-01.tle");
        assert_eq!(read("intact"), o.root.join(&gp).to_str().unwrap());
    }
}
