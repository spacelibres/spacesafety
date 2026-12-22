//! Explicit exports only. Write one complete file and publish by renaming.
use crate::{Result, store};
use rusqlite::{Connection, OptionalExtension};
use serde_json::json;
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
};

pub(super) fn write(
    db: &Connection,
    dir: &Path,
    stem: &str,
    emit: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<()> {
    let stamp = store::utc(db, store::now_ms()?)?;
    let day = &stamp[..10];
    let folder = dir.join(day);
    fs::create_dir_all(&folder)?;
    let tmp = folder.join(format!(".{stem}-{}.tmp", store::uuid(db)?));
    let file = fs::File::create_new(&tmp)?;
    let result = (|| {
        let mut writer = BufWriter::new(file);
        emit(&mut writer)?;
        writer.flush()?;
        drop(writer);
        fs::rename(&tmp, folder.join(format!("{stem}-{day}.json")))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
pub(super) fn socrates(db: &mut Connection, dir: &Path) -> Result<()> {
    let tx = db.transaction()?;
    write(&tx, dir, "socrates", |writer| {
        let modified: Option<String> = tx
            .query_row(
                "SELECT value FROM socrates_meta WHERE key='source_last_modified'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        writer.write_all(br#"{"lastModified":"#)?;
        serde_json::to_writer(&mut *writer, &modified)?;
        writer.write_all(br#","rows":["#)?;
        let mut stmt=tx.prepare("SELECT norad1,name1,age1_d,norad2,name2,age2_d,tca,min_range_km,rel_speed_kms,max_prob,dilution FROM socrates_event")?;
        let mut rows = stmt.query([])?;
        let mut first = true;
        while let Some(r) = rows.next()? {
            if !first {
                writer.write_all(b",")?
            }
            first = false;
            let row = json!({"norad1":r.get::<_,i64>(0)?,"name1":r.get::<_,String>(1)?,"age1":r.get::<_,Option<f64>>(2)?,
                "norad2":r.get::<_,i64>(3)?,"name2":r.get::<_,String>(4)?,"age2":r.get::<_,Option<f64>>(5)?,
                "tca":r.get::<_,Option<String>>(6)?,"minRangeKm":r.get::<_,Option<f64>>(7)?,
                "relSpeedKmS":r.get::<_,Option<f64>>(8)?,"maxProb":r.get::<_,Option<f64>>(9)?,"dilution":r.get::<_,Option<f64>>(10)?});
            serde_json::to_writer(&mut *writer, &row)?;
        }
        if first {
            return Err("empty SOCRATES".into());
        }
        writer.write_all(b"]}")?;
        Ok(())
    })?;
    tx.commit()?;
    Ok(())
}
