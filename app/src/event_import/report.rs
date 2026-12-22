use super::{Connection, Feed, Path, Result, Value, json};

// Copy only the identifiers. Never attach a writable second database.
pub(super) fn catalogues(db: &mut Connection, wide: Option<&Path>) -> Result<()> {
    db.execute_batch("DROP TABLE IF EXISTS temp.event_wide")?;
    let Some(path) = wide else { return Ok(()) };
    if !path.try_exists()? {
        return Ok(());
    }
    let catalogue = crate::diagnostics::open(path)?;
    let tx = db.transaction()?;
    tx.execute_batch("CREATE TEMP TABLE event_wide(norad_id INTEGER PRIMARY KEY)")?;
    {
        let mut add = tx.prepare("INSERT INTO temp.event_wide VALUES(?)")?;
        let mut q = catalogue.prepare("SELECT norad_id FROM catalogue_wide WHERE norad_id>0")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            add.execute([r.get::<_, i64>(0)?])?;
        }
    }
    tx.commit()?;
    Ok(())
}
pub(super) fn summary(db: &Connection, feed: Feed, incoming: bool) -> Result<Value> {
    let table = feed.table();
    if !incoming && !db.table_exists(Some("main"), table)? {
        return Ok(Value::Null);
    }
    let from = if incoming {
        format!("temp.replay_{table}")
    } else {
        format!("main.{table}")
    };
    let n: i64 = db.query_row(&format!("SELECT count(*) FROM {from}"), [], |r| r.get(0))?;
    let mut report = json!({"scope":if incoming{"incoming"}else{"stored"},"total":n});
    if feed == Feed::Cdm {
        let q = format!(
            "SELECT count(*) FILTER(WHERE pc IS NULL),count(*) FILTER(WHERE pc=0),count(*) FILTER(WHERE pc<0 OR pc>1),max(min_range_km),count(*) FILTER(WHERE pc>=0.01 AND min_range_km>100),count(*) FILTER(WHERE pc>=0.01 AND min_range_km IS NOT NULL) FROM {from}"
        );
        report["quality"]=db.query_row(&q,[],|r|Ok(json!({"missing_pc":r.get::<_,i64>(0)?,"zero_pc":r.get::<_,i64>(1)?,"out_of_range_pc":r.get::<_,i64>(2)?,"max_range_km":r.get::<_,Option<f64>>(3)?,"high_pc_over_100_km":r.get::<_,i64>(4)?,"high_pc_with_range":r.get::<_,i64>(5)?})))?;
    }
    if feed == Feed::Frag {
        let q = format!(
            "SELECT count(*) FILTER(WHERE latitude_deg IS NULL OR longitude_deg IS NULL),count(*) FILTER(WHERE latitude_deg=0 AND longitude_deg=0) FROM {from}"
        );
        report["quality"] = db.query_row(&q, [], |r| {
            Ok(json!({"missing_position":r.get::<_,i64>(0)?,"zero_pair":r.get::<_,i64>(1)?}))
        })?;
    }
    if !matches!(feed, Feed::Cdm | Feed::Tip | Feed::Decay) {
        return Ok(report);
    }
    for (label, schema, source, col) in [
        ("spacetrack", "main", "space_track_satcat", "norad_id"),
        ("celestrak", "main", "ct_satcat", "norad"),
        ("wide", "temp", "event_wide", "norad_id"),
    ] {
        if !db.table_exists(Some(schema), source)? {
            continue;
        }
        let found =
            |key: &str| format!("EXISTS(SELECT 1 FROM {schema}.{source} s WHERE s.{col}=e.{key})");
        let data = if feed == Feed::Cdm {
            let (a, b) = (found("sat1_norad"), found("sat2_norad"));
            let q = format!(
                "SELECT count(*) FILTER(WHERE {a}),count(*) FILTER(WHERE {b}),count(*) FILTER(WHERE {a} AND {b}) FROM {from} e"
            );
            db.query_row(&q,[],|r|Ok(json!({"sat1":r.get::<_,i64>(0)?,"sat2":r.get::<_,i64>(1)?,"both":r.get::<_,i64>(2)?})))?
        } else {
            let q = format!("SELECT count(*) FROM {from} e WHERE {}", found("norad_id"));
            json!({"matched":db.query_row(&q,[],|r|r.get::<_,i64>(0))?})
        };
        report["catalogues"][label] = data;
    }
    Ok(report)
}

// Compatibility checks describe the historical reference data, not universal physical limits.
// A reported zero is preserved by ingestion even if this audit flags the sample for review.
pub(super) fn audit(db: &mut Connection, o: &super::Options, feeds: &Value) -> Result<Value> {
    let mut failures = Vec::new();
    let mut skipped = Vec::new();
    for feed in Feed::ALL {
        let s = &feeds[feed.name()]["summary"];
        if s.is_null() {
            skipped.push(feed.name());
            continue;
        }
        if s["total"] == 0 {
            failures.push(feed.name());
            continue;
        }
        let q = &s["quality"];
        if feed == Feed::Cdm {
            if q["missing_pc"] == 0 || q["zero_pc"] != 0 || q["out_of_range_pc"] != 0 {
                failures.push("cdm_probability")
            }
            if q["max_range_km"].as_f64().is_none_or(|km| km >= 5000.) {
                failures.push("cdm_range")
            }
            if q["high_pc_over_100_km"].as_u64().unwrap_or_default() * 20
                >= q["high_pc_with_range"].as_u64().unwrap_or_default()
            {
                failures.push("cdm_high_pc_distance")
            }
            let wide = &s["catalogues"]["wide"];
            if wide.is_null() {
                skipped.push("wide")
            } else if wide["both"] != s["total"] {
                failures.push("cdm_wide")
            }
        }
        if feed == Feed::Frag && (q["missing_position"] == s["total"] || q["zero_pair"] != 0) {
            failures.push("fragmentation_coordinates")
        }
    }
    for (feed, label) in [
        (Feed::Weather, "weather_archive"),
        (Feed::Eop, "eop_archive"),
    ] {
        if let Some(p) = o.latest(feed)? {
            let tx = db.transaction()?;
            if !matches!(super::stage(&tx,feed,&p),Ok((_,n)) if n>20000) {
                failures.push(label)
            }
            tx.rollback()?;
        } else {
            skipped.push(label)
        }
    }
    if Feed::ALL
        .iter()
        .all(|f| feeds[f.name()]["summary"].is_null())
    {
        failures.push("no_event_tables")
    }
    Ok(json!({"passed":failures.is_empty(),"failed":failures,"skipped":skipped}))
}
