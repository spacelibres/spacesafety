//! OMM files are built from a single authorized GP refresh, never reconstructed
//! from the smaller propagation tables. The normal GP request remains compact.
use super::{Endpoint, Feed, Session, Settings, cdm::text};
use crate::{Result, diagnostics, store, utc};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufWriter, Read, Write},
    path::Path,
    time::Duration,
};

pub(super) const PATH: &str = "gp/decay_date/null-val/epoch/%3Enow-10/format/json";
const FILES: [&str; 2] = ["starlink-omm.json", "starlink-omm.kvn"];
const TARGETS: &str = "SELECT DISTINCT norad_id FROM objects WHERE norad_id IS NOT NULL";

pub(crate) fn run(args: &[String]) -> Result<Value> {
    let settings = Settings::load()?;
    let path = settings.database();
    let output = match args {
        [flag] if flag == "--check" => {
            let db = diagnostics::open(&path)?;
            let n: i64 = db.query_row(&format!("SELECT count(*) FROM ({TARGETS})"), [], |r| {
                r.get(0)
            })?;
            let plan = Endpoint::Track(Feed::Gp)
                .plan(&db, store::now_ms()?)?
                .row(&db)?;
            return Ok(json!({"targets":n,"gp":plan,"status":"preview"}));
        }
        [flag] if flag == "--validate" => None,
        [] => Some(Path::new("data")),
        [flag, dir] if flag == "--out-dir" => Some(Path::new(dir)),
        _ => return Err("export-omm [--check | --validate | --out-dir DIRECTORY]".into()),
    };
    let session = Session::new(&settings).ok_or("Space-Track not configured")?;
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA cache_size=-4096; PRAGMA temp_store=FILE; PRAGMA temp.cache_size=-2048;")?;
    execute(&mut db, &session, output)
}

pub(super) fn execute(db: &mut Connection, session: &Session, dir: Option<&Path>) -> Result<Value> {
    let stage = dir.map(prepare).transpose()?;
    db.execute_batch("CREATE TEMP TABLE omm_targets(norad INTEGER PRIMARY KEY CHECK(norad BETWEEN 1 AND 999999999),raw TEXT)")?;
    let result = (|| {
        let targets = db.execute(
            &format!("INSERT INTO temp.omm_targets(norad) {TARGETS}"),
            [],
        )?;
        if targets == 0 {
            return Err("no catalogue numbers selected".into());
        }
        let refresh = session.poll_with(db, Feed::Gp, true)?;
        match refresh["status"].as_str() {
            Some("ok") => {}
            Some("not_due") => return Err("GP refresh not due; see export-omm --check".into()),
            Some("retry_later" | "running" | "disabled") => {
                return Err("GP unavailable; see export-omm --check".into());
            }
            _ => return Err("GP refresh failed; export unchanged".into()),
        }
        let count = if let Some(stage) = stage {
            let mut a = BufWriter::new(create_private(stage.path().join(FILES[0]))?);
            let mut b = BufWriter::new(create_private(stage.path().join(FILES[1]))?);
            let count = render(db, &mut a, &mut b)?;
            for mut file in [a, b] {
                file.flush()?;
                file.get_ref().sync_all()?;
            }
            publish(stage, dir.ok_or("missing output directory")?)?;
            count
        } else {
            render(db, &mut io::sink(), &mut io::sink())?
        };
        Ok(
            json!({"status":if dir.is_some(){"exported"}else{"validated"},"targets":targets,
            "count":count,"missing":targets-count,"gp_processed":refresh["processed"],"wire_bytes":refresh["wire_bytes"]}),
        )
    })();
    db.execute_batch("DROP TABLE temp.omm_targets")?;
    result
}

fn render(db: &Connection, json_out: &mut impl Write, kvn: &mut impl Write) -> Result<usize> {
    let mut stmt =
        db.prepare("SELECT raw FROM temp.omm_targets WHERE raw IS NOT NULL ORDER BY norad")?;
    let mut rows = stmt.query([])?;
    let mut count = 0;
    json_out.write_all(b"[\n")?;
    while let Some(row) = rows.next()? {
        let raw = row.get_ref(0)?.as_str()?;
        let object: Value = serde_json::from_str(raw)?;
        if count != 0 {
            json_out.write_all(b",\n")?;
            writeln!(kvn)?;
        }
        json_out.write_all(raw.as_bytes())?;
        write_kvn(&object, kvn)?;
        count += 1;
    }
    if count == 0 {
        return Err("no matching GP messages; previous export retained".into());
    }
    json_out.write_all(b"\n]\n")?;
    Ok(count)
}

