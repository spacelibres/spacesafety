pub(crate) const FIELDS: [&str; 26] = [
    "name",
    "cospar_id",
    "object_class",
    "country",
    "launch_site",
    "launch_date",
    "decay_date",
    "inclination_deg",
    "period_min",
    "apogee_km",
    "perigee_km",
    "rcs_size",
    "mass_kg",
    "hard_body_radius_m",
    "cross_section_avg_m2",
    "cross_section_max_m2",
    "cross_section_min_m2",
    "span_m",
    "diameter_m",
    "ballistic_coefficient",
    "shape",
    "manufacturer",
    "bus",
    "orbit_type",
    "dry_mass_kg",
    "length_m",
];
pub(crate) const WIDE: [&str; 5] = ["spacetrack", "spacebook", "discos", "keeptrack", "sbsup"];
pub(crate) fn preference(field: &str) -> &'static [&'static str] {
    match field {
        "cospar_id" | "object_class" => &["spacetrack", "discos", "spacebook"],
        "mass_kg" => &["discos", "spacebook", "keeptrack"],
        "diameter_m" => &["keeptrack", "spacebook", "discos"],
        "shape" => &["discos", "keeptrack"],
        "cross_section_max_m2" | "cross_section_min_m2" => &["discos"],
        "hard_body_radius_m"
        | "ballistic_coefficient"
        | "manufacturer"
        | "bus"
        | "orbit_type"
        | "dry_mass_kg"
        | "length_m" => &["spacebook"],
        "cross_section_avg_m2" | "span_m" => &["spacebook", "discos"],
        _ => &WIDE,
    }
}
