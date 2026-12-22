//! NASA catalogue refresh and explicit single-asset downloads.
use super::*;
use crate::transport::{Client, Validators};
use rusqlite::{TransactionBehavior, params};
use std::{collections::BTreeMap, io::Write};
#[cfg(test)]
mod tests;
const API: &str = "https://api.github.com/repos/nasa/NASA-3D-Resources/git";
const RAW: &str = "https://raw.githubusercontent.com/nasa/NASA-3D-Resources";
const CAP: u64 = 4 * 1024 * 1024;
const SCHEMA:&str="CREATE TABLE IF NOT EXISTS model_asset(
 id TEXT PRIMARY KEY,source TEXT NOT NULL,name TEXT NOT NULL,path TEXT NOT NULL,filename TEXT NOT NULL,url TEXT NOT NULL,
 size_bytes INTEGER NOT NULL DEFAULT 0,preview_url TEXT,local_path TEXT,local_preview TEXT,fetched_at TEXT NOT NULL);
 CREATE INDEX IF NOT EXISTS model_source_idx ON model_asset(source);
 CREATE TABLE IF NOT EXISTS nasa_resource(
 id TEXT PRIMARY KEY,revision TEXT NOT NULL,mesh TEXT NOT NULL,preview TEXT,preview_bytes INTEGER);";

#[derive(Debug, Clone)]
struct Resource {
    path: String,
    bytes: u64,
}
struct Record {
    mesh: Resource,
    preview: Option<Resource>,
}
fn revision(s: &str) -> Result<&str> {
    if s.len() != 40 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("invalid NASA revision".into());
    }
    Ok(s)
}
fn valid(path: &str) -> bool {
    path.len() <= 1024
        && (path.starts_with("3D Models/") || path.starts_with("3D Printing/"))
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|s| !matches!(s, "" | "." | ".."))
}
fn url(rev: &str, path: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'.')
        .remove(b'-')
        .remove(b'_')
        .remove(b'~');
    format!("{RAW}/{rev}/{}", utf8_percent_encode(path, SET))
}
fn records(tree: &Value, rev: &str) -> Result<Vec<Record>> {
    if tree["truncated"] != false || tree["sha"] != revision(rev)? {
        return Err("incomplete or mismatched NASA tree".into());
    }
    let mut files = BTreeMap::new();
    for item in tree["tree"].as_array().ok_or("missing tree")? {
        if item["type"] != "blob" {
            continue;
        }
        let path = item["path"].as_str().ok_or("missing NASA path")?;
        let Some((_, ext)) = path.rsplit_once('.') else {
            continue;
        };
        if !matches!(
            ext.to_ascii_lowercase().as_str(),
            "glb" | "jpg" | "jpeg" | "png" | "webp"
        ) {
            continue;
        }
        if !valid(path) || item["mode"] != "100644" && item["mode"] != "100755" {
            if ext.eq_ignore_ascii_case("glb") {
                return Err("invalid NASA model path".into());
            }
            continue;
        }
        let bytes = item["size"]
            .as_u64()
            .filter(|v| *v > 0 && *v <= i64::MAX as u64)
            .ok_or("invalid asset length")?;
        if files
            .insert(
                path,
                Resource {
                    path: path.into(),
                    bytes,
                },
            )
            .is_some()
        {
            return Err("duplicate NASA entry".into());
        }
    }
    let mut previews = BTreeMap::new();
    for (&path, r) in &files {
        if !path.to_ascii_lowercase().ends_with(".glb") {
            previews
                .entry(path.rsplit_once('/').unwrap().0)
                .or_insert_with(Vec::new)
                .push(r);
        }
    }
    let mut out = vec![];
    for (&path, mesh) in &files {
        if !path.to_ascii_lowercase().ends_with(".glb") {
            continue;
        }
        let dir = path.rsplit_once('/').unwrap().0;
        let stem = path.rsplit_once('.').unwrap().0;
        let preview = previews
            .get(dir)
            .and_then(|items| {
                items
                    .iter()
                    .copied()
                    .find(|v| {
                        v.path
                            .rsplit_once('.')
                            .unwrap()
                            .0
                            .eq_ignore_ascii_case(stem)
                    })
                    .or_else(|| (items.len() == 1).then(|| items[0]))
            })
            .cloned();
        out.push(Record {
            mesh: mesh.clone(),
            preview,
        })
    }
    if out.is_empty() {
        return Err("empty NASA model inventory".into());
    }
    Ok(out)
}
fn title(dir: &str) -> &str {
    let name = dir.rsplit('/').next().unwrap().trim();
    if let Some((base, suffix)) = name.rsplit_once(" (")
        && suffix.len() == 2
        && suffix.ends_with(')')
        && suffix.as_bytes()[0].is_ascii_uppercase()
    {
        base.trim()
    } else {
        name
    }
}
fn publish(db: &mut Connection, rev: &str, rows: &[Record]) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(SCHEMA)?;
    tx.execute("DELETE FROM nasa_resource", [])?;
    let at = store::utc(&tx, store::now_ms()?)?;
    for row in rows {
        let path = &row.mesh.path;
        let id = format!("nasa:{path}");
        let (dir, file) = path.rsplit_once('/').ok_or("missing directory")?;
        let preview = row.preview.as_ref();
        let changed=tx.execute("INSERT INTO model_asset(id,source,name,path,filename,url,size_bytes,preview_url,fetched_at)
            VALUES(?1,'nasa-github',?2,?3,?4,?5,?6,?7,?8)
            ON CONFLICT(id) DO UPDATE SET name=excluded.name,path=excluded.path,filename=excluded.filename,
            local_path=CASE WHEN url=excluded.url AND size_bytes=excluded.size_bytes THEN local_path END,
            local_preview=CASE WHEN preview_url=excluded.preview_url THEN local_preview END,
            url=excluded.url,size_bytes=excluded.size_bytes,preview_url=excluded.preview_url,fetched_at=excluded.fetched_at
            WHERE source='nasa-github'",params![id,title(dir),dir,file,url(rev,path),row.mesh.bytes as i64,preview.map(|v|url(rev,&v.path)),at])?;
        if changed != 1 {
            return Err("conflicting model source".into());
        }
        tx.execute(
            "INSERT INTO nasa_resource VALUES(?,?,?,?,?)",
            params![
                id,
                rev,
                path,
                preview.map(|r| &r.path),
                preview.map(|r| r.bytes as i64)
            ],
        )?;
    }
    tx.execute("DELETE FROM model_asset WHERE source='nasa-github' AND id NOT IN(SELECT id FROM nasa_resource)",[])?;
    tx.commit()?;
    Ok(())
}

