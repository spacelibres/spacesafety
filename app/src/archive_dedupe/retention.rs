//! Calendar retention is opt-in. Unlike de-duplication it can retire unique
//! evidence, so preserve its hash and never point a fetch at unrelated bytes.
use super::*;
use std::collections::BTreeSet;

const DAY: i64 = 86_400_000;
fn expired(files: &[String], now: i64) -> Result<Vec<&str>> {
    let mut days: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for name in files {
        let date = name.split('/').nth(1).ok_or("missing day")?;
        days.entry(date).or_default().push(name);
    }
    let mut months = BTreeSet::new();
    let mut remove = vec![];
    for (date, group) in days {
        let noon = utc::timestamp(&format!("{date}T12:00:00Z"))?.1;
        let age = now.saturating_sub(noon);
        if age <= 7 * DAY {
            continue;
        }
        let daily = age <= 90 * DAY;
        let keep_first = daily || months.insert(&date[..7]);
        for (i, &name) in group.iter().enumerate() {
            if i == 0 && keep_first
                || daily && i + 1 == group.len()
                || files.last().is_some_and(|f| f == name)
            {
                continue;
            }
            remove.push(name)
        }
    }
    Ok(remove)
}

#[derive(Serialize)]
struct Item {
    path: String,
    size: u64,
    sha256: String,
}
#[derive(Default)]
struct Selection {
    count: usize,
    files: Vec<Item>,
    latest: Vec<String>,
}
fn select(root: &Path, now: i64) -> Result<Selection> {
    selected(root, now, |_, _| true)
}
pub(crate) fn after_download(
    root: &Path,
    db: &Path,
    ids: &std::collections::BTreeSet<String>,
) -> Result<usize> {
    let plan = selected(root, store::now_ms()?, |id, ext| {
        ids.contains(id) && !(id == "space-track-gp" && ext == "json")
    })?;
    if !plan.files.is_empty() {
        let o = Options {
            root: root.into(),
            db: Some(db.into()),
            manifest: root.with_file_name("archive-retention"),
            apply: true,
        };
        apply(&o, &plan, &mut json!({}))?;
    }
    Ok(plan.files.len())
}
fn selected(root: &Path, now: i64, include: impl Fn(&str, &str) -> bool) -> Result<Selection> {
    let mut result = Selection::default();
    if !root.try_exists()? {
        return Ok(result);
    }
    if !regular(root, true)? {
        return Err("invalid archive root".into());
    }
    for (source, ext) in formats() {
        if !include(source, ext) {
            continue;
        }
        let names = captures(root, source, ext)?;
        result.count += names.len();
        let remove = expired(&names, now)?;
        if !remove.is_empty() {
            result.latest.push(names.last().unwrap().clone())
        }
        for path in remove {
            let (size, sha256) = digest(&root.join(path))?;
            result.files.push(Item {
                path: path.into(),
                size,
                sha256,
            })
        }
    }
    Ok(result)
}

fn clear_paths(tx: &Connection, root: &Path, files: &[Item]) -> Result<usize> {
    let root = std::path::absolute(root)?;
    let paths: BTreeMap<_, _> = files
        .iter()
        .map(|item| (root.join(&item.path), item))
        .collect();
    let mut changed = vec![];
    let mut q=tx.prepare("SELECT id,source_id,path,sha256,status FROM source_fetches WHERE path IS NOT NULL OR status='running'")?;
    let mut rows = q.query([])?;
    while let Some(row) = rows.next()? {
        let source: String = row.get(1)?;
        let id = match source.as_str() {
            "public-spacebook-satcat" => "spacebook-satcat",
            "public-spacebook-omm" => "spacebook-omm-json",
            other => other,
        };
        if row.get::<_, String>(4)? == "running"
            && files.iter().any(|f| Path::new(&f.path).starts_with(id))
        {
            return Err("archive source is running".into());
        }
        let Some(name) = row.get::<_, Option<String>>(2)? else {
            continue;
        };
        let Some(item) = paths.get(&std::path::absolute(name.replace('\\', "/"))?) else {
            continue;
        };
        if item.path.split('/').next() != Some(id)
            || !row
                .get::<_, Option<String>>(3)?
                .is_some_and(|hash| matches!(hash.len(), 12 | 64) && item.sha256.starts_with(&hash))
        {
            return Err("conflicting archive reference".into());
        }
        changed.push((row.get::<_, String>(0)?, &item.sha256));
    }
    for (id, hash) in &changed {
        if tx.execute(
            "UPDATE source_fetches SET path=NULL,sha256=? WHERE id=?",
            params![hash, id],
        )? != 1
        {
            return Err("archive reference changed".into());
        }
    }
    Ok(changed.len())
}

