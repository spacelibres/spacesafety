use super::*;
use rusqlite::{Connection, Statement, types::Value as Cell};

pub(super) const SAT: &str = "spacebook-satcat";
pub(super) const ST: &str = "space-track";
pub(super) const CT: &str = "celestrak-satcat";
pub(super) const ESA: &str = "discos";
pub(super) const PHYS: &str = "spacebook-physics";
pub(super) const LAUNCH: &str = "spacebook-launch";

type Mapping = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
);
const TEXT: Option<&str> = None;
const NUMBER: Option<&str> = Some("");
const INPUTS: [(&str, &str, &[Mapping]); 8] = [
    (
        "celestrak-gp",
        "ct_gp",
        &[("name", "name", "OBJECT_NAME", TEXT)],
    ),
    (
        "space-track-gp",
        "space_track_gp",
        &[("name", "name", "OBJECT_NAME", TEXT)],
    ),
    (
        SAT,
        "satcat",
        &[
            ("name", "name", "OBJECT_NAME", TEXT),
            ("object_type", "object_class", "OBJECT_TYPE", TEXT),
            ("owner", "owner", "OWNER", TEXT),
            ("launch_date", "launch_date", "LAUNCH_DATE", TEXT),
            ("launch_site", "launch_site", "LAUNCH_SITE", TEXT),
            ("decay_date", "decay_date", "DECAY_DATE", TEXT),
            ("inclination", "inclination_deg", "INCLINATION", Some("deg")),
            ("period", "catalog_period_min", "PERIOD", Some("min")),
            ("apogee", "catalog_apogee_km", "APOGEE", Some("km")),
            ("perigee", "catalog_perigee_km", "PERIGEE", Some("km")),
            ("rcs_size", "rcs_size", "RCS_SIZE", TEXT),
            ("status", "status", "STATUS", TEXT),
            (
                "covariance_start",
                "covariance_start",
                "COVARIANCE_START",
                TEXT,
            ),
            (
                "covariance_stop",
                "covariance_stop",
                "COVARIANCE_STOP",
                TEXT,
            ),
        ],
    ),
    (
        ST,
        "space_track_satcat",
        &[
            ("sat_name", "name", "SATNAME", TEXT),
            ("intl_des", "cospar_id", "INTLDES", TEXT),
            ("object_type", "object_class", "OBJECT_TYPE", TEXT),
            ("country", "country", "COUNTRY", TEXT),
            ("site", "launch_site", "SITE", TEXT),
            ("launch", "launch_date", "LAUNCH", TEXT),
            ("decay", "decay_date", "DECAY", TEXT),
            (
                "inclination_deg",
                "inclination_deg",
                "INCLINATION",
                Some("deg"),
            ),
            ("period_min", "catalog_period_min", "PERIOD", Some("min")),
            ("apogee_km", "catalog_apogee_km", "APOGEE", Some("km")),
            ("perigee_km", "catalog_perigee_km", "PERIGEE", Some("km")),
            ("rcs_size", "rcs_size", "RCS_SIZE", TEXT),
            ("current", "current", "CURRENT", TEXT),
        ],
    ),
    (
        CT,
        "ct_satcat",
        &[
            ("name", "name", "OBJECT_NAME", TEXT),
            ("intl", "cospar_id", "OBJECT_ID", TEXT),
            ("kind", "object_class", "OBJECT_TYPE", TEXT),
            ("owner", "owner", "OWNER", TEXT),
            ("launch", "launch_date", "LAUNCH_DATE", TEXT),
            ("site", "launch_site", "LAUNCH_SITE", TEXT),
            ("decay", "decay_date", "DECAY_DATE", TEXT),
            ("status", "status", "OPS_STATUS_CODE", TEXT),
            ("inclination", "inclination_deg", "INCLINATION", Some("deg")),
            ("period", "catalog_period_min", "PERIOD", Some("min")),
            ("apogee", "catalog_apogee_km", "APOGEE", Some("km")),
            ("perigee", "catalog_perigee_km", "PERIGEE", Some("km")),
        ],
    ),
    (
        ESA,
        "discos_objects",
        &[
            ("name", "name", "name", TEXT),
            ("cospar_id", "cospar_id", "cosparId", TEXT),
            ("object_class", "object_class", "objectClass", TEXT),
            ("mass", "mass_kg", "mass", Some("kg")),
            (
                "x_sect_avg",
                "cross_section_avg_m2",
                "xSectAvg",
                Some("m^2"),
            ),
            (
                "x_sect_max",
                "cross_section_max_m2",
                "xSectMax",
                Some("m^2"),
            ),
            (
                "x_sect_min",
                "cross_section_min_m2",
                "xSectMin",
                Some("m^2"),
            ),
            ("shape", "shape", "shape", TEXT),
            ("first_epoch", "first_epoch", "firstEpoch", TEXT),
            (
                "pred_decay_date",
                "decay_date_predicted",
                "predDecayDate",
                TEXT,
            ),
        ],
    ),
    (
        PHYS,
        "object_physics",
        &[
            (
                "adopted_mass_kg",
                "mass_kg",
                "COMSPOC Adopted Mass (kg)",
                Some("kg"),
            ),
            (
                "hbr_mean_m",
                "hard_body_radius_m",
                "COMSPOC HBR Mean (m)",
                Some("m"),
            ),
            (
                "cross_section_median_m2",
                "cross_section_avg_m2",
                "COMSPOC Cross Section Median (m^2)",
                Some("m^2"),
            ),
            (
                "adopted_span_m",
                "span_m",
                "COMSPOC Adopted Span (m)",
                Some("m"),
            ),
            (
                "adopted_diameter_m",
                "diameter_m",
                "COMSPOC Adopted Diameter (m)",
                Some("m"),
            ),
            (
                "ballistic_coefficient",
                "ballistic_coefficient",
                "COMSPOC Ballistic Coefficient",
                NUMBER,
            ),
            (
                "shape_number",
                "shape_number",
                "COMSPOC Shape Number",
                NUMBER,
            ),
        ],
    ),
    (
        LAUNCH,
        "object_launch_info",
        &[
            ("manufacturer", "manufacturer", "GCAT Manufacturer", TEXT),
            ("bus", "bus", "GCAT Bus", TEXT),
            (
                "dry_mass_kg",
                "dry_mass_kg",
                "GCAT DryMass (kg)",
                Some("kg"),
            ),
            ("length_m", "length_m", "GCAT Length (m)", Some("m")),
            ("orbit_type", "orbit_type", "GCAT OrbitType", TEXT),
            ("motor", "motor", "GCAT Motor", TEXT),
            ("span_m", "span_m", "GCAT Span (m)", Some("m")),
            ("diameter_m", "diameter_m", "GCAT Diameter (m)", Some("m")),
            ("shape", "shape", "GCAT Shape", TEXT),
        ],
    ),
];