pub(super) fn write_kvn(row: &Value, out: &mut impl Write) -> Result<()> {
    let scalar = |key: &str| -> Result<Option<String>> {
        let value = text(&row[key])?;
        if value
            .as_ref()
            .is_some_and(|s| s.len() > 512 || s.chars().any(char::is_control))
        {
            return Err("invalid KVN scalar".into());
        }
        Ok(value)
    };
    let required = |key: &str| -> Result<String> {
        scalar(key)?.ok_or_else(|| format!("missing OMM field {key}").into())
    };
    let epoch = utc::timestamp(&required("EPOCH")?)?.0;
    let created = match scalar("CREATION_DATE")? {
        Some(s) => utc::timestamp(&s)?.0,
        None => epoch.clone(),
    };
    writeln!(
        out,
        "CCSDS_OMM_VERS = 3.0\nCOMMENT GENERATED VIA SPACE-TRACK.ORG API"
    )?;
    writeln!(out, "CREATION_DATE = {}", created.trim_end_matches('Z'))?;
    writeln!(
        out,
        "ORIGINATOR = {}\n\nMETA_START",
        scalar("ORIGINATOR")?.as_deref().unwrap_or("18 SPCS")
    )?;
    for key in [
        "OBJECT_NAME",
        "OBJECT_ID",
        "CENTER_NAME",
        "REF_FRAME",
        "TIME_SYSTEM",
        "MEAN_ELEMENT_THEORY",
    ] {
        writeln!(out, "{key} = {}", scalar(key)?.unwrap_or_default())?;
    }
    writeln!(out, "META_STOP\n\nEPOCH = {}", epoch.trim_end_matches('Z'))?;
    for key in [
        "MEAN_MOTION",
        "ECCENTRICITY",
        "INCLINATION",
        "RA_OF_ASC_NODE",
        "ARG_OF_PERICENTER",
        "MEAN_ANOMALY",
        "EPHEMERIS_TYPE",
        "CLASSIFICATION_TYPE",
        "NORAD_CAT_ID",
        "ELEMENT_SET_NO",
        "REV_AT_EPOCH",
        "BSTAR",
        "MEAN_MOTION_DOT",
        "MEAN_MOTION_DDOT",
    ] {
        let value = required(key)?;
        match key {
            "CLASSIFICATION_TYPE" => {}
            "EPHEMERIS_TYPE" | "NORAD_CAT_ID" | "ELEMENT_SET_NO" | "REV_AT_EPOCH" => {
                value.parse::<u64>()?;
            }
            _ => {
                crate::number(&value)?;
            }
        }
        writeln!(out, "{key} = {value}")?;
    }
    for key in [
        "SEMIMAJOR_AXIS",
        "PERIOD",
        "APOAPSIS",
        "PERIAPSIS",
        "OBJECT_TYPE",
        "RCS_SIZE",
        "LAUNCH_DATE",
        "DECAY_DATE",
    ] {
        if let Some(value) = scalar(key)? {
            if matches!(key, "SEMIMAJOR_AXIS" | "PERIOD" | "APOAPSIS" | "PERIAPSIS") {
                crate::number(&value)?;
            }
            writeln!(out, "{key} = {value}")?;
        }
    }
    writeln!(out, "\nDATA_START\nDATA_STOP")?;
    Ok(())
}

fn create_private(path: std::path::PathBuf) -> io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.write(true).create_new(true).open(path)
}

fn prepare(dir: &Path) -> Result<tempfile::TempDir> {
    for file in FILES {
        let path = dir.join(file);
        match path.symlink_metadata() {
            Ok(meta) if !meta.is_file() => return Err("unsafe OMM output path".into()),
            Ok(meta) if meta.len() >= 16 => {
                let mut header = [0; 16];
                fs::File::open(path)?.read_exact(&mut header)?;
                if &header == b"SQLite format 3\0" {
                    return Err("refusing to overwrite SQLite database".into());
                }
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(tempfile::tempdir_in(dir)?)
}

fn publish(stage: tempfile::TempDir, dir: &Path) -> Result<()> {
    let mut saved = Vec::new();
    let mut installed = Vec::new();
    let result = (|| -> io::Result<()> {
        for name in FILES {
            let old = dir.join(name);
            let backup = stage.path().join(format!("{name}.old"));
            if old.try_exists()? {
                if !old.symlink_metadata()?.is_file() {
                    return Err(io::Error::other("unsafe OMM output"));
                }
                fs::rename(&old, &backup)?;
                saved.push((old, backup));
            }
        }
        for name in FILES {
            let dest = dir.join(name);
            fs::rename(stage.path().join(name), &dest)?;
            installed.push(dest);
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut failed = false;
        for file in installed {
            failed |= fs::remove_file(file).is_err();
        }
        for (dest, backup) in saved {
            failed |= fs::rename(backup, dest).is_err();
        }
        if failed {
            return Err(format!("recover OMM files from {}", stage.keep().display()).into());
        }
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rollback_pair_if_second_rename_fails() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for name in FILES {
            fs::write(dir.path().join(name), name)?;
        }
        let stage = prepare(dir.path())?;
        fs::write(stage.path().join(FILES[0]), "partial")?;
        assert!(publish(stage, dir.path()).is_err());
        for name in FILES {
            assert_eq!(fs::read_to_string(dir.path().join(name))?, name);
        }
        assert_eq!(fs::read_dir(dir.path())?.count(), 2);
        Ok(())
    }
    #[test]
    fn protects_database_before_request() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for name in FILES {
            let db = dir.path().join(name);
            fs::write(&db, b"SQLite format 3\0")?;
            assert!(prepare(dir.path()).is_err());
            fs::remove_file(db)?;
        }
        Ok(())
    }
    #[test]
    fn kvn_rejects_injection_and_invalid_scalars() -> Result<()> {
        let good: Value = serde_json::from_str(&crate::space_track::tests::export_fixture(5))?;
        for (key, value) in [
            ("OBJECT_NAME", "bad\nORIGINATOR = false"),
            ("MEAN_MOTION_DDOT", "NaN"),
            ("PERIOD", "Inf"),
            ("ELEMENT_SET_NO", "1.5"),
            ("CREATION_DATE", "2019-02-29T00:00:00"),
        ] {
            let mut bad = good.clone();
            bad[key] = json!(value);
            assert!(write_kvn(&bad, &mut io::sink()).is_err());
        }
        Ok(())
    }
}
