use super::fields::*;
use crate::Result;
use rusqlite::Connection;

// Column names are compile-time constants. A dash means the source has no corresponding measurement.
pub(super) struct Source {
    pub table: &'static str,
    key: &'static str,
    columns: [&'static str; N],
}
pub(super) const TRACK: usize = 0;
pub(super) const BOOK: usize = 1;
pub(super) const PHYSICS: usize = 2;
pub(super) const DISCOS: usize = 4;
pub(super) const SATCAT: usize = 6;
pub(super) const S: usize = 10;
#[rustfmt::skip]
pub(super) const SOURCES:[Source;S]=[
    Source{table:"space_track_satcat",key:"norad_id",columns:[
        "sat_name","intl_des","object_type","country","site","launch","decay","inclination_deg","period_min","apogee_km","perigee_km","rcs_size",
        "-","-","-","-","-","-","-","-","-","-","-","-","-","-"]},
    Source{table:"satcat",key:"norad_id",columns:[
        "name","intl_id","object_type","-","launch_site","launch_date","decay_date","inclination","period","apogee","perigee","rcs_size",
        "-","-","-","-","-","-","-","-","-","-","-","-","-","owner"]},
    Source{table:"object_physics",key:"norad_id",columns:[
        "-","-","-","-","-","-","-","-","-","-","-","-",
        "adopted_mass_kg","-","hbr_mean_m","cross_section_median_m2","adopted_span_m","adopted_diameter_m","-","ballistic_coefficient","-","-","-","-","-","-"]},
    Source{table:"object_launch_info",key:"norad_id",columns:[
        "-","-","-","-","-","launch_date","decay_date","inclination_deg","-","apogee_km","perigee_km","-",
        "mass_kg","dry_mass_kg","-","-","span_m","diameter_m","length_m","-","shape","manufacturer","bus","orbit_type","motor","owner"]},
    Source{table:"discos_objects",key:"norad_id",columns:[
        "name","cospar_id","object_class","-","-","-","pred_decay_date","-","-","-","-","-",
        "mass","-","-","x_sect_avg","span","diameter","-","-","shape","-","-","-","-","-"]},
    Source{table:"keeptrack_object",key:"norad_id",columns:[
        "name","cospar_id","-","country","launch_site","launch_date","-","-","-","-","-","-",
        "launch_mass_kg","dry_mass_kg","-","-","span_m","diameter_m","length_m","-","shape","manufacturer","bus","-","motor","owner"]},
    Source{table:"ct_satcat",key:"norad",columns:[
        "name","intl","kind","owner","site","launch","decay","inclination","period","apogee","perigee","-",
        "-","-","-","-","-","-","-","-","-","-","-","-","-","-"]},
    Source{table:"ct_gp",key:"norad",columns:[
        "name","intl","-","-","-","-","-","inclination","-","-","-","-",
        "-","-","-","-","-","-","-","-","-","-","-","-","-","-"]},
    Source{table:"sl_index",key:"norad",columns:[
        "name","-","-","-","-","-","-","-","-","-","-","-",
        "-","-","-","-","-","-","-","-","-","-","-","-","-","-"]},
    Source{table:"space_track_gp",key:"norad_id",columns:[
        "name","-","-","-","-","-","-","-","-","-","-","-",
        "-","-","-","-","-","-","-","-","-","-","-","-","-","-"]},
];
impl Source {
    pub fn supports(&self, i: usize) -> bool {
        self.columns[i] != "-"
    }
}
pub(super) fn query(db: &Connection, available: &mut [bool; S]) -> Result<String> {
    let mut parts = Vec::new();
    for (i, source) in SOURCES.iter().enumerate() {
        let Source {
            table,
            key,
            columns,
        } = source;
        if !db.table_exists(None, *table)? {
            continue;
        }
        let table = if *table == "ct_gp" {
            crate::debris::relation(db)?
        } else {
            *table
        };
        available[i] = true;
        let cols = columns
            .iter()
            .map(|&s| if s == "-" { "NULL" } else { s })
            .collect::<Vec<_>>()
            .join(",");
        let extra = if i == SATCAT {
            "center,orbit_type"
        } else {
            "NULL,NULL"
        };
        parts.push(format!(
            "SELECT {key},{i},{cols},{extra} FROM {table} WHERE {key}>0 AND typeof({key})='integer'"
        ));
    }
    if parts.is_empty() {
        return Err("no catalogue tables".into());
    }
    Ok(format!("{} ORDER BY 1", parts.join(" UNION ALL ")))
}