fn apply(o: &Options, plan: &Selection, value: &mut Value) -> Result<()> {
    let db_path = match &o.db {
        Some(p) => p.clone(),
        None => crate::diagnostics::Settings::load()?.database(),
    };
    let mut db = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA foreign_keys=ON;")?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for path in &plan.latest {
        let file = o.root.join(path);
        if !regular(&file, false)? || !regular(file.parent().unwrap(), true)? {
            return Err("missing latest capture".into());
        }
    }
    for item in &plan.files {
        verify_file(&o.root, &item.path, item.size, &item.sha256)?;
        if !item.path.contains(&format!("-{}.", &item.sha256[..12])) {
            return Err("capture name does not match digest".into());
        }
    }
    let updated = clear_paths(&tx, &o.root, &plan.files)?;
    fs::create_dir_all(&o.manifest)?;
    if o.manifest
        .canonicalize()?
        .starts_with(o.root.canonicalize()?)
    {
        return Err("manifest must be outside archive".into());
    }
    let uuid = store::uuid(&tx)?;
    let holding = o.root.join(format!(".retention-{uuid}"));
    let log = o.manifest.join(format!("retention-{uuid}.json"));
    let file = File::create_new(&log)?;
    serde_json::to_writer(
        &file,
        &json!({"at":store::utc(&tx,store::now_ms()?)?,"root":o.root,"holding":holding,"files":plan.files}),
    )?;
    file.sync_all()?;
    fs::create_dir(&holding)?;
    let mut moved = 0;
    let result = (|| -> Result<()> {
        for (i, item) in plan.files.iter().enumerate() {
            let dest = holding.join(i.to_string());
            verify_file(&o.root, &item.path, item.size, &item.sha256)?;
            fs::rename(o.root.join(&item.path), &dest)?;
            moved += 1;
            if !regular(&dest, false)? || digest(&dest)? != (item.size, item.sha256.clone()) {
                return Err("staged archive changed".into());
            }
        }
        tx.commit()?;
        Ok(())
    })();
    if let Err(err) = result {
        for (i, item) in plan.files.iter().take(moved).enumerate().rev() {
            let from = holding.join(i.to_string());
            let to = o.root.join(&item.path);
            if !to.try_exists()? {
                fs::rename(from, to)?
            }
        }
        fs::remove_dir(&holding)?;
        return Err(err);
    }
    for i in 0..moved {
        fs::remove_file(holding.join(i.to_string()))?
    }
    fs::remove_dir(&holding)?;
    value["manifest"] = json!(log);
    value["deleted"] = json!(moved);
    value["cleared_references"] = json!(updated);
    Ok(())
}

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let mut o = Options::parse(args)?;
    if !args.iter().any(|a| a == "--manifest-dir") {
        o.manifest = "data/archive-retention".into()
    }
    let plan = select(&o.root, store::now_ms()?)?;
    let bytes: u64 = plan.files.iter().map(|i| i.size).sum();
    let mut result = json!({"apply":o.apply,"files":plan.count,"expired":plan.files,"reclaimFiles":plan.files.len(),"reclaimBytes":bytes,"deleted":0,"cleared_references":0});
    if o.apply && !plan.files.is_empty() {
        apply(&o, &plan, &mut result)?
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ts(day: &str) -> i64 {
        utc::timestamp(&format!("{day}T12:00:00Z")).unwrap().1
    }
    #[test]
    fn noon_boundaries_and_newest() -> Result<()> {
        let files: Vec<_> = ["2025-01-01", "2025-01-20", "2025-02-01", "2025-04-25"]
            .iter()
            .flat_map(|day| (1..=3).map(move |n| format!("test/{day}/0{n}0000-111111111111.json")))
            .collect();
        let removed = expired(&files, ts("2025-05-02"))?;
        assert_eq!(
            removed,
            vec![
                &files[1], &files[2], &files[3], &files[4], &files[5], &files[7]
            ]
        );
        assert_eq!(expired(&files, ts("2025-05-02") + 1)?.len(), 8);
        let old = expired(&files, ts("2026-01-01"))?;
        assert_eq!(old.len(), 8);
        assert!(!old.contains(&files[11].as_str()));
        Ok(())
    }
    fn fixture() -> Result<(tempfile::TempDir, Options, Connection)> {
        let dir = tempfile::tempdir()?;
        let base = dir.path().join("archive");
        let day = base.join("spacebook-omm-json/2020-02-01");
        fs::create_dir_all(&day)?;
        let db = dir.path().join("test.sqlite");
        let c = Connection::open(&db)?;
        c.execute_batch(include_str!("../ledger.sql"))?;
        for n in 0..4 {
            let hash = format!("{:x}", Sha256::digest([n]));
            let path = day.join(format!("0{n}0000-{}.json", &hash[..12]));
            fs::write(&path, [n])?;
            c.execute("INSERT INTO source_fetches(id,source_id,started_at,status,path,sha256,seq) VALUES(?1,'public-spacebook-omm','','ok',?2,?3,?1)",params![n,path.to_str(),&hash[..12]])?;
        }
        fs::write(day.join("reserved.ocm"), b"")?;
        let o = Options {
            root: base,
            manifest: dir.path().join("logs"),
            db: Some(db),
            apply: true,
        };
        Ok((dir, o, c))
    }
    #[test]
    fn sweep_only_retires_selected_source_and_format() -> Result<()> {
        let (_dir, o, _c) = fixture()?;
        let db = o.db.as_deref().unwrap();
        let ids = BTreeSet::from(["space-track-gp".to_owned()]);
        let old = o.root.join("space-track-gp/2020-01-01");
        fs::create_dir_all(&old)?;
        for i in 0..3 {
            let hash = format!("{:x}", Sha256::digest([i]));
            fs::write(old.join(format!("0{i}0000-{}.json", &hash[..12])), [i])?;
        }
        assert_eq!(after_download(&o.root, db, &ids)?, 0);
        let chosen = BTreeSet::from(["spacebook-omm-json".to_owned()]);
        assert_eq!(after_download(&o.root, db, &chosen)?, 2);
        assert_eq!(after_download(&o.root, db, &chosen)?, 0);
        assert_eq!(fs::read_dir(old)?.count(), 3);
        assert!(
            o.root
                .join("spacebook-omm-json/2020-02-01/reserved.ocm")
                .exists()
        );
        Ok(())
    }
    #[test]
    fn preview_apply_and_repeat() -> Result<()> {
        let (_dir, o, c) = fixture()?;
        let plan = select(&o.root, store::now_ms()?)?;
        assert_eq!(plan.files.len(), 2);
        assert!(!o.manifest.exists());
        let mut report = json!({});
        apply(&o, &plan, &mut report)?;
        assert_eq!(report["cleared_references"], 2);
        assert_eq!(report["deleted"], 2);
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM source_fetches WHERE path IS NULL AND length(sha256)=64",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            2
        );
        assert!(
            o.root
                .join("spacebook-omm-json/2020-02-01/reserved.ocm")
                .exists()
        );
        assert!(select(&o.root, store::now_ms()?)?.files.is_empty());
        Ok(())
    }
    #[test]
    fn deferred_commit_error_restores_staged_files() -> Result<()> {
        let (_dir, o, c) = fixture()?;
        c.execute_batch("CREATE TABLE valid(id INTEGER PRIMARY KEY);
            CREATE TABLE journal(id INTEGER REFERENCES valid(id) DEFERRABLE INITIALLY DEFERRED);
            CREATE TRIGGER reject_retire AFTER UPDATE OF path ON source_fetches BEGIN INSERT INTO journal VALUES(1); END;")?;
        let plan = select(&o.root, store::now_ms()?)?;
        assert!(apply(&o, &plan, &mut json!({})).is_err());
        assert_eq!(
            c.query_row("SELECT count(path) FROM source_fetches", [], |r| r
                .get::<_, i64>(0))?,
            4
        );
        assert_eq!(select(&o.root, store::now_ms()?)?.count, 4);
        assert_eq!(fs::read_dir(&o.manifest)?.count(), 1);
        Ok(())
    }
    #[test]
    fn manifest_error_ledger_failure_and_changed_file_leave_evidence() -> Result<()> {
        let (_dir, mut o, c) = fixture()?;
        let plan = select(&o.root, store::now_ms()?)?;
        fs::write(&o.manifest, b"not a directory")?;
        assert!(apply(&o, &plan, &mut json!({})).is_err());
        assert_eq!(
            c.query_row("SELECT count(path) FROM source_fetches", [], |r| r
                .get::<_, i64>(0))?,
            4
        );
        o.manifest.set_file_name("other");
        c.execute_batch("UPDATE source_fetches SET status='running' WHERE seq=1;")?;
        assert!(apply(&o, &plan, &mut json!({})).is_err());
        c.execute_batch("UPDATE source_fetches SET status='ok'")?;
        fs::write(o.root.join(&plan.files[0].path), b"changed")?;
        assert!(apply(&o, &plan, &mut json!({})).is_err());
        assert_eq!(select(&o.root, store::now_ms()?)?.count, 4);
        Ok(())
    }
}
