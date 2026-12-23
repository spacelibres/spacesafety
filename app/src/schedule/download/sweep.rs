//! One database and archive owner. A provider uses one session at a time.
use super::*;
use crate::archive_dedupe::{regular, retention};
use std::{
    fs::{self, File, OpenOptions},
    path::Path,
    thread,
    time::Duration,
};

pub(crate) fn lock(path: &Path) -> Result<File> {
    let file = match File::create_new(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && regular(path, false)? => {
            OpenOptions::new().read(true).write(true).open(path)?
        }
        Err(e) => return Err(e.into()),
    };
    file.try_lock()
        .map_err(|_| "archive download already running or lock unavailable")?;
    Ok(file)
}

pub(crate) fn acquire(db: &Path, root: &Path) -> Result<(File, File)> {
    let db = db.canonicalize()?;
    if !regular(&db, false)? {
        return Err("invalid archive ledger".into());
    }
    let mut name = db.into_os_string();
    name.push(".sources-download.lock");
    let ledger = lock(Path::new(&name))?;
    fs::create_dir_all(root)?;
    if !regular(root, true)? {
        return Err("invalid archive directory".into());
    }
    Ok((ledger, lock(&root.join(".sources-download.lock"))?))
}

fn catalogue_options(db: &Path) -> Options {
    Options {
        db: Some(db.into()),
        root: Some("data/archive".into()),
        sweep: true,
        prune: true,
        concurrency: Some(1),
        only: [
            Extra::CatalogueCsv,
            Extra::Supplemental,
            Extra::Details,
            Extra::DetailsCsv,
        ]
        .into_iter()
        .map(|s| s.id().to_owned())
        .collect(),
        ..Default::default()
    }
}
pub(crate) fn catalogue(db: &Path, live: bool) -> Result<Value> {
    let o = catalogue_options(db);
    let plan = inspect(&o)?;
    if live {
        cycle(&o, plan, archive)
    } else {
        Ok(plan)
    }
}

pub(crate) fn scheduled(db: &Path, force: bool, preview: bool) -> Result<Value> {
    let o = Options {
        db: Some(db.into()),
        root: Some("data/archive".into()),
        force,
        sweep: true,
        prune: true,
        ..Default::default()
    };
    let plan = inspect(&o)?;
    if preview {
        Ok(plan)
    } else {
        cycle(&o, plan, archive)
    }
}
pub(super) fn run(mut o: Options) -> Result<Value> {
    let db = o.db.get_or_insert(Settings::load()?.database());
    let root = o.root.get_or_insert_with(|| PathBuf::from("data/archive"));
    let _locks = acquire(db, root)?;
    if o.once {
        return archive(&o);
    }
    if !o.looping {
        return cycle(&o, inspect(&o)?, archive);
    }
    repeat(
        || cycle(&o, inspect(&o)?, archive),
        |line| {
            println!("{line}");
            thread::sleep(Duration::from_secs(300));
            true
        },
    );
    unreachable!()
}

fn repeat(mut tick: impl FnMut() -> Result<Value>, mut wait: impl FnMut(Value) -> bool) {
    loop {
        let result = tick().unwrap_or_else(|_| json!({"failed":true,"reason":"sweep_failed"}));
        if !wait(result) {
            break;
        }
    }
}

const PROVIDERS: [Provider; 3] = [Provider::Spacebook, Provider::SpaceTrack, Provider::Discos];

