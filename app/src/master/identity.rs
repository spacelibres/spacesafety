use super::{inputs::*, *};
use rusqlite::types::Value as Cell;
use spacesafety::catalogue::MasterClass;
pub(super) struct Identity {
    pub values: BTreeMap<&'static str, Cell>,
    pub origin: BTreeMap<&'static str, &'static str>,
    pub class: MasterClass,
}
impl Identity {
    pub fn new(v: &View, has_elements: bool) -> Result<Self> {
        let mut out = Self {
            values: BTreeMap::new(),
            origin: BTreeMap::new(),
            class: MasterClass::Unknown,
        };
        let mut sources = v.sources.clone();
        if has_elements {
            sources.push("elements")
        }
        out.values.insert("norad_id", Cell::Integer(v.id));
        out.values
            .insert("source_count", Cell::Integer(sources.len() as i64));
        out.values.insert("sources", Cell::Text(sources.join(",")));
        for (field, source, claim) in [
            ("name", SAT, "name"),
            ("name", ESA, "name"),
            ("name", CT, "name"),
            ("name", ST, "name"),
            ("name", "celestrak-gp", "name"),
            ("name", "space-track-gp", "name"),
            ("cospar_id", ESA, "cospar_id"),
            ("cospar_id", ST, "cospar_id"),
            ("cospar_id", CT, "cospar_id"),
            ("satcat_type", SAT, "object_class"),
            ("satcat_type", CT, "object_class"),
            ("owner", SAT, "owner"),
            ("owner", ST, "country"),
            ("owner", CT, "owner"),
            ("launch_date", SAT, "launch_date"),
            ("launch_date", ST, "launch_date"),
            ("launch_date", CT, "launch_date"),
            ("launch_date", ESA, "first_epoch"),
            ("decay_date", SAT, "decay_date"),
            ("decay_date", ST, "decay_date"),
            ("decay_date", CT, "decay_date"),
            ("country", ST, "country"),
            ("launch_site", SAT, "launch_site"),
            ("launch_site", ST, "launch_site"),
            ("launch_site", CT, "launch_site"),
            ("shape", ESA, "shape"),
            ("shape", LAUNCH, "shape"),
            ("status", SAT, "status"),
            ("status", CT, "status"),
            ("covariance_start", SAT, "covariance_start"),
            ("covariance_stop", SAT, "covariance_stop"),
            ("manufacturer", LAUNCH, "manufacturer"),
            ("bus", LAUNCH, "bus"),
            ("orbit_type", LAUNCH, "orbit_type"),
            ("motor", LAUNCH, "motor"),
        ] {
            if !out.values.contains_key(field)
                && let Some(text) = v.text(source, claim)
            {
                out.set(field, source, Cell::Text(text.into()));
            }
        }
        out.values
            .entry("name")
            .or_insert_with(|| Cell::Text(format!("NORAD-{}", v.id)));
        if let (Some(a), Some(b)) = (v.text(SAT, "name"), v.text(ESA, "name"))
            && a.to_uppercase() != b.to_uppercase()
        {
            out.set("alias_names", ESA, Cell::Text(b.into()));
        }
        for source in [ESA, SAT, ST, CT] {
            if let Some(raw) = v.text(source, "object_class") {
                let class = MasterClass::parse(raw);
                if class != MasterClass::Unknown {
                    out.class = class;
                    out.origin.insert("object_class", source);
                    break;
                }
            }
        }
        out.values
            .insert("object_class", Cell::Text(out.class.label().into()));
        // Compatibility estimate only. It is not an operational status claim.
        out.values.insert(
            "maneuverable",
            Cell::Integer(i64::from(out.class == MasterClass::Payload)),
        );
        if let Some(current) = v.text(ST, "current")
            && (current.eq_ignore_ascii_case("y") || current.eq_ignore_ascii_case("n"))
        {
            out.set(
                "current",
                ST,
                Cell::Integer(i64::from(current.eq_ignore_ascii_case("y"))),
            );
        }
        for field in [
            "catalog_period_min",
            "inclination_deg",
            "catalog_apogee_km",
            "catalog_perigee_km",
            "rcs_size",
        ] {
            for source in [ST, SAT, CT] {
                if let Some(x) = v.get(source, field) {
                    let key = if field == "inclination_deg" {
                        "catalog_inclination_deg"
                    } else {
                        field
                    };
                    out.set(key, source, x.clone());
                    break;
                }
            }
        }
        for field in [
            "mass_kg",
            "cross_section_avg_m2",
            "cross_section_max_m2",
            "cross_section_min_m2",
            "hard_body_radius_m",
            "span_m",
            "diameter_m",
            "dry_mass_kg",
            "length_m",
            "ballistic_coefficient",
            "shape_number",
        ] {
            for source in [ESA, PHYS, LAUNCH] {
                if let Some(n) = v.number(source, field).filter(|n| {
                    if field == "cross_section_min_m2" {
                        spacesafety::catalogue::fusion::valid_min_cross_section_m2(*n)
                    } else {
                        *n > 0.
                    }
                }) {
                    out.set(field, source, Cell::Real(n));
                    break;
                }
            }
        }
        out.values.insert(
            "value_sources",
            Cell::Text(serde_json::to_string(&out.origin)?),
        );
        Ok(out)
    }
    fn set(&mut self, field: &'static str, source: &'static str, value: Cell) {
        self.values.insert(field, value);
        self.origin.insert(field, source);
    }
}

pub(super) const COLUMNS: &str = "norad_id,name,alias_names,cospar_id,object_class,satcat_type,owner,launch_date,decay_date,mass_kg,cross_section_avg_m2,cross_section_max_m2,cross_section_min_m2,shape,status,country,launch_site,catalog_period_min,catalog_inclination_deg,catalog_apogee_km,catalog_perigee_km,rcs_size,current,maneuverable,sources,source_count,covariance_start,covariance_stop,hard_body_radius_m,span_m,diameter_m,dry_mass_kg,length_m,ballistic_coefficient,shape_number,manufacturer,bus,orbit_type,motor,value_sources";
