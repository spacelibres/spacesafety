//! Public model lookup and bounded-memory delivery from the local asset directory.
use super::*;
pub(crate) mod sync;
use http_body_util::StreamBody;
use hyper::body::Frame;
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::{
    fs::{self, File},
    path::Path,
};
use tokio::io::AsyncReadExt;
use tokio_stream::StreamExt;
use tokio_util::io::ReaderStream;

const ROOT: &str = "data/models";
const CHUNK: usize = 64 * 1024;

pub(super) fn relative(path: &str) -> Option<&str> {
    path.strip_prefix("/api/models/")
        .or_else(|| path.strip_prefix("/models/"))
}

struct Name {
    compact: String,
    tokens: Vec<String>,
    acronyms: Vec<String>,
}
impl Name {
    fn new(raw: &str) -> Self {
        let words = raw
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty());
        let mut n = Self {
            compact: String::new(),
            tokens: vec![],
            acronyms: vec![],
        };
        for word in words {
            let upper = word.to_ascii_uppercase();
            n.compact.push_str(&upper);
            if (3..=5).contains(&word.len())
                && word != "DEB"
                && word.bytes().all(|b| b.is_ascii_uppercase())
            {
                n.acronyms.push(word.to_owned());
            }
            if word.len() >= 5 && word.bytes().any(|b| b.is_ascii_alphabetic()) {
                n.tokens.push(upper);
            }
        }
        n
    }
    fn score(&self, other: &Self) -> usize {
        let (a, b) = (&self.compact, &other.compact);
        if [a, b].iter().any(|s| {
            s.len() < 3
                || matches!(s.as_str(), "DEB" | "UNKNOWN")
                || !s.bytes().any(|c| c.is_ascii_alphabetic())
        }) {
            return 0;
        }
        if a == b {
            return 100;
        }
        if b.len() >= 4 && a.contains(b) {
            return 80 + b.len().min(19);
        }
        if a.len() >= 4 && b.contains(a) {
            return 70 + a.len().min(20);
        }
        let shared = other
            .tokens
            .iter()
            .filter(|w| self.tokens.contains(w))
            .count();
        if shared > 0 {
            return (40 + shared * 5).min(69);
        }
        if other.acronyms.iter().any(|w| self.acronyms.contains(w)) {
            60
        } else {
            0
        }
    }
}

fn lookup(uri: &hyper::Uri) -> Api<Reply> {
    let query = lists::Query::parse(uri.query().unwrap_or_default())?;
    let name = query
        .0
        .get("name")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && s.len() <= 512)
        .ok_or_else(|| lists::bad("name"))?;
    let wanted = Name::new(name);
    let db = database(false)?;
    if !db.table_exists(None, "model_asset")? {
        return Ok(json_reply(
            200,
            json!({"match":null,"note":"model catalogue not built"}),
        ));
    }
    let mut stmt = db.prepare("SELECT name,local_path FROM model_asset ORDER BY rowid")?;
    let mut rows = stmt.query([])?;
    let mut best = None;
    let mut top = 0;
    while let Some(row) = rows.next()? {
        let title: String = row.get(0)?;
        let score = wanted.score(&Name::new(&title));
        if score > top {
            best = Some((title, row.get::<_, Option<String>>(1)?));
            top = score;
            if score == 100 {
                break;
            }
        }
    }
    let Some((name, path)) = best else {
        return Ok(json_reply(200, json!({"match":null})));
    };
    let Some(url) = path.as_deref().and_then(local_url) else {
        return Ok(json_reply(
            200,
            json!({"match":null,"note":"model not downloaded on this deployment"}),
        ));
    };
    Ok(json_reply(200, json!({"match":{"name":name,"url":url}})))
}

fn local_url(path: &str) -> Option<String> {
    asset_url(path, false).map(|s| format!("/api{s}"))
}
pub(super) fn asset_url(path: &str, preview: bool) -> Option<String> {
    const SEGMENT: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~')
        .remove(b'!')
        .remove(b'\'')
        .remove(b'(')
        .remove(b')')
        .remove(b'*');
    let path = path.replace('\\', "/");
    let relative = path.strip_prefix("data/models/").unwrap_or(&path);
    let url = relative
        .split('/')
        .map(|s| utf8_percent_encode(s, SEGMENT).to_string())
        .collect::<Vec<_>>()
        .join("/");
    let asset = open_asset(&url).ok()?;
    (asset.size > 0
        && asset
            .mime
            .starts_with(if preview { "image/" } else { "model/" }))
    .then(|| format!("/models/{url}"))
}

struct Asset {
    file: File,
    size: u64,
    mime: &'static str,
}
fn invalid() -> Failure {
    Failure::bad("not an allowed file")
}
fn missing() -> Failure {
    Failure::missing("file not found".into())
}

