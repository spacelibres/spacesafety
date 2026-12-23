//! Stage only comparison fields. Each source contributes at most one row per NORAD.
use super::{Connection, FIELDS, Input, Path, Result};
use crate::sources_load::{Source, latest, stage};
use rusqlite::{params_from_iter, types::Value};

const BOOK: [(&str, &str); 16] = [
    ("id", "NORAD Id"),
    ("name", "Space-Track Name"),
    ("cospar_id", "Intl Desig"),
    ("mass_kg", "COMSPOC Adopted Mass (kg)"),
    ("hard_body_radius_m", "COMSPOC HBR Mean (m)"),
    ("cross_section_avg_m2", "COMSPOC Cross Section Median (m^2)"),
    ("span_m", "COMSPOC Adopted Span (m)"),
    ("diameter_m", "COMSPOC Adopted Diameter (m)"),
    ("ballistic_coefficient", "COMSPOC Ballistic Coefficient"),
    ("manufacturer", "GCAT Manufacturer"),
    ("bus", "GCAT Bus"),
    ("orbit_type", "GCAT OrbitType"),
    ("inclination_deg", "GCAT Inclination (°)"),
    ("decay_date", "GCAT DecayDate"),
    ("dry_mass_kg", "GCAT DryMass (kg)"),
    ("length_m", "GCAT Length (m)"),
];
fn book(db: &Connection, root: &Path) -> Result<()> {
    let path = latest(&root.join("spacebook-satcat-details-csv"), "csv")?
        .ok_or("missing Spacebook details CSV")?;
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if meta.len() > 128 * 1024 * 1024 {
        return Err("oversized CSV".into());
    }
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(&file);
    let headers = reader.headers()?;
    let mut mapping = vec![];
    for (key, header) in BOOK {
        let mut indices = headers.iter().enumerate().filter(|(_, h)| *h == header);
        if let Some((i, _)) = indices.next() {
            if indices.next().is_some() {
                return Err("duplicate Spacebook column".into());
            }
            mapping.push((key, i))
        }
    }
    if mapping.len() < 2 || mapping[0].0 != "id" {
        return Err("unrecognized Spacebook CSV".into());
    }
    let names = mapping.iter().map(|m| m.0).collect::<Vec<_>>().join(",");
    let mut insert = db.prepare(&format!(
        "INSERT INTO temp.wide_input({names},src) VALUES({}1)",
        "?,".repeat(mapping.len())
    ))?;
    let mut count = 0;
    for row in reader.records() {
        let row = row.map_err(|_| "invalid Spacebook CSV")?;
        if row.as_slice().len() > 1024 * 1024 {
            return Err("oversized CSV record".into());
        }
        let id = row[mapping[0].1]
            .parse::<u32>()
            .map_err(|_| "invalid Spacebook number")?;
        let mut values = vec![Value::Integer(id.into())];
        for &(_, i) in &mapping[1..] {
            values.push(Value::Text(row[i].to_owned()))
        }
        insert.execute(params_from_iter(values))?;
        count += 1;
    }
    if count == 0 || file.metadata()?.modified()? != meta.modified()? {
        return Err("empty or changed Spacebook CSV".into());
    }
    Ok(())
}
fn local_book(db: &Connection) -> Result<()> {
    for (table, key, columns, select) in [
        (
            "sb_catalogue",
            "norad",
            "cospar_id,decay_date",
            "intl,decay",
        ),
        (
            "object_physics",
            "norad_id",
            "mass_kg,hard_body_radius_m,cross_section_avg_m2,span_m,diameter_m,ballistic_coefficient",
            "adopted_mass_kg,hbr_mean_m,cross_section_median_m2,adopted_span_m,adopted_diameter_m,ballistic_coefficient",
        ),
        (
            "object_launch_info",
            "norad_id",
            "manufacturer,bus,orbit_type,inclination_deg,decay_date,dry_mass_kg,length_m",
            "manufacturer,bus,orbit_type,inclination_deg,decay_date,dry_mass_kg,length_m",
        ),
    ] {
        if db.table_exists(Some("main"), table)? {
            let update = columns
                .split(',')
                .map(|c| format!("{c}=coalesce(excluded.{c},{c})"))
                .collect::<Vec<_>>()
                .join(",");
            db.execute(&format!("INSERT INTO temp.wide_input(id,src,{columns}) SELECT {key},1,{select} FROM main.{table} WHERE {key}>0 ON CONFLICT(id,src) DO UPDATE SET {update}"),[])?;
        }
    }
    Ok(())
}
pub(super) fn collect(db: &Connection, root: &Path, mode: Input) -> Result<()> {
    db.execute_batch(&format!("DROP TABLE IF EXISTS temp.wide_input;
        CREATE TEMP TABLE wide_input(id INTEGER CHECK(typeof(id)='integer' AND id BETWEEN 1 AND 999999999),src INTEGER,{},PRIMARY KEY(id,src)) WITHOUT ROWID;",FIELDS.join(",")))?;
    if mode == Input::Local {
        local_book(db)?
    } else {
        book(db, root)?
    }
    for (source, idx, table, columns, select) in [
        (
            Source::Satcat,
            0,
            "space_track_satcat",
            "name,cospar_id,object_class,country,launch_site,launch_date,decay_date,inclination_deg,period_min,apogee_km,perigee_km,rcs_size",
            "sat_name,intl_des,object_type,country,site,launch,decay,inclination_deg,period_min,apogee_km,perigee_km,rcs_size",
        ),
        (
            Source::Discos,
            2,
            "discos_objects",
            "name,cospar_id,object_class,mass_kg,cross_section_avg_m2,cross_section_max_m2,cross_section_min_m2,shape,span_m,diameter_m,decay_date",
            "name,cospar_id,object_class,mass,x_sect_avg,x_sect_max,x_sect_min,shape,span,diameter,pred_decay_date",
        ),
    ] {
        let input = if mode != Input::Archive {
            if !db.table_exists(Some("main"), table)? {
                continue;
            }
            format!("main.{table}")
        } else {
            let path = latest(&root.join(source.id()), "json")?
                .ok_or_else(|| format!("missing {} archive", source.id()))?;
            stage(db, source, &path)?;
            format!("temp.replay_{table}")
        };
        db.execute(&format!("INSERT OR REPLACE INTO temp.wide_input(id,src,{columns}) SELECT norad_id,{idx},{select} FROM {input} WHERE norad_id>0 ORDER BY rowid"),[])?;
        if mode == Input::Archive {
            db.execute_batch(&format!("DROP TABLE {input}"))?
        }
    }
    if mode == Input::Projected
        && !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM temp.wide_input WHERE src=0)",
            [],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err("projected mode requires a populated Space-Track SATCAT".into());
    }
    if db.table_exists(Some("main"), "keeptrack_object")? {
        db.execute_batch("INSERT OR REPLACE INTO temp.wide_input(id,src,name,country,launch_date,mass_kg,dry_mass_kg,length_m,diameter_m,span_m,manufacturer,bus,shape)
            SELECT norad_id,3,name,country,launch_date,launch_mass_kg,dry_mass_kg,length_m,diameter_m,span_m,manufacturer,bus,shape FROM main.keeptrack_object WHERE norad_id>0 ORDER BY rowid")?;
    }
    if db.table_exists(Some("main"), "satcat")? {
        db.execute_batch("INSERT INTO temp.wide_input(id,src,name,cospar_id,object_class,country,launch_site,launch_date,decay_date,period_min,inclination_deg,apogee_km,perigee_km,rcs_size)
            SELECT norad_id,4,name,intl_id,object_type,owner,launch_site,launch_date,decay_date,period,inclination,apogee,perigee,rcs_size FROM main.satcat WHERE norad_id>0 AND name LIKE '%Analyst Sat%'")?;
    }
    Ok(())
}
