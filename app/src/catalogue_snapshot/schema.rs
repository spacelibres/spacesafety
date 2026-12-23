use super::*;
use std::collections::{BTreeMap, BTreeSet};
type Tables = BTreeMap<&'static str, Vec<&'static str>>;
pub(super) struct Plan {
    pub tables: Tables,
    pub debris: bool,
}
// Explicit schema even in historical mode. Never replay source DDL.
const LEGACY: &[(&str, &str)] = &[
    (
        "data_sources",
        "id,label,kind,format,credential_env,refresh_minutes,enabled,notes,last_success_at,last_attempt_at,last_error,created_at,updated_at",
    ),
    (
        "derived_state",
        "norad_id,kind,source_id,field,value_num,value_text,unit,method,input_hash,computed_at",
    ),
    (
        "discos_objects",
        "discos_id,norad_id,cospar_id,name,object_class,mission,mass,shape,width,height,depth,diameter,span,x_sect_max,x_sect_min,x_sect_avg,first_epoch,pred_decay_date,updated_at",
    ),
    (
        "master_conflict",
        "id,norad_id,field,claims_json,chosen_value,resolution,reason,detected_at",
    ),
    (
        "master_element_set",
        "norad_id,source_id,trajectory_id,epoch,arc_hours,sigma_km,alternatives,selected_at",
    ),
    (
        "master_object",
        "norad_id,name,alias_names,cospar_id,object_class,satcat_type,owner,launch_date,decay_date,mass_kg,cross_section_avg_m2,cross_section_max_m2,cross_section_min_m2,shape,status,maneuverable,sources,source_count,covariance_start,covariance_stop,hard_body_radius_m,span_m,diameter_m,dry_mass_kg,length_m,ballistic_coefficient,shape_number,manufacturer,bus,orbit_type,motor,value_sources,merged_at,country,launch_site,catalog_period_min,catalog_inclination_deg,catalog_apogee_km,catalog_perigee_km,rcs_size,current",
    ),
    (
        "object_launch_info",
        "norad_id,jcat,launch_tag,piece,object_type,payload_name,launch_date,separation_date,decay_date,owner,state,manufacturer,bus,mass_kg,dry_mass_kg,length_m,diameter_m,span_m,shape,perigee_km,apogee_km,inclination_deg,orbit_type,motor,alt_names,updated_at",
    ),
    (
        "object_physics",
        "norad_id,adopted_mass_kg,adopted_span_m,adopted_diameter_m,ballistic_coefficient,hbr_mean_m,hbr_median_m,hbr_lo_m,hbr_hi_m,hbr_encap_m,cross_section_median_m2,solar_radiation_pressure,shape_number,updated_at",
    ),
    (
        "objects",
        "id,operator_id,object_name,norad_id,hard_body_radius,maneuverability,alive,created_at,updated_at",
    ),
    (
        "operators",
        "id,name,email,phone,max_objects,created_at,updated_at",
    ),
    (
        "satcat",
        "norad_id,entity_id,intl_id,name,object_type,owner,launch_site,launch_date,decay_date,period,inclination,apogee,perigee,rcs_size,source_snapshot,updated_at,status,ops_status_code,covariance_start,covariance_stop,reference_ephemeris_start,reference_ephemeris_stop",
    ),
    (
        "source_fetches",
        "id,source_id,started_at,finished_at,status,bytes,records,path,sha256,error,seq,etag,last_modified",
    ),
    (
        "space_track_satcat",
        "norad_id,intl_des,object_type,sat_name,country,launch,site,decay,period_min,inclination_deg,apogee_km,perigee_km,rcs_value,rcs_size,current,comment,comment_code,file_ref,launch_year,launch_num,launch_piece,updated_at",
    ),
];
const CT: [&str; 4] = ["ct_gp", "ct_fengyun", "ct_iridium", "ct_cosmos"];
fn allowed(legacy: bool) -> Tables {
    if legacy {
        return LEGACY
            .iter()
            .map(|&(t, s)| (t, s.split(',').collect()))
            .collect();
    }
    let mut tables = Tables::new();
    for (t, fields) in spacesafety_catalogue::report::tables() {
        let mut cols = fields
            .iter()
            .map(|f| f.projection.unwrap().1)
            .collect::<BTreeSet<_>>();
        cols.extend(["norad_id", "updated_at", "fetched_at"]);
        match t {
            "sb_status" => {
                cols.insert("spacebook_id");
            }
            "sb_reference" => {
                cols.insert("comspoc_id");
            }
            _ => {}
        }
        tables.insert(t, cols.into_iter().collect());
    }
    for (t, s) in [
        (
            "ct_satcat",
            "norad,name,intl,kind,status,owner,launch,site,decay,period,inclination,apogee,perigee,rcs,data_status,center,orbit_type",
        ),
        ("space_track_gp", "norad_id,epoch"),
        (
            "space_track_omm",
            "norad_id,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar",
        ),
        (
            "sb_omm",
            "norad,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,bstar",
        ),
    ] {
        tables.insert(t, s.split(',').collect());
    }
    for t in CT {
        tables.insert(t,"norad,name,intl,epoch,motion,eccentricity,inclination,raan,argp,anomaly,ephemeris,classification,element,revolution,bstar,dot,ddot".split(',').collect());
    }
    tables
}
pub(super) fn plan(db: &Connection, legacy: bool) -> Result<Plan> {
    let mut tables = Tables::new();
    for (t, mut cols) in allowed(legacy) {
        if !db.table_exists(Some("main"), t)? {
            continue;
        }
        let stmt = db.prepare(&format!("SELECT * FROM main.{t} LIMIT 0"))?;
        let names = stmt.column_names();
        if legacy && names.iter().any(|k| !cols.contains(k)) {
            return Err(format!("unregistered legacy column in {t}").into());
        }
        cols.retain(|k| names.contains(k));
        if cols.is_empty() {
            return Err(format!("no registered columns in {t}").into());
        }
        tables.insert(t, cols);
    }
    if !tables.keys().any(|t| {
        if legacy {
            *t == "master_object"
        } else {
            spacesafety_catalogue::report::tables().contains_key(t)
        }
    }) {
        return Err("missing catalogue tables".into());
    }
    let debris = !legacy && crate::debris::relation(db)? == "ct_all_gp";
    if debris
        && (!tables.contains_key("ct_satcat")
            || CT
                .iter()
                .any(|t| !tables.contains_key(t) || tables.get(t) != tables.get("ct_gp")))
    {
        return Err("incomplete public GP view inputs".into());
    }
    Ok(Plan { tables, debris })
}
