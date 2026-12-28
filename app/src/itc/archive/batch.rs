//! Only the public manifest and Modified ITC are fetched. Historical OCM samples are read-only.
use super::{Delivery, local};
use crate::{
    Result, catalogue,
    public::{self, Source},
    store,
    transport::{Client, Validators},
};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const LIMIT: u64 = 4 * 1024 * 1024;
const MANIFEST: &str = "MANIFEST.txt";

pub(super) fn cache() -> Result<PathBuf> {
    let dir = crate::diagnostics::Settings::load()?
        .get("SPACE_SAFETY_CACHE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "data/ephemeris-cache".into());
    if dir.as_os_str().is_empty() {
        return Err("empty cache directory".into());
    }
    Ok(dir)
}
use spacesafety::manifest::{Entry, Manifest, valid_name as valid};
fn snapshot(db: &Connection) -> Result<String> {
    let tx = db.unchecked_transaction()?;
    let expected = usize::try_from(tx.query_row(
        "SELECT rows FROM public_sync WHERE feed='manifest' AND received IS NOT NULL AND error IS NULL",
        [], |r| r.get::<_, i64>(0))?)?;
    let mut raw = String::new();
    {
        let mut query=tx.prepare("SELECT d.filename,i.norad,i.name FROM sl_delivery d JOIN sl_index i USING(norad) ORDER BY d.seq")?;
        let mut rows = query.query([])?;
        let mut count = 0;
        while let Some(r) = rows.next()? {
            let file = r.get_ref(0)?.as_str()?;
            if file.len() > 16384
                || raw.len() + file.len() + 1 > LIMIT as usize
                || catalogue::manifest(file)? != (r.get(1)?, r.get_ref(2)?.as_str()?)
            {
                return Err("inconsistent manifest snapshot".into());
            }
            raw.push_str(file);
            raw.push('\n');
            count += 1;
        }
        if count != expected || count < Source::Manifest.min_rows() {
            return Err("incomplete manifest snapshot".into());
        }
    }
    tx.commit()?;
    Ok(raw)
}
fn current(nodes: &[ureq::Proxy]) -> Result<String> {
    let mut db = public::open()?;
    public::prepare(&db)?;
    let state = public::poll_manifest(&mut db, nodes)?;
    if !matches!(
        state["status"].as_str(),
        Some("ok" | "unchanged" | "not_due")
    ) {
        return Err("manifest refresh unavailable".into());
    }
    let raw = snapshot(&db)?;
    Manifest::parse(&raw)?;
    Ok(raw)
}
fn export(dir: &Path, raw: &str) -> Result<Value> {
    let parsed = Manifest::parse(raw)?;
    fs::create_dir_all(dir)?;
    let dest = dir.join(MANIFEST);
    let same = dest.try_exists()? && local(&dest)? == raw;
    if !same {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(raw.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(dest)?;
    }
    Ok(json!({"entries":parsed.entries().len(),"statuses":parsed.statuses(),"changed":!same}))
}
fn manifest_options(args: &[String]) -> Result<Vec<ureq::Proxy>> {
    let mut args = args.iter();
    let (mut manifest, mut nodes, mut concurrency) = (false, None, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--manifest" if !manifest => manifest = true,
            "--concurrency" if concurrency.is_none() => {
                let n = args.next().ok_or("missing concurrency")?.parse::<usize>()?;
                if n == 0 {
                    return Err("expected positive concurrency".into());
                }
                concurrency = Some(n);
            }
            "--nodes" if nodes.is_none() => {
                let mut proxies = Vec::new();
                for address in args
                    .next()
                    .ok_or("missing SOCKS5 nodes")?
                    .split(',')
                    .map(str::trim)
                {
                    let error = "expected SOCKS5 host:port without credentials";
                    let (host, port) = address.split_once(':').ok_or(error)?;
                    if host.len() > 253
                        || host.split('.').any(|s| {
                            s.is_empty()
                                || s.len() > 63
                                || s.starts_with('-')
                                || s.ends_with('-')
                                || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                        })
                        || !port.bytes().all(|c| c.is_ascii_digit())
                        || !matches!(port.parse::<u16>(), Ok(1..))
                    {
                        return Err(error.into());
                    }
                    proxies.push(
                        ureq::Proxy::new(&format!("socks5h://{address}")).map_err(|_| error)?,
                    );
                }
                nodes = Some(proxies);
            }
            _ => {
                return Err(
                    "unsupported or duplicate manifest option; OCM downloads disabled".into(),
                );
            }
        }
    }
    if !manifest {
        return Err("expected fetch-ephemeris --manifest; OCM downloads disabled".into());
    }
    Ok(nodes.unwrap_or_default())
}
pub(crate) fn fetch_manifest(args: &[String]) -> Result<Value> {
    let nodes = manifest_options(args)?;
    export(&cache()?, &current(&nodes)?)
}
fn probe(dir: &Path, raw: &str) -> Result<Value> {
    let parsed = Manifest::parse(raw)?;
    let mut matched = 0;
    let mut missing = 0;
    let mut mismatched = 0;
    for entry in parsed.entries().iter().take(10) {
        let path = dir.join(format!("{}.txt", entry.name));
        if !path.try_exists()? {
            missing += 1;
            continue;
        }
        let text = local(&path)?;
        let mut ids = text
            .lines()
            .filter_map(|s| s.split_once('='))
            .filter(|(k, _)| k.trim() == "OBJECT_DESIGNATOR")
            .map(|(_, v)| v.trim());
        if ids.next() == Some(entry.norad.to_string().as_str()) && ids.next().is_none() {
            matched += 1
        } else {
            mismatched += 1
        }
    }
    Ok(
        json!({"entries":parsed.entries().len(),"statuses":parsed.statuses(),"matched":matched,"missing":missing,"mismatched":mismatched,"verified":matched>0 && mismatched==0}),
    )
}
pub(crate) fn probe_manifest(args: &[String]) -> Result<Value> {
    let dir = cache()?;
    let raw = match args {
        [] => {
            let raw = current(&[])?;
            export(&dir, &raw)?;
            raw
        }
        [flag] if flag == "--local-only" => local(&dir.join(MANIFEST))?,
        _ => return Err("expected probe-manifest [--local-only]".into()),
    };
    probe(&dir, &raw)
}
enum Select {
    Names(Vec<String>),
    All,
    First(usize),
}
struct Options {
    select: Select,
    local: bool,
    apply: bool,
}
impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut select = None;
        let mut local = false;
        let mut apply = false;
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--local-only" if !local => local = true,
                "--apply" if !apply => apply = true,
                "--all-local" if select.is_none() => select = Some(Select::All),
                "--objects" if select.is_none() => {
                    let mut seen = HashSet::new();
                    let names = args
                        .next()
                        .ok_or("missing object names")?
                        .split(',')
                        .map(str::trim)
                        .map(str::to_owned)
                        .collect::<Vec<_>>();
                    if names.iter().any(|n| !valid(n) || !seen.insert(n)) {
                        return Err("invalid or repeated Starlink object".into());
                    }
                    select = Some(Select::Names(names));
                }
                "--manifest" if select.is_none() => {
                    let n = args
                        .next()
                        .ok_or("missing sample count")?
                        .parse::<usize>()?;
                    if n == 0 {
                        return Err("expected positive count".into());
                    }
                    select = Some(Select::First(n));
                }
                _ => return Err("unsupported or duplicate ITC option".into()),
            }
        }
        Ok(Self {
            select: select.ok_or("choose --objects, --manifest N or --all-local")?,
            local,
            apply,
        })
    }
}
fn download(client: &Client, entry: &Entry<'_>) -> Result<String> {
    let base = Source::Manifest
        .url()
        .strip_suffix(MANIFEST)
        .ok_or("manifest endpoint")?;
    let url = format!("{base}{}", entry.file);
    let result = client.stream(&url, &Validators::default(), LIMIT, |reader| {
        let mut body = String::new();
        reader.read_to_string(&mut body)?;
        Ok(body)
    })?;
    result.body.ok_or_else(|| "missing ITC delivery".into())
}
fn previously_imported(db: &Connection, entry: &Entry<'_>) -> Result<Option<String>> {
    Ok(db.query_row("SELECT f.file_text FROM itc_origins i JOIN trajectories t ON t.id=i.trajectory_id
 JOIN trajectory_files f ON f.trajectory_id=t.id JOIN catalog c ON c.trajectory_id=t.id AND c.object_id=t.object_id
 JOIN objects o ON o.id=t.object_id AND o.operator_id=t.operator_id
 JOIN operators p ON p.id=t.operator_id
 WHERE i.norad_id=?1 AND i.manifest_file=?2 AND t.file_format='itc' AND length(CAST(f.file_text AS BLOB))<=4194304
 AND o.norad_id=?1 AND o.object_name=?3 AND o.alive=1 AND p.name='Starlink'
 AND t.upload_type='definitive' AND t.state_source='operator_ephemeris' AND c.state_source=t.state_source",
 rusqlite::params![entry.norad,entry.file,entry.name],|r|r.get(0)).optional()?)
}
pub(super) fn one(
    db: &mut Connection,
    manifest: &Manifest<'_>,
    name: &str,
    apply: bool,
    load: impl FnOnce(&Connection, &Entry<'_>) -> Result<String>,
) -> std::result::Result<Value, &'static str> {
    let entry = manifest.get(name).ok_or("not_in_manifest")?;
    if entry.norad > 339999 {
        return Err("unsupported_id");
    }
    let body = load(db, entry).map_err(|_| "unavailable")?;
    let delivery =
        Delivery::parse(name, entry.norad, entry.file, body).map_err(|_| "invalid_itc")?;
    delivery.import(db, apply).map_err(|_| "import_rejected")
}
fn batch(
    db: &mut Connection,
    select: Select,
    raw: &str,
    apply: bool,
    mut load: impl FnMut(&Connection, &Entry<'_>) -> Result<String>,
) -> Result<Value> {
    let manifest = Manifest::parse(raw)?;
    let names = match select {
        Select::Names(v) => v,
        Select::First(n) => manifest
            .entries()
            .iter()
            .take(n)
            .map(|e| e.name.to_owned())
            .collect(),
        Select::All => {
            let mut q=db.prepare("SELECT DISTINCT object_name FROM objects WHERE object_name GLOB 'STARLINK-[0-9]*' ORDER BY object_name")?;
            q.query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .filter(|n| valid(n))
                .collect()
        }
    };
    if names.is_empty() {
        return Err("no matching Starlink objects".into());
    }
    let mut failed = 0;
    let mut results = Vec::new();
    for name in names {
        let item = one(db, &manifest, &name, apply, &mut load);
        results.push(item.unwrap_or_else(|reason| {
            failed += 1;
            json!({"name":name,"status":"failed","reason":reason})
        }));
    }
    Ok(json!({"apply":apply,"requested":results.len(),"failed":failed,"items":results}))
}
pub(crate) fn ingest(args: &[String]) -> Result<Value> {
    let options = Options::parse(args)?;
    let mut db = store::maintenance(options.apply)?;
    let dir = cache()?;
    if options.local {
        let raw = local(&dir.join(MANIFEST))?;
        batch(&mut db, options.select, &raw, options.apply, |_, entry| {
            local(&dir.join(format!("{}.itc", entry.name)))
        })
    } else {
        let raw = current(&[])?;
        let client = Client::new();
        batch(
            &mut db,
            options.select,
            &raw,
            options.apply,
            |db, entry| match previously_imported(db, entry)? {
                Some(body) => Ok(body),
                None => download(&client, entry),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ONE: &str = "MEME_50001_STARLINK-1_1_Operational_1956528000_UNCLASSIFIED.txt";

    #[test]
    fn manifest_only_options() -> Result<()> {
        let parse = |s: &str| {
            manifest_options(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        };
        let nodes =
            parse("--concurrency 16 --manifest --nodes 127.0.0.1:1080,example.invalid:2222")?;
        assert_eq!(nodes.len(), 2);
        assert!(!nodes[0].resolve_target());
        assert_eq!(nodes[1].port(), 2222);
        assert!(parse("--manifest")?.is_empty());
        for s in [
            "--manifest --count 1",
            "--objects NAME",
            "--manifest --manifest",
            "--manifest --nodes bad:0",
            "--manifest --nodes secret@node:12",
            "--manifest --nodes node:12/",
            "--manifest --nodes node:65536",
            "--manifest --concurrency 0",
            "--manifest --ocm-only",
        ] {
            let e = parse(s).unwrap_err();
            assert!(!e.to_string().contains("secret"));
        }
        Ok(())
    }
    #[test]
    fn validated_manifest_preserves_prior_cache() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let dest = dir.path().join(MANIFEST);
        assert_eq!(export(dir.path(), ONE)?["changed"], true);
        assert_eq!(export(dir.path(), ONE)?["changed"], false);
        for corrupt in [
            "".into(),
            ONE.replace("STARLINK-1", "../file"),
            format!("{ONE}\n{ONE}"),
            format!("{ONE}\n{}", ONE.replace("50001", "50002")),
            ONE.replace("UNCLASSIFIED.txt", "bad"),
        ] {
            assert!(export(dir.path(), &corrupt).is_err());
            assert_eq!(fs::read_to_string(&dest)?, ONE);
        }
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        let report = probe(dir.path(), ONE)?;
        assert_eq!(report["verified"], false);
        assert_eq!(report["missing"], 1);
        assert_eq!(report["statuses"]["Operational"], 1);
        Ok(())
    }

    #[test]
    fn manifest_index_and_filenames_rollback_together() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        public::prepare(&db)?;
        let mut raw = String::new();
        for n in (1..=8000).rev() {
            raw.push_str(&format!(
                "MEME_{}_STARLINK-{n}_1_Operational_1956528000_UNCLASSIFIED.txt\n",
                n + 50000
            ));
        }
        let rows = catalogue::stage(&mut db, Source::Manifest, &mut raw.as_bytes())?;
        let tx = db.transaction()?;
        catalogue::publish(&tx, Source::Manifest, rows, None)?;
        tx.execute(
            "INSERT INTO public_sync(feed,checked,received,rows) VALUES('manifest',1,1,8000)",
            [],
        )?;
        tx.commit()?;
        assert_eq!(snapshot(&db)?, raw);
        let short = raw.lines().next().unwrap();
        let n = catalogue::stage(&mut db, Source::Manifest, &mut short.as_bytes())?;
        let tx = db.transaction()?;
        assert!(catalogue::publish(&tx, Source::Manifest, n, None).is_err());
        tx.rollback()?;
        assert_eq!(snapshot(&db)?, raw);
        let duplicate = format!("{ONE}\n{ONE}");
        assert!(catalogue::stage(&mut db, Source::Manifest, &mut duplicate.as_bytes()).is_err());
        for bad in [
            ONE.replace("STARLINK-1", "OTHER"),
            format!("{ONE}\n{}", ONE.replace("50001", "50002")),
        ] {
            assert!(catalogue::stage(&mut db, Source::Manifest, &mut bad.as_bytes()).is_err());
        }
        assert_eq!(snapshot(&db)?, raw);
        db.execute(
            "UPDATE sl_index SET name='STARLINK-9' WHERE norad=50001",
            [],
        )?;
        assert!(snapshot(&db).is_err());
        Ok(())
    }

    #[test]
    fn unavailable_or_non_itc_does_not_write() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        let mut calls = 0;
        let invalid = batch(
            &mut db,
            Select::Names(vec!["STARLINK-1".into(), "STARLINK-2".into()]),
            ONE,
            true,
            |_, _| {
                calls += 1;
                Ok("CCSDS_OCM_VERS = 3.0".into())
            },
        )?;
        assert_eq!(calls, 1);
        assert_eq!(invalid["failed"], 2);
        assert_eq!(invalid["items"][0]["reason"], "invalid_itc");
        assert_eq!(invalid["items"][1]["reason"], "not_in_manifest");
        assert!(!invalid.to_string().contains("CCSDS"));
        assert_eq!(db.total_changes(), 0);
        assert!(
            batch(
                &mut db,
                Select::First(1),
                &format!("{ONE}\n{ONE}"),
                true,
                |_, _| panic!("invalid manifest must fail before downloads")
            )
            .is_err()
        );
        Ok(())
    }
}
