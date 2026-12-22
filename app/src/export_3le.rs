//! Export only stored TLEs. Do not reconstruct lines from GP fields.
use crate::{Result, diagnostics};
use rusqlite::{Connection, Row};
use serde_json::{Value, json};
use spacesafety_gp::{Elements, Orbit};
use std::{
    env, fs,
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Stored,
    SpaceTrack,
}

struct Input {
    db: Connection,
    files: &'static str,
    paths: Vec<PathBuf>,
}

fn setting(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

impl Input {
    fn open(source: Source) -> Result<Self> {
        let base = setting("SPACE_SAFETY_BASE_DB");
        let dir = setting("SPACE_SAFETY_DATA_DIR");
        let split = base.is_some() || dir.is_some();
        let dir = dir.unwrap_or_else(|| "data".into());
        let path = if split {
            base.unwrap_or_else(|| dir.join("spacesafety-base.sqlite"))
        } else {
            setting("SPACE_SAFETY_DB").unwrap_or_else(|| dir.join("spacesafety.sqlite"))
        };
        let db = diagnostics::open(&path)?;
        let mut paths = vec![path.canonicalize()?];
        let files = if split && source == Source::Stored {
            let orbit = setting("SPACE_SAFETY_ORBIT_DB")
                .unwrap_or_else(|| dir.join("spacesafety-orbits.sqlite"))
                .canonicalize()?;
            db.execute(
                "ATTACH DATABASE ?1 AS orbits",
                [orbit.to_str().ok_or("invalid orbit path")?],
            )?;
            if !db.is_readonly("orbits")? {
                return Err("orbit store must be read-only".into());
            }
            paths.push(orbit);
            "orbits.trajectory_files"
        } else {
            "main.trajectory_files"
        };
        Ok(Self { db, files, paths })
    }

    fn destination(&self, path: &Path) -> Result<PathBuf> {
        let name = path.file_name().ok_or("missing export filename")?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()?;
        let dest = parent.join(name);
        let target = dest.to_str().ok_or("invalid export path")?;
        for db in &self.paths {
            let db = db.to_str().ok_or("invalid database path")?;
            for suffix in ["", "-wal", "-shm", "-journal"] {
                if target.eq_ignore_ascii_case(&format!("{db}{suffix}")) {
                    return Err("export would overwrite a database file".into());
                }
            }
        }
        match dest.symlink_metadata() {
            Ok(meta) if !meta.is_file() => return Err("expected a regular output file".into()),
            Ok(meta) if meta.len() >= 16 => {
                let mut header = [0; 16];
                fs::File::open(&dest)?.read_exact(&mut header)?;
                if &header == b"SQLite format 3\0" {
                    return Err("refusing to overwrite SQLite database".into());
                }
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        Ok(dest)
    }
}

struct Entry<'a> {
    title: &'a str,
    first: &'a str,
    second: &'a str,
}

impl<'a> Entry<'a> {
    fn read(row: &'a Row<'_>) -> Result<Self> {
        let raw = row.get_ref(1)?.as_blob().map_err(|_| "missing TLE body")?;
        if raw.len() > 4096 {
            return Err("oversized TLE body".into());
        }
        let mut lines = std::str::from_utf8(raw)?
            .lines()
            .filter(|s| !s.trim().is_empty());
        let (title, first, second) = match (lines.next(), lines.next(), lines.next(), lines.next())
        {
            (Some(a), Some(b), None, None) => ("", a, b),
            (Some(name), Some(a), Some(b), None) => (name.trim(), a, b),
            _ => return Err("expected exactly one TLE pair".into()),
        };
        if [title, first, second]
            .iter()
            .any(|s| s.chars().any(char::is_control))
            || ![first, second]
                .iter()
                .all(|s| s.is_ascii() && s.len() == 69)
        {
            return Err("invalid TLE line".into());
        }
        Ok(Self {
            title,
            first,
            second,
        })
    }
    fn norad(&self) -> Result<u64> {
        let e = Elements::from_tle(None, self.first.as_bytes(), self.second.as_bytes())
            .map_err(|_| "invalid TLE pair")?;
        Orbit::new(&e).map_err(|_| "invalid orbital elements")?;
        if e.norad_id == 0 {
            return Err("invalid NORAD number".into());
        }
        Ok(e.norad_id)
    }
    fn write(&self, out: &mut impl Write) -> Result<()> {
        if self.title.is_empty() {
            writeln!(out, "0 {}", self.first[2..7].trim())?;
        } else {
            writeln!(out, "{}", self.title)?;
        }
        writeln!(out, "{}\n{}", self.first, self.second)?;
        Ok(())
    }
}

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let (source, args) = match args {
        [flag, name, rest @ ..] if flag == "--source" && name == "space-track" => {
            (Source::SpaceTrack, rest)
        }
        _ => (Source::Stored, args),
    };
    let path = match args {
        [] if source == Source::Stored => Some(Path::new("data/starlink-3le.txt")),
        [flag] if flag == "--check" => None,
        [flag, file] if flag == "--out" && !file.starts_with("--") => Some(Path::new(file)),
        _ => return Err("export-3le [--source space-track] [--check | --out FILE]".into()),
    };
    let mut input = Input::open(source)?;
    let dest = path.map(|p| input.destination(p)).transpose()?;
    let tx = input.db.transaction()?;
    // Hold only the sort keys. Both passes use the same snapshot, including in split mode.
    let (query, unavailable) = match source {
        Source::Stored => {
            let sql = format!(
                "SELECT t.rowid, CASE WHEN t.file_format='tle'
                    THEN substr(CAST(f.file_text AS BLOB),1,4097) END
                 FROM main.trajectories t LEFT JOIN {} f ON f.trajectory_id=t.id
                 WHERE t.state_source='tle'",
                input.files
            );
            (sql, 0_i64)
        }
        Source::SpaceTrack => {
            let missing = tx.query_row(
                "SELECT count(*) FROM space_track_gp WHERE line1='' AND line2=''",
                [],
                |r| r.get(0),
            )?;
            // Both lines empty denotes a numeric-only GP. A partial pair must fail.
            let sql = "SELECT t.norad_id, CASE WHEN length(CAST(name AS BLOB))<=1024
                    AND length(CAST(line1 AS BLOB))=69 AND length(CAST(line2 AS BLOB))=69
                    AND instr(name,char(10))=0 AND instr(name,char(13))=0
                THEN CAST((CASE WHEN trim(name)='' THEN '' ELSE '0 '||name END)
                    ||char(10)||line1||char(10)||line2 AS BLOB) END
                FROM main.space_track_gp t WHERE NOT (line1='' AND line2='')";
            (sql.to_owned(), missing)
        }
    };
    let mut keys = Vec::<(u64, i64)>::new();
    {
        let mut stmt = tx.prepare(&query)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let norad = Entry::read(row)?.norad()?;
            if source == Source::SpaceTrack && u64::try_from(id)? != norad {
                return Err("catalogue and TLE identity disagree".into());
            }
            keys.push((norad, id));
        }
    }
    if keys.is_empty() {
        return Err("no stored TLE trajectories".into());
    }
    keys.sort_unstable();
    let mut report = json!({"source":if source==Source::SpaceTrack{"space-track"}else{"stored"},"tle_unavailable":unavailable,"count":keys.len(),"first_norad":keys[0].0,"last_norad":keys[keys.len()-1].0,"status":"checked"});
    if let Some(dest) = dest {
        let mut tmp =
            tempfile::NamedTempFile::new_in(dest.parent().ok_or("missing output directory")?)?;
        {
            let mut writer = BufWriter::new(tmp.as_file_mut());
            let key = match source {
                Source::Stored => "t.rowid",
                Source::SpaceTrack => "t.norad_id",
            };
            let mut stmt = tx.prepare(&format!("{query} AND {key}=?1"))?;
            for (_, id) in keys {
                let mut rows = stmt.query([id])?;
                let row = rows.next()?.ok_or("missing TLE on reread")?;
                Entry::read(row)?.write(&mut writer)?;
                if rows.next()?.is_some() {
                    return Err("ambiguous TLE body".into());
                }
            }
            writer.flush()?;
        }
        tmp.as_file().sync_all()?;
        tx.commit()?;
        tmp.persist(dest).map_err(|e| e.error)?;
        report["status"] = json!("exported");
        report["output"] = json!(path);
    }
    Ok(report)
}
