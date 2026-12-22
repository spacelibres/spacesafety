//! Explicit DISCOS archives. Only complete, validated groups become visible.
use super::*;
use crate::{
    archive_capture::{Capture, Published, latest},
    archive_dedupe::regular,
    capture,
};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
const LIMIT: u64 = 256 * 1024 * 1024;
const PAGE: u64 = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub(super) struct State {
    pub root: PathBuf,
    pages: i64,
    chain: String,
}
pub(super) fn destination(root: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(root)?;
    fs::create_dir_all(&path)?;
    if !regular(&path, true)? {
        return Err("invalid archive root".into());
    }
    Ok(path)
}

fn resource_type(resource: &str, kind: &str) -> bool {
    let alias = match resource {
        "launches" => "launch",
        "object-classes" => "object-class",
        "constellations/families" => "constellation-family",
        "launch-vehicles/families" => "launch-vehicle-family",
        "inhabitable-spacecraft" => "inhabitable-spacecraft",
        _ => resource.strip_suffix('s').unwrap_or(resource),
    };
    kind == resource
        || kind == alias
        || (!matches!(resource, "objects" | "fragmentations")
            && kind
                .replace(['-', '_'], "")
                .eq_ignore_ascii_case(&alias.replace('-', "")))
}
fn valid(row: &Value) -> Result<()> {
    if !row["attributes"].is_object()
        || row["id"].as_str().is_none_or(|v| v.trim().is_empty())
        || projection::forbidden(row)
    {
        return Err("invalid DISCOS archive record".into());
    }
    Ok(())
}
fn next_hash(previous: &str, bytes: &[u8]) -> String {
    format!(
        "{:x}",
        Sha256::new()
            .chain_update(previous)
            .chain_update(bytes)
            .finalize()
    )
}
impl State {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            pages: 0,
            chain: String::new(),
        }
    }
    pub fn stage(
        &mut self,
        tx: &Transaction,
        source: &str,
        resource: &str,
        rows: &[Value],
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        let mut size = 0;
        for row in rows {
            let mut record = row.clone();
            if record.get("type").is_none() {
                record["type"] = json!(resource)
            }
            if !record["type"]
                .as_str()
                .is_some_and(|t| resource_type(resource, t))
            {
                return Err("unexpected DISCOS type".into());
            }
            let bytes = serde_json::to_vec(&record)?;
            size += bytes.len() + 1;
            if bytes.len() > 1024 * 1024 || size as u64 > PAGE {
                return Err("archive row or page too large".into());
            }
            encoder.write_all(&bytes)?;
            encoder.write_all(b"\n")?;
        }
        let payload = encoder.finish()?;
        self.pages += 1;
        self.chain = next_hash(&self.chain, &payload);
        tx.execute(
            "INSERT INTO discos_archive_stage(source,seq,payload) VALUES(?,?,?)",
            params![source, self.pages, payload],
        )?;
        Ok(())
    }

    pub fn publish(
        &self,
        tx: &Transaction,
        source: &str,
        fetch: &str,
        expected: i64,
    ) -> Result<(Published, String)> {
        let prior:Option<String>=tx.query_row("SELECT sha256 FROM source_fetches WHERE source_id=? AND path IS NOT NULL AND sha256 IS NOT NULL AND status IN ('ok','unchanged') ORDER BY seq DESC LIMIT 1",[source],|r|r.get(0)).optional()?;
        let mut file = Capture::new(&self.root, source, "json", LIMIT, prior.as_deref())?;
        let mut writer = std::io::BufWriter::with_capacity(65536, &mut file);
        let mut sha = Sha256::new();
        let mut size = 0u64;
        let mut emit = |bytes: &[u8]| -> Result<()> {
            size += bytes.len() as u64;
            if size > LIMIT {
                return Err("archive too large".into());
            }
            sha.update(bytes);
            writer.write_all(bytes)?;
            Ok(())
        };
        emit(b"{\"data\":[")?;
        let mut stmt =
            tx.prepare("SELECT seq,payload FROM discos_archive_stage WHERE source=? ORDER BY seq")?;
        let mut rows = stmt.query([source])?;
        let mut chain = String::new();
        let mut seq = 0;
        let mut count = 0;
        while let Some(r) = rows.next()? {
            seq += 1;
            if seq != r.get::<_, i64>(0)? {
                return Err("missing archive page".into());
            }
            let bytes = r.get_ref(1)?.as_blob()?;
            chain = next_hash(&chain, bytes);
            let mut page = Vec::new();
            ZlibDecoder::new(bytes)
                .take(PAGE + 1)
                .read_to_end(&mut page)?;
            if page.len() as u64 > PAGE || !page.ends_with(b"\n") {
                return Err("invalid archived page".into());
            }
            for line in page[..page.len() - 1].split(|b| *b == b'\n') {
                valid(&serde_json::from_slice(line)?)?;
                if count > 0 {
                    emit(b",")?
                }
                emit(line)?;
                count += 1;
            }
        }
        if chain != self.chain || seq != self.pages || count != expected || count == 0 {
            return Err("archive checkpoint mismatch".into());
        }
        emit(b"]}")?;
        writer.flush()?;
        drop(writer);
        let hash = format!("{:x}", sha.finalize());
        Ok((file.publish(tx, source, fetch, &hash)?, hash))
    }
}
pub(crate) fn verify(root: &Path, groups: &[Group], day: Option<&str>) -> Result<Value> {
    if !regular(root, true)? {
        return Err("invalid archive root".into());
    }
    let mut result = json!({});
    for &group in groups {
        let id = group.id();
        let path = latest(&root.join(&id), day, "json")?.ok_or("missing DISCOS archive")?;
        let file = File::open(&path)?;
        if file.metadata()?.len() > LIMIT {
            return Err("archive too large".into());
        }
        let mut input = file.take(LIMIT + 1);
        let mut reader = crate::public::Hashed {
            reader: &mut input,
            hash: Sha256::new(),
        };
        let db = Connection::open("")?;
        db.execute_batch("PRAGMA cache_size=-2048;CREATE TABLE seen(resource TEXT,id TEXT,PRIMARY KEY(resource,id)) WITHOUT ROWID; BEGIN")?;
        let mut insert = db.prepare("INSERT INTO seen VALUES(?,?)")?;
        let mut counts = vec![0u64; group.paths().len()];
        let mut total = 0;
        capture::read(&mut reader, capture::Shape::Document, |row| {
            valid(&row)?;
            let kind = row["type"].as_str().ok_or("missing type")?;
            let i = group
                .paths()
                .iter()
                .position(|p| resource_type(p, kind))
                .ok_or("incorrect resource")?;
            insert.execute(params![
                group.paths()[i],
                row["id"].as_str().unwrap().trim()
            ])?;
            counts[i] += 1;
            total += 1;
            Ok(())
        })?;
        let hash = format!("{:x}", reader.hash.finalize());
        if counts.contains(&0)
            || input.limit() == 0
            || !path
                .file_name()
                .and_then(|f| f.to_str())
                .is_some_and(|s| s.ends_with(&format!("-{}.json", &hash[..12])))
        {
            return Err("incomplete or damaged DISCOS archive".into());
        }
        result[id] = json!({"rows":total,"path":path,"sha256":hash,"resources":group.paths().iter().zip(counts).collect::<std::collections::BTreeMap<_,_>>()});
    }
    Ok(json!({"rows":result,"failed":false}))
}

