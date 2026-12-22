//! Keep human choices separate from defaults so a missing measurement can return.
use super::{Cell, Connection, FIELDS, Result, WIDE, choose};
use rusqlite::params;
pub(super) fn prepare(db: &Connection, check: bool) -> Result<i64> {
    let existing = db.table_exists(Some("main"), "catalogue_wide")?;
    let tracked = db.table_exists(Some("main"), "wide_override")?;
    db.execute_batch("DROP TABLE IF EXISTS temp.pending_choices;
        CREATE TEMP TABLE pending_choices(id INTEGER,field TEXT,source TEXT,PRIMARY KEY(id,field)) WITHOUT ROWID")?;
    let mut previous = 0;
    if existing {
        let mut query = db.prepare("SELECT * FROM main.catalogue_wide")?;
        let expected = super::columns();
        if !query
            .column_names()
            .iter()
            .copied()
            .eq(expected.iter().map(|c| c.0.as_str()))
        {
            return Err("unexpected wide schema".into());
        }
        if !tracked {
            let mut add = db.prepare("INSERT INTO pending_choices VALUES(?,?,?)")?;
            let mut rows = query.query([])?;
            while let Some(r) = rows.next()? {
                let id: i64 = r.get(0)?;
                previous += 1;
                for (i, key) in FIELDS.iter().enumerate() {
                    let Some(old) = r.get::<_, Option<String>>(6 + i * 6)? else {
                        continue;
                    };
                    if !WIDE.contains(&old.as_str()) {
                        continue;
                    }
                    let values = (1..=5)
                        .map(|j| r.get::<_, Cell>(j + i * 6))
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    if choose(key, &values) != Some(old.as_str()) {
                        add.execute(params![id, key, old])?;
                    }
                }
            }
        } else {
            previous =
                db.query_row("SELECT count(*) FROM main.catalogue_wide", [], |r| r.get(0))?;
        }
    }
    if tracked {
        db.execute_batch(
            "INSERT INTO temp.pending_choices SELECT id,field,source FROM main.wide_override",
        )?;
    }
    if !check {
        let fields = super::columns()
            .into_iter()
            .map(|(name, kind)| format!("{name} {kind}"))
            .collect::<Vec<_>>()
            .join(",");
        db.execute_batch(&format!("CREATE TABLE IF NOT EXISTS main.catalogue_wide({fields});
            CREATE TABLE IF NOT EXISTS main.wide_override(id INTEGER,field TEXT,source TEXT,PRIMARY KEY(id,field)) WITHOUT ROWID;
            INSERT OR IGNORE INTO main.wide_override SELECT * FROM temp.pending_choices;
            DELETE FROM main.catalogue_wide;"))?;
        for key in FIELDS {
            db.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS main.wide_pick_{key} AFTER UPDATE OF {key}__chosen ON catalogue_wide BEGIN
                DELETE FROM wide_override WHERE id=NEW.norad_id AND field='{key}';
                INSERT INTO wide_override SELECT NEW.norad_id,'{key}',NEW.{key}__chosen WHERE NEW.{key}__chosen IS NOT NULL;
                END;"))?;
        }
    }
    Ok(previous)
}