fn cycle(
    o: &Options,
    plan: Value,
    execute: impl Fn(&Options) -> Result<Value> + Sync,
) -> Result<Value> {
    let mut rows = json!({});
    let mut active = BTreeSet::new();
    let mut skipped = json!({});
    let mut failed = false;
    let mut partial = false;
    for entry in plan["rows"].as_array().ok_or("invalid download plan")? {
        let id = entry["id"].as_str().ok_or("missing source id")?;
        let reason = match entry["state"].as_str() {
            Some("due") => entry["sync_block"].as_str(),
            Some("invalid_ledger") => {
                failed = true;
                Some("invalid_ledger")
            }
            other => other,
        };
        if let Some(reason) = reason {
            partial |= matches!(
                reason,
                "credentials_missing"
                    | "budget_exhausted"
                    | "retry_later"
                    | "running"
                    | "invalid_ledger"
            );
            skipped[id] = json!(reason);
            rows[id] = entry.clone();
        } else {
            active.insert(id.to_string());
        }
    }
    let jobs: Vec<_> = PROVIDERS
        .into_iter()
        .filter_map(|provider| {
            let only: BTreeSet<_> = o
                .specs()
                .filter(|s| s.upstream == provider && active.contains(s.id))
                .map(|s| s.id.to_string())
                .collect();
            (!only.is_empty()).then(|| Options {
                only,
                once: true,
                force: o.force,
                max_pages: o.max_pages,
                db: o.db.clone(),
                root: o.root.clone(),
                ..Default::default()
            })
        })
        .collect();
    let concurrency = o.concurrency.unwrap_or(3).min(PROVIDERS.len());
    let mut created = BTreeSet::new();
    let mut reused = BTreeSet::new();
    let mut pages = 0;
    for chunk in jobs.chunks(concurrency) {
        let results = thread::scope(|scope| {
            let workers: Vec<_> = chunk
                .iter()
                .map(|job| {
                    let run = &execute;
                    thread::Builder::new()
                        .stack_size(8 * 1024 * 1024)
                        .spawn_scoped(scope, move || run(job).ok())
                })
                .collect();
            workers
                .into_iter()
                .map(|w| w.ok()?.join().ok()?)
                .collect::<Vec<_>>()
        });
        for (job, output) in chunk.iter().zip(results) {
            let mut result = output.unwrap_or(Value::Null);
            failed |= result["failed"] != false;
            partial |= result["failed"] != false;
            partial |= result["partial"] == true;
            pages += result["pages_requested"].as_u64().unwrap_or(0);
            for id in &job.only {
                let mut row = result
                    .get_mut("rows")
                    .and_then(|r| r.get_mut(id))
                    .map(Value::take)
                    .unwrap_or(Value::Null);
                if row.is_null() {
                    failed = true;
                    row = json!({"result":{"status":"failed","reason":"provider_failed"}})
                }
                let status = &row["result"];
                if status["archive_created"] == true {
                    created.insert(id.clone());
                } else if status["archive_created"] == false {
                    reused.insert(id.clone());
                }
                rows[id] = row;
            }
        }
    }
    let mut pruned = 0;
    let mut prune_failed = false;
    if o.prune && !created.is_empty() {
        match retention::after_download(
            o.root.as_deref().ok_or("missing archive root")?,
            o.db.as_deref().ok_or("missing ledger")?,
            &created,
        ) {
            Ok(n) => pruned = n,
            Err(_) => {
                prune_failed = true;
                failed = true
            }
        }
    }
    Ok(
        json!({"at_utc":plan["at_utc"],"rows":rows,"failed":failed,"partial":partial,"skipped":skipped,"created":created,"reused":reused,"pages_requested":pages,"pruned":pruned,"prune_failed":prune_failed,"concurrency_limit":concurrency,"force":o.force}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    fn options(args: &[&str]) -> Result<Options> {
        Options::parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }
    fn all_due(o: &Options) -> Result<Value> {
        let db = Connection::open_in_memory()?;
        crate::public::prepare(&db)?;
        status(
            &db,
            store::now_ms()?,
            o,
            &Access {
                track: true,
                discos: true,
                budget: None,
            },
        )
    }
    #[test]
    fn legacy_modes_and_invalid_combinations() -> Result<()> {
        assert!(options(&["--sweep", "--prune", "--list"])?.list);
        assert!(
            options(&[
                "--sweep",
                "--prune",
                "--loop",
                "--only",
                "space-track-gp,spacebook-eop",
                "--force",
                "--concurrency",
                "2"
            ])?
            .looping
        );
        assert!(options(&["--loop"])?.sweep);
        for args in [
            vec!["--sweep", "--once"],
            vec!["--loop", "--status"],
            vec!["--sweep", "--only", "ocm"],
            vec!["--sweep", "--concurrency", "0"],
            vec!["--sweep", "--concurrency", "-1"],
            vec!["--sweep", "--max-pages", "0"],
            vec!["--once", "--only", "spacebook-eop", "--prune"],
            vec!["--sweep", "--force", "--force"],
        ] {
            assert!(options(&args).is_err(), "{args:?}");
        }
        Ok(())
    }
    #[test]
    fn catalogue_limits_archive_selection() -> Result<()> {
        let o = catalogue_options(Path::new("unused"));
        let plan = all_due(&o)?;
        assert_eq!(plan["count"], 4);
        let result = cycle(&o, plan, |job| {
            assert_eq!(
                job.only,
                BTreeSet::from([
                    "spacebook-satcat-csv".to_string(),
                    "spacebook-satcat-details".to_string(),
                    "spacebook-satcat-supplemental".to_string(),
                    "spacebook-satcat-details-csv".to_string()
                ])
            );
            assert!(!job.force);
            let mut rows = json!({});
            for id in &job.only {
                rows[id] = json!({"result":{"status":"unchanged","archive_created":false}});
            }
            Ok(json!({"rows":rows,"failed":false}))
        })?;
        assert_eq!(result["failed"], false);
        assert_eq!(result["reused"].as_array().unwrap().len(), 4);
        Ok(())
    }
    #[test]
    fn provider_batches_are_bounded_and_every_source_is_visited_once() -> Result<()> {
        for limit in [1, 2, 3, 8] {
            let mut o = options(&["--sweep", "--force"])?;
            o.concurrency = Some(limit);
            let concurrent = AtomicUsize::new(0);
            let peak = AtomicUsize::new(0);
            let calls = AtomicUsize::new(0);
            let result = cycle(&o, all_due(&o)?, |job| {
                assert!(job.force);
                calls.fetch_add(1, SeqCst);
                let provider = job.specs().next().unwrap().upstream;
                assert!(job.specs().all(|s| s.upstream == provider));
                peak.fetch_max(concurrent.fetch_add(1, SeqCst) + 1, SeqCst);
                thread::sleep(Duration::from_millis(40));
                concurrent.fetch_sub(1, SeqCst);
                let mut rows = json!({});
                for id in &job.only {
                    rows[id] = json!({"result":{"status":"ok","archive_created":true}})
                }
                Ok(json!({"rows":rows,"failed":false}))
            })?;
            assert_eq!(result["failed"], false, "{result}");
            assert_eq!(result["created"].as_array().unwrap().len(), 25);
            assert_eq!(calls.load(SeqCst), 3);
            assert!(peak.load(SeqCst) <= limit.min(3));
        }
        Ok(())
    }
    #[test]
    fn forced_filter_skips_blocked_and_isolates_failed_provider() -> Result<()> {
        let o = options(&[
            "--sweep",
            "--only",
            "space-track-gp,spacebook-eop,discos-objects,space-track-tip,spacebook-omm-json",
            "--force",
        ])?;
        let mut plan = all_due(&o)?;
        for r in plan["rows"].as_array_mut().unwrap() {
            match r["id"].as_str().unwrap() {
                "space-track-gp" => r["state"] = json!("retry_later"),
                "space-track-tip" => r["sync_block"] = json!("credentials_missing"),
                "spacebook-omm-json" => r["state"] = json!("not_due"),
                _ => (),
            }
        }
        let called = AtomicUsize::new(0);
        let result = cycle(&o, plan, |job| {
            called.fetch_add(1, SeqCst);
            assert_eq!(job.only.len(), 1);
            if job.only.contains("discos-objects") {
                return Err("private provider failure".into());
            }
            assert!(job.only.contains("spacebook-eop"));
            Ok(
                json!({"rows":{"spacebook-eop":{"result":{"archive_created":false}}},"failed":false}),
            )
        })?;
        assert_eq!(called.load(SeqCst), 2);
        assert_eq!(result["failed"], true);
        assert_eq!(result["reused"], json!(["spacebook-eop"]));
        assert_eq!(result["skipped"]["space-track-gp"], "retry_later");
        assert_eq!(result["skipped"]["space-track-tip"], "credentials_missing");
        assert!(!result.to_string().contains("private"));
        Ok(())
    }
    #[test]
    fn both_locks_release_and_stale_files_do_not_block_restart() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let a = tmp.path().join("a.sqlite");
        let b = tmp.path().join("b.sqlite");
        File::create(&a)?;
        File::create(&b)?;
        let root = tmp.path().join("archive");
        let locks = acquire(&a, &root)?;
        assert!(acquire(&a, &tmp.path().join("other")).is_err());
        assert!(acquire(&b, &root).is_err());
        drop(locks);
        drop(acquire(&a, &root)?);
        drop(acquire(&b, &root)?);
        Ok(())
    }
    #[test]
    fn disabled_ledger_is_never_refreshed_even_with_force() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("disabled.sqlite");
        let db = Connection::open(&path)?;
        crate::public::prepare(&db)?;
        for spec in CATALOGUE.iter() {
            let id = spec.endpoint().unwrap().id();
            db.execute("INSERT OR REPLACE INTO data_sources(id,label,kind,format,created_at,updated_at,enabled) VALUES(?,'test','test','json','','',0)",[id])?;
        }
        let mut o = options(&["--sweep", "--prune", "--force"])?;
        o.root = Some(tmp.path().join("archive"));
        o.db = Some(path);
        assert!(
            inspect(&o)?["rows"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["state"] == "disabled")
        );
        let report = run(o)?;
        assert_eq!(report["failed"], false);
        assert_eq!(report["skipped"].as_object().unwrap().len(), 25);
        assert_eq!(report["pruned"], 0);
        assert_eq!(
            db.query_row("SELECT count(*) FROM source_fetches", [], |r| r
                .get::<_, u32>(0))?,
            0
        );
        Ok(())
    }
    #[test]
    fn loop_recovers_after_failure_and_redacts() {
        let mut ticks = 0;
        let mut rows = vec![];
        repeat(
            || {
                ticks += 1;
                if ticks == 1 {
                    Err("secret".into())
                } else {
                    Ok(json!({"failed":false}))
                }
            },
            |v| {
                rows.push(v);
                rows.len() < 2
            },
        );
        assert_eq!(rows[0]["failed"], true);
        assert!(!rows[0].to_string().contains("secret"));
        assert_eq!(rows[1]["failed"], false);
    }
}