pub(crate) fn once(
    root: &Path,
    groups: &[Group],
    path: Option<&Path>,
    budget: u32,
) -> Result<Value> {
    let settings = Settings::load()?;
    let key = settings
        .get(KEY)
        .filter(|k| !k.trim().is_empty())
        .ok_or("missing DISCOS credential")?;
    if path.is_none()
        && [
            "SPACE_SAFETY_DB",
            "SPACE_SAFETY_DATA_DIR",
            "SPACE_SAFETY_BASE_DB",
        ]
        .iter()
        .all(|k| settings.get(k).is_none())
    {
        return Err("set an explicit database for DISCOS".into());
    }
    let mut db = Connection::open_with_flags(
        path.unwrap_or(&settings.database()),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA cache_size=-4096;")?;
    let client = Client::with_timeout(Duration::from_secs(60));
    download(&mut db, root, groups, budget, |resource, page| {
        client.discos(resource, page, &key)
    })
}

pub(super) fn download(
    db: &mut Connection,
    root: &Path,
    groups: &[Group],
    budget: u32,
    mut request: impl FnMut(&'static str, u32) -> Result<Reply>,
) -> Result<Value> {
    let mut rows = json!({});
    let mut failed = false;
    let mut partial = false;
    let mut used = 0;
    for &group in groups {
        let result = if failed {
            json!({"status":"skipped"})
        } else if used == budget {
            partial = true;
            json!({"status":"budget_reached"})
        } else {
            let report = crawl_mode(db, group, budget - used, Some(root), |resource, page| {
                used += 1;
                request(resource, page)
            })?;
            partial |= report["status"] == "partial";
            failed = !matches!(
                report["status"].as_str(),
                Some("ok" | "unchanged" | "partial" | "not_due" | "running" | "disabled")
            );
            report
        };
        let mut row = Endpoint::Discos(group)
            .plan(db, store::now_ms()?)?
            .row(db)?;
        row["result"] = result;
        rows[group.id()] = row;
    }
    Ok(json!({"rows":rows,"failed":failed,"partial":partial,"pages_requested":used}))
}
