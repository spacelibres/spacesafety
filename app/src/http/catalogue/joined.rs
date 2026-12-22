//! Authorized local projections only. All identifiers are fixed here.
//! No catalogue preference participates in selecting propagation elements.
use super::*;

pub(super) const SOURCES: [&str; 7] = [
    "satcat",
    "gp",
    "manifest",
    "spacetrack",
    "stgp",
    "discos",
    "keeptrack",
];
struct Source {
    table: &'static str,
    key: &'static str,
    name: &'static str,
    fields: &'static [(&'static str, &'static str)],
    timestamp: Option<&'static str>,
}
const INPUTS: [Source; 7] = [
    Source {
        table: "ct_satcat",
        key: "norad",
        name: "name",
        timestamp: None,
        fields: &[
            ("cospar_id", "intl"),
            ("object_class", "kind"),
            ("country", "owner"),
            ("launch_site", "site"),
            ("launch_date", "launch"),
            ("decay_date", "decay"),
            ("period_min", "period"),
            ("inclination_deg", "inclination"),
            ("apogee_km", "apogee"),
            ("perigee_km", "perigee"),
            ("orbit_type", "orbit_type"),
        ],
    },
    Source {
        table: "ct_gp",
        key: "norad",
        name: "name",
        timestamp: None,
        fields: &[("cospar_id", "intl"), ("inclination_deg", "inclination")],
    },
    Source {
        table: "sl_index",
        key: "norad",
        name: "name",
        timestamp: None,
        fields: &[],
    },
    Source {
        table: "space_track_satcat",
        key: "norad_id",
        name: "sat_name",
        timestamp: Some("updated_at"),
        fields: &[
            ("cospar_id", "intl_des"),
            ("object_class", "object_type"),
            ("country", "country"),
            ("launch_site", "site"),
            ("launch_date", "launch"),
            ("decay_date", "decay"),
            ("period_min", "period_min"),
            ("inclination_deg", "inclination_deg"),
            ("apogee_km", "apogee_km"),
            ("perigee_km", "perigee_km"),
            ("rcs_size", "rcs_size"),
        ],
    },
    Source {
        table: "space_track_gp",
        key: "norad_id",
        name: "name",
        timestamp: Some("updated_at"),
        fields: &[],
    },
    Source {
        table: "discos_objects",
        key: "norad_id",
        name: "name",
        timestamp: Some("updated_at"),
        fields: &[
            ("cospar_id", "cospar_id"),
            ("object_class", "object_class"),
            ("mass_kg", "mass"),
            ("shape", "shape"),
            ("span_m", "span"),
            ("diameter_m", "diameter"),
            ("cross_section_avg_m2", "x_sect_avg"),
            ("cross_section_min_m2", "x_sect_min"),
            ("cross_section_max_m2", "x_sect_max"),
        ],
    },
    Source {
        table: "keeptrack_object",
        key: "norad_id",
        name: "name",
        timestamp: Some("fetched_at"),
        fields: &[
            ("cospar_id", "cospar_id"),
            ("country", "country"),
            ("launch_site", "launch_site"),
            ("launch_date", "launch_date"),
            ("manufacturer", "manufacturer"),
            ("shape", "shape"),
            ("span_m", "span_m"),
            ("diameter_m", "diameter_m"),
            ("bus", "bus"),
            ("dry_mass_kg", "dry_mass_kg"),
            ("length_m", "length_m"),
        ],
    },
];
pub(in crate::http) struct Joined {
    pub(super) detail: String,
    pub(super) index: String,
    pub(super) name: String,
    pub(super) joins: String,
}
impl Joined {
    pub(in crate::http) fn new(db: &Connection) -> Api<Self> {
        Self::build(db, true)
    }
    pub(super) fn build(db: &Connection, protected: bool) -> Api<Self> {
        let mut ids = Vec::new();
        let mut joins = String::new();
        let mut fields = Vec::new();
        let mut exists = Vec::new();
        let mut options = Vec::new();
        let mut defaults = Vec::new();

        for (source, s) in SOURCES.into_iter().zip(&INPUTS) {
            if !protected && !PUBLIC.contains(&source) {
                continue;
            }
            let Source {
                table,
                key,
                name,
                fields: columns,
                timestamp,
            } = s;
            if !db.table_exists(None, *table)? {
                continue;
            }

            let table = if *table == "ct_gp" {
                crate::debris::relation(db)?
            } else {
                *table
            };
            let unique_ids = if matches!(source, "discos" | "keeptrack") {
                format!(" GROUP BY {key} HAVING count(*)=1")
            } else {
                String::new()
            };
            ids.push(format!(
                "SELECT {key} AS norad FROM {table} WHERE {key}>0{unique_ids}"
            ));
            // Ambiguous IDs in legacy imports never multiply catalogue rows.
            let unique = match source {
                "discos" | "keeptrack" => format!(
                    " AND {source}.rowid=(SELECT min(x.rowid) FROM {table} x WHERE x.{key}=p.norad HAVING count(*)=1)"
                ),
                _ => String::new(),
            };
            joins.push_str(&format!(
                " LEFT JOIN {table} {source} ON {source}.{key}=p.norad{unique}"
            ));
            exists.push(format!("{source}.{key} IS NOT NULL"));
            let col = format!("{source}.{name}");
            fields.push(format!("{col} AS name__{source}"));
            defaults.push(format!("CASE WHEN trim({col})<>'' THEN {col} END"));
            options.push(format!(
                "CASE WHEN c.source='{source}' AND trim({col})<>'' THEN {col} END"
            ));
            for (field, col) in *columns {
                fields.push(format!("{source}.{col} AS {field}__{source}"))
            }
            if let Some(t) = timestamp {
                fields.push(format!(
                    "unixepoch({source}.{t})*1000 AS received__{source}"
                ))
            }
            if source == "gp" || source == "stgp" {
                fields.push(format!("{source}.epoch AS {source}_epoch"))
            }
            if source == "spacetrack" && db.table_exists(None, "launch_site")? {
                joins.push_str(" LEFT JOIN launch_site l ON l.site_code=spacetrack.site");
                fields.push("l.name AS site_name".into())
            }
        }
        if ids.is_empty() {
            return Err(unavailable());
        }
        // A UNION ALL view on the right of a LEFT JOIN can otherwise be materialized
        // in full for each of the 1,000 individual lookups in an export.
        let detail_joins = joins.replace(
            "JOIN ct_all_gp gp ",
            "JOIN (SELECT * FROM ct_all_gp WHERE norad=?1) gp ",
        );
        let detail = format!(
            "SELECT {} FROM (SELECT ?1 AS norad) p{detail_joins} WHERE {}",
            fields.join(","),
            exists.join(" OR ")
        );
        if db.table_exists(None, "catalogue_choice")? {
            joins
                .push_str(" LEFT JOIN catalogue_choice c ON c.norad_id=p.norad AND c.field='name'");
        } else {
            options.clear()
        }
        options.extend(defaults);
        options.push("''".into());
        let name = format!("coalesce({})", options.join(","));
        let index = format!("({}) p", ids.join(" UNION "));
        Ok(Self {
            detail,
            index,
            name,
            joins,
        })
    }
    pub(in crate::http) fn population(&self, db: &Connection) -> Api<String> {
        let expr = |table: &str, value: &str| -> Api<String> {
            Ok(if db.table_exists(None, table)? {
                value.to_string()
            } else {
                "NULL".into()
            })
        };
        let ct = |v: &str| expr("ct_satcat", v);
        let st = |v: &str| expr("space_track_satcat", v);
        let class = ct("satcat.kind")?;
        let st_class = st("spacetrack.object_type")?;
        let discos_class = expr("discos_objects", "discos.object_class")?;
        let purpose = expr("keeptrack_object", "keeptrack.purpose")?;
        let owner = format!(
            "coalesce({},{},{})",
            ct("satcat.owner")?,
            st("spacetrack.country")?,
            expr("keeptrack_object", "keeptrack.country")?
        );
        let launch = format!(
            "coalesce({},{},{})",
            ct("satcat.launch")?,
            st("spacetrack.launch")?,
            expr("keeptrack_object", "keeptrack.launch_date")?
        );
        let height = |a: &str, b: &str| -> Api<String> {
            Ok(format!(
                "CASE WHEN {} IS NOT NULL THEN {} ELSE {} END",
                ct("satcat.norad")?,
                ct(a)?,
                st(b)?
            ))
        };
        let perigee = height("satcat.perigee", "spacetrack.perigee_km")?;
        let apogee = height("satcat.apogee", "spacetrack.apogee_km")?;
        let center = height(
            "satcat.center",
            "CASE WHEN spacetrack.norad_id IS NOT NULL THEN 'EA' END",
        )?;
        let kind = ct("satcat.orbit_type")?;
        let decay = format!(
            "coalesce(nullif({},''),{})",
            ct("satcat.decay")?,
            st("spacetrack.decay")?
        );
        let mass = expr("discos_objects", "discos.mass")?;
        let Self {
            index, joins, name, ..
        } = self;
        Ok(format!(
            "SELECT p.norad,{name},{class},{owner},{launch},{perigee},{apogee},{center},{kind},{decay},{mass},{st_class},{discos_class},{purpose} FROM {index}{joins} WHERE ?1='' OR instr(upper({name}),upper(?1))>0 OR CAST(p.norad AS TEXT)=?1 ORDER BY p.norad"
        ))
    }
}
