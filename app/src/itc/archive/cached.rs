//! Local-only, ordered Modified ITC ingestion. Never send the object list to a shell.
use super::{Connection, Path, Result, Value, batch, fs, json, local, store};
use spacesafety::manifest::{Manifest, valid_name};
struct Options {
    after: Option<String>,
    batch: usize,
    apply: bool,
}
impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut args = args.iter();
        let (mut after, mut batch, mut apply) = (None, None, false);
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--apply" if !apply => apply = true,
                "--after" if after.is_none() => {
                    let id = args.next().ok_or("missing resume name")?;
                    if !valid_name(id) {
                        return Err("expected STARLINK-number".into());
                    }
                    after = Some(id.clone());
                }
                "--batch" if batch.is_none() => {
                    batch = Some(args.next().ok_or("missing batch size")?.parse::<usize>()?)
                }
                _ => return Err("expected itc-cache [--after NAME] [--batch N] [--apply]".into()),
            }
        }
        let batch = batch.unwrap_or(150);
        if batch == 0 {
            return Err("expected positive batch size".into());
        }
        Ok(Self {
            after,
            batch,
            apply,
        })
    }
}
fn names(dir: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for file in fs::read_dir(dir)? {
        let file = file?;
        let fname = file.file_name();
        let Some(name) = fname
            .to_str()
            .and_then(|s| s.strip_suffix(".itc"))
            .filter(|s| valid_name(s))
        else {
            continue;
        };
        if !file.file_type()?.is_file() {
            return Err("expected regular ITC file".into());
        }
        names.push(name.to_owned());
    }
    names.sort_unstable();
    Ok(names)
}
pub(crate) fn run(args: &[String]) -> Result<Value> {
    let opt = Options::parse(args)?;
    let dir = batch::cache()?;
    let mut db = store::maintenance(opt.apply)?;
    execute(&mut db, &dir, opt)
}
fn execute(db: &mut Connection, dir: &Path, opt: Options) -> Result<Value> {
    let files = names(dir)?;
    let start = match opt.after.as_ref() {
        Some(name) => {
            files
                .binary_search(name)
                .map_err(|_| "resume name missing from cache")?
                + 1
        }
        None => 0,
    };
    let pending = &files[start..];
    let (mut completed, mut created, mut reused) = (0usize, 0usize, 0usize);
    let mut cursor = opt.after;
    let mut failure = None;
    if !pending.is_empty() {
        let raw = local(&dir.join("MANIFEST.txt"))?;
        let manifest = Manifest::parse(&raw)?;
        let clock = std::time::Instant::now();
        'groups: for group in pending.chunks(opt.batch) {
            for name in group {
                let item = batch::one(db, &manifest, name, opt.apply, |_, _| {
                    local(&dir.join(format!("{name}.itc")))
                });
                match item {
                    Ok(result) => {
                        created += usize::from(result["status"] == "created");
                        reused += usize::from(result["status"] == "reused");
                        cursor = Some(name.clone());
                        completed += 1;
                    }
                    Err(reason) => {
                        failure = Some(json!({"name":name,"reason":reason}));
                        break 'groups;
                    }
                }
            }
            eprintln!(
                "itc-cache {completed}/{} after {} {:.2} objects/s",
                pending.len(),
                group.last().unwrap(),
                completed as f64 / clock.elapsed().as_secs_f64().max(1e-6)
            );
        }
    }
    Ok(
        json!({"apply":opt.apply,"batch":opt.batch,"cached":files.len(),"requested":pending.len(),
        "completed":completed,"created":created,"reused":reused,"remaining":pending.len()-completed,
        "last_completed":cursor,"failed":usize::from(failure.is_some()),"failure":failure}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restart_after_a_partial_batch() -> Result<()> {
        use super::super::resources::{database, fixture};
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let mut db = database(dir)?;
        let mut manifest = String::new();
        for i in 1..=4 {
            manifest.push_str(&format!(
                "MEME_{}_STARLINK-{i}_1_Operational_1956528000_UNCLASSIFIED.txt\n",
                50000 + i
            ));
            let body = if i == 3 { "bad".into() } else { fixture(i, 0) };
            fs::write(dir.join(format!("STARLINK-{i}.itc")), body)?;
        }
        fs::write(dir.join("MANIFEST.txt"), manifest)?;
        let opts = |apply, after: Option<&str>| Options {
            apply,
            after: after.map(str::to_owned),
            batch: 3,
        };
        let count = |db: &Connection| {
            db.query_row("SELECT count(*) FROM trajectory_files", [], |r| {
                r.get::<_, i64>(0)
            })
        };
        let preview = execute(&mut db, dir, opts(false, None))?;
        assert_eq!(count(&db)?, 0);
        assert_eq!(preview["completed"], 2, "{preview}");
        let partial = execute(&mut db, dir, opts(true, None))?;
        assert_eq!(partial["last_completed"], "STARLINK-2", "{partial}");
        assert_eq!(partial["failure"]["name"], "STARLINK-3");
        assert_eq!(partial["remaining"], 2);
        assert_eq!(count(&db)?, 2);
        fs::write(dir.join("STARLINK-3.itc"), fixture(3, 0))?;
        let rest = execute(&mut db, dir, opts(true, partial["last_completed"].as_str()))?;
        assert_eq!(rest["created"], 2, "{rest}");
        assert_eq!(rest["failed"], 0);
        let replay = execute(&mut db, dir, opts(true, None))?;
        assert_eq!(replay["reused"], 4);
        assert_eq!(count(&db)?, 4);
        Ok(())
    }
    #[test]
    fn invalid_options() {
        for s in [
            "--after",
            "--after ../x",
            "--apply --apply",
            "--batch 0",
            "--batch -1",
            "--batch 1 --batch 2",
            "--manifest 3",
            "--ocm-only",
        ] {
            assert!(
                Options::parse(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
                    .is_err()
            );
        }
    }
    #[test]
    fn order_empty_and_resume() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Connection::open_in_memory()?;
        let d = dir.path();
        let opts = |after: Option<&str>| Options {
            after: after.map(str::to_owned),
            batch: 2,
            apply: true,
        };
        assert_eq!(execute(&mut db, d, opts(None))?["requested"], 0);
        for f in [
            "STARLINK-2.itc",
            "STARLINK-10.itc",
            "STARLINK-1.itc",
            "starlink-3.itc",
            "STARLINK-4.itc.bak",
            "OTHER.itc",
        ] {
            fs::write(d.join(f), "invalid")?;
        }
        assert_eq!(names(d)?, ["STARLINK-1", "STARLINK-10", "STARLINK-2"]);
        assert!(execute(&mut db, d, opts(Some("STARLINK-5"))).is_err());
        assert_eq!(
            execute(&mut db, d, opts(Some("STARLINK-2")))?["completed"],
            0
        );
        fs::write(
            d.join("MANIFEST.txt"),
            "MEME_50001_STARLINK-1_1_Operational_1956528000_UNCLASSIFIED.txt",
        )?;
        let r = execute(&mut db, d, opts(None))?;
        assert_eq!(r["failure"]["reason"], "invalid_itc");
        assert_eq!(r["remaining"], 3);
        assert!(r["last_completed"].is_null());
        let r = execute(&mut db, d, opts(Some("STARLINK-1")))?;
        assert_eq!(r["failure"]["name"], "STARLINK-10");
        assert_eq!(r["failure"]["reason"], "not_in_manifest");
        assert_eq!(r["last_completed"], "STARLINK-1");
        assert_eq!(db.total_changes(), 0);
        Ok(())
    }
}