pub(super) struct Claim {
    pub field: &'static str,
    pub source: &'static str,
    pub raw: &'static str,
    pub unit: Option<&'static str>,
    pub value: Cell,
}
pub(super) struct View {
    pub id: i64,
    pub sources: Vec<&'static str>,
    pub claims: Vec<Claim>,
}
impl View {
    pub fn get(&self, source: &str, field: &str) -> Option<&Cell> {
        self.claims
            .iter()
            .find(|c| c.source == source && c.field == field)
            .map(|c| &c.value)
    }
    pub fn text(&self, source: &str, field: &str) -> Option<&str> {
        match self.get(source, field)? {
            Cell::Text(v) => Some(v.trim()),
            _ => None,
        }
    }
    pub fn number(&self, source: &str, field: &str) -> Option<f64> {
        match self.get(source, field)? {
            Cell::Real(v) => Some(*v),
            _ => None,
        }
    }
}

struct Feed<'a> {
    source: &'static str,
    fields: &'static [Mapping],
    query: Statement<'a>,
}
pub(super) struct Inputs<'a> {
    pub ids: String,
    feeds: Vec<Feed<'a>>,
}
impl<'a> Inputs<'a> {
    pub fn new(db: &'a Connection) -> Result<Self> {
        let mut ids = Vec::new();
        let mut feeds = Vec::new();
        for (source, table, fields) in INPUTS {
            if !db.table_exists(None, table)? {
                continue;
            }
            let key = if matches!(source, CT | "celestrak-gp") {
                "norad"
            } else {
                "norad_id"
            };
            ids.push(format!(
                "SELECT {key} AS n FROM {table} WHERE {key} IS NOT NULL"
            ));
            let names = fields.iter().map(|f| f.0).collect::<Vec<_>>().join(",");
            let order = if source == ESA {
                " ORDER BY updated_at DESC,discos_id"
            } else {
                ""
            };
            let query = db.prepare(&format!(
                "SELECT {names} FROM {table} WHERE {key}=?1{order} LIMIT 1"
            ))?;
            feeds.push(Feed {
                source,
                fields,
                query,
            });
        }
        if db.table_exists(None, "objects")? {
            ids.push(
                "SELECT DISTINCT norad_id AS n FROM objects WHERE norad_id IS NOT NULL".into(),
            );
        }
        if db.table_exists(None, "space_track_omm")? {
            ids.push("SELECT norad_id AS n FROM space_track_omm WHERE norad_id IS NOT NULL".into());
        }
        if ids.is_empty() {
            return Err("no catalogue input tables".into());
        }
        let ids = format!("{} ORDER BY n", ids.join(" UNION "));
        Ok(Self { ids, feeds })
    }
    pub fn next_view(&mut self, id: i64) -> Result<View> {
        if !(1..=999_999_999).contains(&id) {
            return Err("invalid catalogue number".into());
        }
        let mut view = View {
            id,
            sources: Vec::new(),
            claims: Vec::new(),
        };
        for feed in &mut self.feeds {
            let mut rows = feed.query.query([id])?;
            let Some(row) = rows.next()? else { continue };
            view.sources.push(if feed.source == SAT {
                "satcat"
            } else {
                feed.source
            });
            for (i, &(_, field, raw, unit)) in feed.fields.iter().enumerate() {
                let value = match unit {
                    None => match row.get::<_, Option<String>>(i)? {
                        Some(s) if !s.trim().is_empty() => Cell::Text(s),
                        _ => continue,
                    },
                    Some(_) => match row.get::<_, Option<f64>>(i)? {
                        Some(n) if n.is_finite() => Cell::Real(n),
                        None => continue,
                        _ => return Err("nonfinite source field".into()),
                    },
                };
                view.claims.push(Claim {
                    source: feed.source,
                    field,
                    raw,
                    unit: unit.filter(|s| !s.is_empty()),
                    value,
                });
            }
        }
        Ok(view)
    }
}