fn component(raw: &str) -> Api<String> {
    let s = percent_decode_str(raw)
        .decode_utf8()
        .map_err(|_| invalid())?;
    if s.is_empty()
        || s.contains("..")
        || s.ends_with(['.', ' '])
        || s.contains(['/', '\\', ':'])
        || s.chars().any(char::is_control)
    {
        return Err(invalid());
    }
    let stem = s
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem[3..].chars().count() == 1
        && stem.ends_with([
            '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '¹', '²', '³',
        ])
    {
        return Err(invalid());
    }
    Ok(s.into_owned())
}
fn regular_entry(path: &Path) -> Api<fs::Metadata> {
    let meta = fs::symlink_metadata(path).map_err(|_| missing())?;
    if meta.is_symlink() {
        return Err(invalid());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid());
        }
    }
    Ok(meta)
}
fn open_asset(path: &str) -> Api<Asset> {
    let parts = path.split('/').map(component).collect::<Api<Vec<_>>>()?;
    let ext = parts
        .last()
        .and_then(|s| s.rsplit_once('.'))
        .ok_or_else(invalid)?
        .1
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "glb" => "model/gltf-binary",
        "gltf" => "model/gltf+json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        _ => return Err(invalid()),
    };
    let root = Path::new(ROOT);
    if !regular_entry(root)?.is_dir() {
        return Err(missing());
    }
    let root = root.canonicalize().map_err(|_| missing())?;
    let mut full = root.clone();
    for (i, part) in parts.iter().enumerate() {
        full.push(part);
        let meta = regular_entry(&full)?;
        let last = i + 1 == parts.len();
        if (last && !meta.is_file()) || (!last && !meta.is_dir()) {
            return Err(missing());
        }
    }
    let full = full.canonicalize().map_err(|_| missing())?;
    if !full.starts_with(&root) {
        return Err(invalid());
    }
    let file = File::open(full).map_err(|_| missing())?;
    let meta = file.metadata().map_err(|_| missing())?;
    if !meta.is_file() {
        return Err(missing());
    }
    Ok(Asset {
        file,
        size: meta.len(),
        mime,
    })
}
pub(super) fn get(path: &str, uri: &hyper::Uri) -> Api<WireReply> {
    if path == "match" {
        return lookup(uri).map(buffered);
    }
    let asset = open_asset(path)?;
    let reader = tokio::fs::File::from_std(asset.file).take(asset.size);
    let frames = ReaderStream::with_capacity(reader, CHUNK).map(|chunk| chunk.map(Frame::data));
    Response::builder()
        .header("content-type", asset.mime)
        .header("content-length", asset.size)
        .header("x-content-type-options", "nosniff")
        .header("cache-control", "public, max-age=86400")
        .body(StreamBody::new(frames).boxed_unsync())
        .map_err(|_| Failure::internal())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalogue_matching() {
        let candidates = [
            "International Space Station (ISS)",
            "Hubble Space Telescope",
            "1999 RQ36 asteroid",
            "70-meter Dish",
            "Advanced Composition Explorer",
            "Geostationary Operational Environmental Satellites",
            "Base Station",
        ];
        let best = |name: &str| {
            let wanted = Name::new(name);
            candidates
                .iter()
                .enumerate()
                .map(|(i, n)| (i, wanted.score(&Name::new(n))))
                .filter(|(_, s)| *s > 0)
                .max_by_key(|(_, s)| *s)
                .map(|(i, _)| i)
        };
        for (query, i) in [
            ("ISS (ZARYA)", 0),
            ("Hubble Space Telescope (HST)", 1),
            ("1999 RQ36 asteroid", 2),
            ("70-meter", 3),
            ("COMPOSITION SCIENCE", 4),
        ] {
            assert_eq!(best(query), Some(i), "{query}");
        }
        for query in [
            "",
            "   ",
            "2251",
            "R/B",
            "DEB",
            "COSMOS 2251 DEB",
            "STARLINK-32777",
            "iss zarya",
        ] {
            assert_eq!(best(query), None, "{query}");
        }
        let station = Name::new(candidates[0]);
        assert!(
            station.score(&station)
                > station.score(&Name::new("International Space Station (ISS) (D)"))
        );
        for invalid in ["12345", "UNKNOWN", "DEB", "A", "R/B"] {
            assert_eq!(Name::new(invalid).score(&Name::new(invalid)), 0)
        }
    }

    #[test]
    fn local_path_validation() {
        for name in [
            "",
            "..",
            "%2e%2e",
            "a%2Fb",
            "a%5Cb",
            "C%3A",
            "a%00",
            "NUL.png",
            "COM1.glb",
            "a.",
            "LPT9.gltf",
            "%FF",
        ] {
            assert!(component(name).is_err(), "{name}");
        }
    }

    #[test]
    #[ignore = "requires local snapshot"]
    fn observed_model_status() {
        let reply = lookup(&"/api/models/match?name=ISS".parse().unwrap()).unwrap();
        let bytes = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(reply.into_body().collect())
            .unwrap()
            .to_bytes();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(v.get("match").is_some());
        eprintln!("ISS lookup {v}");
        if let Some(url) = v["match"]["url"].as_str() {
            assert!(open_asset(relative(url).unwrap()).is_ok())
        }
    }
}