fn ensure_directory(dir: &Path) -> Result<()> {
    match fs::create_dir(dir) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    if !regular_entry(dir).is_ok_and(|m| m.is_dir()) {
        return Err("invalid asset directory".into());
    }
    Ok(())
}
fn check(bytes: &[u8], ext: &str, size: u64) -> Result<()> {
    let valid = match ext {
        "glb" => {
            bytes.len() >= 20
                && bytes.starts_with(b"glTF\x02\0\0\0")
                && bytes[8..12] == (size as u32).to_le_bytes()
                && &bytes[16..20] == b"JSON"
        }
        "png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "jpg" | "jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
        "webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        _ => false,
    };
    if !valid || bytes.len() as u64 != size {
        return Err("unexpected model asset format or size".into());
    }
    Ok(())
}
fn download(
    db: &Connection,
    id: &str,
    preview: bool,
    fetch: impl FnOnce(&str, u64) -> Result<Vec<u8>>,
) -> Result<Value> {
    let (rev,path,size):(String,String,i64)=db.query_row("SELECT r.revision,
        CASE WHEN ?2 THEN r.preview ELSE r.mesh END,CASE WHEN ?2 THEN r.preview_bytes ELSE a.size_bytes END
        FROM nasa_resource r JOIN model_asset a USING(id) WHERE id=?1 AND source='nasa-github' AND (?2=0 OR r.preview IS NOT NULL)",params![id,preview],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    let rev = revision(&rev)?;
    let size = u64::try_from(size)?;
    if size == 0 || size > CAP {
        return Err("asset exceeds 4 MiB budget or has no size".into());
    }
    let ext = path
        .rsplit_once('.')
        .ok_or("invalid asset")?
        .1
        .to_ascii_lowercase();
    if !valid(&path)
        || !(if preview {
            matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp")
        } else {
            ext == "glb"
        })
    {
        return Err("invalid NASA resource".into());
    }
    let uri = url(rev, &path);
    let dest = format!("{ROOT}/nasa/{:x}.{ext}", Sha256::digest(uri.as_bytes()));
    for dir in ["data", ROOT, "data/models/nasa"] {
        ensure_directory(Path::new(dir))?
    }
    let file = Path::new(&dest);
    let reused = match fs::symlink_metadata(file) {
        Ok(_) => {
            if !regular_entry(file).is_ok_and(|m| m.is_file() && m.len() == size) {
                return Err("unexpected existing asset".into());
            }
            check(&fs::read(file)?, &ext, size)?;
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let bytes = fetch(&uri, size)?;
            check(&bytes, &ext, size)?;
            let tmp = file.with_extension(format!("{}.part", std::process::id()));
            let mut f = File::create_new(&tmp)?;
            let result = (|| {
                f.write_all(&bytes)?;
                f.sync_all()?;
                drop(f);
                fs::hard_link(&tmp, file)
            })();
            fs::remove_file(tmp)?;
            result?;
            false
        }
        Err(e) => return Err(e.into()),
    };
    let sql = if preview {
        "UPDATE model_asset SET local_preview=? WHERE id=? AND source='nasa-github' AND preview_url=?"
    } else {
        "UPDATE model_asset SET local_path=? WHERE id=? AND source='nasa-github' AND url=?"
    };
    if db.execute(sql, params![dest, id, uri])? != 1 {
        return Err("inventory changed, retry".into());
    }
    Ok(json!({"id":id,"path":dest,"bytes":size,"reused":reused,"revision":rev}))
}
pub(crate) fn run(args: &[String]) -> Result<Value> {
    let client = Client::new();
    let mut db = store::connect(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let fetch = |uri: &str| -> Result<Value> {
        Ok(serde_json::from_str(
            &client
                .fetch(uri, &Validators::default())?
                .body
                .ok_or("no tree")?,
        )?)
    };
    match args {
        [] => {
            let head = fetch(&format!("{API}/ref/heads/master"))?;
            let rev = revision(head["object"]["sha"].as_str().ok_or("missing commit")?)?;
            let tree = fetch(&format!("{API}/trees/{rev}?recursive=1"))?;
            let rows = records(&tree, rev)?;
            publish(&mut db, rev, &rows)?;
            Ok(
                json!({"revision":rev,"models":rows.len(),"previews":rows.iter().filter(|r|r.preview.is_some()).count(),"downloaded":0}),
            )
        }
        [flag, id] if flag == "--mesh" || flag == "--preview" => {
            download(&db, id, flag == "--preview", |uri, size| {
                client
                    .stream(uri, &Validators::default(), size, |reader| {
                        let mut bytes = Vec::new();
                        reader.read_to_end(&mut bytes)?;
                        Ok(bytes)
                    })?
                    .body
                    .ok_or_else(|| "empty asset".into())
            })
        }
        _ => Err("sync-models [--mesh ID | --preview ID]".into()),
    }
}
