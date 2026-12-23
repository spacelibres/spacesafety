use super::*;

pub(super) fn wide(db: &Connection, q: &mut Queue, opt: &Options, now: i64) -> Result<()> {
    q.debris=db.query_row("SELECT count(*) FROM main.catalogue_wide WHERE decay_date__spacetrack IS NULL AND object_class__spacetrack='DEBRIS'",[],|r|r.get::<_,i64>(0))?.try_into()?;
    let mut date_query = db.prepare("SELECT unixepoch(?1)")?;
    let mut query=db.prepare("SELECT norad_id,coalesce(name__spacetrack,name__spacebook,name__discos),
        cospar_id__spacetrack,country__spacetrack,launch_date__spacetrack,
        manufacturer__spacebook,bus__spacebook,coalesce(mass_kg__discos,mass_kg__spacebook),shape__discos
        FROM main.catalogue_wide WHERE decay_date__spacetrack IS NULL
        AND object_class__spacetrack='PAYLOAD' AND launch_date__spacetrack IS NOT NULL")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let mut missing = vec![];
        for (i, key) in TARGETS.iter().enumerate() {
            use rusqlite::types::ValueRef;
            if matches!(row.get_ref(i + 5)?, ValueRef::Null | ValueRef::Text(b"")) {
                missing.push(*key)
            }
        }
        q.push(
            Candidate {
                norad_id: row.get(0)?,
                name: row.get(1)?,
                cospar_id: row.get(2)?,
                object_class: "PAYLOAD".into(),
                country: row.get(3)?,
                launch_date: row.get(4)?,
                missing,
            },
            &mut date_query,
            opt,
            now,
        )?;
    }
    Ok(())
}

pub(super) fn leo(db: &Connection, q: &mut Queue, opt: &Options, now: i64) -> Result<Value> {
    if !db.table_exists(None, "ct_satcat")? {
        return Err("LEO selection requires ct_satcat".into());
    }
    let mut date_query = db.prepare("SELECT unixepoch(?1)")?;
    scan_objects(
        db,
        Some(&mut |o, status| {
            if status != LeoStatus::Included.code() {
                return Ok(());
            }
            if o.value("decay_date").is_some() {
                q.conflicting_decay += 1;
                return Ok(());
            }
            let class = o
                .value("object_type")
                .or_else(|| o.value("object_class"))
                .unwrap_or_default();
            if class.eq_ignore_ascii_case("DEBRIS") {
                q.debris += 1
            }
            if !class.eq_ignore_ascii_case("PAYLOAD") {
                return Ok(());
            }
            let targets = if opt.fields.is_empty() {
                &TARGETS[..]
            } else {
                &opt.fields
            };
            let missing = targets
                .iter()
                .copied()
                .filter(|&key| {
                    if key == "mass_kg" && opt.fields.is_empty() {
                        return ["mass_kg", "adopted_mass_kg", "gcat_mass_kg"]
                            .iter()
                            .all(|k| o.value(k).is_none());
                    }
                    o.value(key).is_none()
                })
                .collect();
            q.push(
                Candidate {
                    norad_id: o.norad_id,
                    name: o.value("name").map(str::to_owned),
                    cospar_id: o.value("cospar_id").map(str::to_owned),
                    object_class: class.into(),
                    country: o.value("country").map(str::to_owned),
                    launch_date: o
                        .launch_day()
                        .map(|(y, m, d)| format!("{y:04}-{m:02}-{d:02}")),
                    missing,
                },
                &mut date_query,
                opt,
                now,
            )
        }),
        None,
        false,
    )
}
