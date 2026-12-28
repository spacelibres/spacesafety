//! Catalogue semantics. The projection describes this specific feed, not every
//! other encoding with the same semantic key. No trajectory contents are stored.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogueField {
    pub feed: &'static str,
    pub path: &'static str,
    pub key: &'static str,
    pub projection: Option<(&'static str, &'static str)>,
}
impl CatalogueField {
    /// Same registered Spacebook detail in the other encoding. This describes
    /// schema correspondence only, never the presence or freshness of a capture.
    /// NORAD is stored on all three tables but belongs to the parent detail.
    pub fn detail_equivalent(&self) -> Option<&'static CatalogueField> {
        let target = match self.feed {
            "spacebook-satcat-details-csv" => "spacebook-satcat-details",
            "spacebook-satcat-details" => "spacebook-satcat-details-csv",
            _ => return None,
        };
        let mut matches = CATALOGUE_FIELDS.iter().filter(|f| {
            f.feed == target
                && f.key == self.key
                && (self.key != "norad_id" || f.projection.is_none_or(|(t, _)| t == "sb_details"))
        });
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }

    /// Local column usable for reconciliation, including shared encodings.
    pub fn audit_projection(&self) -> Option<(&'static str, &'static str)> {
        self.projection
            .or_else(|| self.detail_equivalent()?.projection)
    }

    pub fn provider(&self) -> &'static str {
        if self.feed.starts_with("spacebook-") {
            "spacebook"
        } else if self.feed.starts_with("keeptrack-") {
            "keeptrack"
        } else if self.feed.starts_with("discos-") {
            "discos"
        } else if self.feed.starts_with("space-track-") {
            "space-track"
        } else {
            "unknown"
        }
    }
    /// Only explicit physical units are reported. Codes and uncertain scales have none.
    pub fn unit(&self) -> Option<&'static str> {
        match self.key.rsplit('_').next()? {
            "kg" => Some("kg"),
            "m" => Some("m"),
            "m2" => Some("m²"),
            "km" => Some("km"),
            "min" => Some("min"),
            "deg" => Some("°"),
            _ => None,
        }
    }
}
macro_rules! field {
    ($feed:literal,$raw:literal,$key:literal) => {
        CatalogueField {
            feed: $feed,
            path: $raw,
            key: $key,
            projection: None,
        }
    };
    ($feed:literal,$raw:literal,$key:literal,$table:literal,$col:literal) => {
        CatalogueField {
            projection: Some(($table, $col)),
            ..field!($feed, $raw, $key)
        }
    };
}
#[rustfmt::skip]
pub const CATALOGUE_FIELDS:&[CatalogueField]=&[
    field!("space-track-satcat", "OBJECT_NAME", "space_track_object_name", "space_track_satcat", "object_name"),
    field!("space-track-satcat", "OBJECT_ID", "space_track_object_id", "space_track_satcat", "object_id"),
    field!("space-track-satcat", "OBJECT_NUMBER", "space_track_object_number", "space_track_satcat", "object_number"),
    field!("keeptrack-catalogue", "Mass", "keeptrack_mass_raw", "keeptrack_object", "mass_raw"),
    field!("keeptrack-catalogue", "adcs", "keeptrack_adcs", "keeptrack_object", "adcs"),
    field!("keeptrack-catalogue", "equipment", "keeptrack_equipment", "keeptrack_object", "equipment"),
    field!("keeptrack-catalogue", "launchPad", "keeptrack_launch_pad", "keeptrack_object", "launch_pad"),
    field!("keeptrack-catalogue", "mission", "keeptrack_mission", "keeptrack_object", "mission"),
    field!("keeptrack-catalogue", "payload", "keeptrack_payload", "keeptrack_object", "payload"),
    field!("keeptrack-catalogue", "stableDate", "keeptrack_stable_date", "keeptrack_object", "stable_date"),
    field!("keeptrack-catalogue", "status", "keeptrack_status", "keeptrack_object", "status"),
    field!("keeptrack-catalogue", "transmitterFrequencies", "keeptrack_transmitter_frequencies", "keeptrack_object", "transmitter_frequencies"),
    field!("keeptrack-catalogue", "vmag", "keeptrack_vmag", "keeptrack_object", "vmag"),
    field!("space-track-satcat", "NORAD_CAT_ID", "norad_id", "space_track_satcat", "norad_id"),
    field!("space-track-satcat", "INTLDES", "cospar_id", "space_track_satcat", "intl_des"),
    field!("space-track-satcat", "OBJECT_TYPE", "object_type", "space_track_satcat", "object_type"),
    field!("space-track-satcat", "SATNAME", "name", "space_track_satcat", "sat_name"),
    field!("space-track-satcat", "COUNTRY", "country", "space_track_satcat", "country"),
    field!("space-track-satcat", "LAUNCH", "launch_date", "space_track_satcat", "launch"),
    field!("space-track-satcat", "SITE", "launch_site", "space_track_satcat", "site"),
    field!("space-track-satcat", "DECAY", "decay_date", "space_track_satcat", "decay"),
    field!("space-track-satcat", "PERIOD", "period_min", "space_track_satcat", "period_min"),
    field!("space-track-satcat", "INCLINATION", "inclination_deg", "space_track_satcat", "inclination_deg"),
    field!("space-track-satcat", "APOGEE", "apogee_km", "space_track_satcat", "apogee_km"),
    field!("space-track-satcat", "PERIGEE", "perigee_km", "space_track_satcat", "perigee_km"),
    field!("space-track-satcat", "RCSVALUE", "spacetrack_rcs_value", "space_track_satcat", "rcs_value"),
    field!("space-track-satcat", "RCS_SIZE", "rcs_size", "space_track_satcat", "rcs_size"),
    field!("space-track-satcat", "CURRENT", "spacetrack_current", "space_track_satcat", "current"),
    field!("space-track-satcat", "COMMENT", "spacetrack_comment", "space_track_satcat", "comment"),
    field!("space-track-satcat", "COMMENTCODE", "spacetrack_comment_code", "space_track_satcat", "comment_code"),
    field!("space-track-satcat", "FILE", "spacetrack_file", "space_track_satcat", "file_ref"),
    field!("space-track-satcat", "LAUNCH_YEAR", "launch_year", "space_track_satcat", "launch_year"),
    field!("space-track-satcat", "LAUNCH_NUM", "launch_num", "space_track_satcat", "launch_num"),
    field!("space-track-satcat", "LAUNCH_PIECE", "launch_piece", "space_track_satcat", "launch_piece"),
    field!("discos-objects", "id", "discos_id", "discos_objects", "discos_id"),
    field!("discos-objects", "attributes.active", "discos_active", "discos_objects", "active"),
    field!("discos-objects", "attributes.cataloguedFragments", "discos_catalogued_fragments", "discos_objects", "catalogued_fragments"),
    field!("discos-objects", "attributes.onOrbitCataloguedFragments", "discos_on_orbit_catalogued_fragments", "discos_objects", "on_orbit_catalogued_fragments"),
    field!("discos-objects", "attributes.vimpelId", "discos_vimpel_id", "discos_objects", "vimpel_id"),
    field!("discos-objects", "attributes.satno", "norad_id", "discos_objects", "norad_id"),
    field!("discos-objects", "attributes.cosparId", "cospar_id", "discos_objects", "cospar_id"),
    field!("discos-objects", "attributes.name", "name", "discos_objects", "name"),
    field!("discos-objects", "attributes.objectClass", "object_class", "discos_objects", "object_class"),
    field!("discos-objects", "attributes.mission", "mission", "discos_objects", "mission"),
    field!("discos-objects", "attributes.mass", "mass_kg", "discos_objects", "mass"),
    field!("discos-objects", "attributes.shape", "shape", "discos_objects", "shape"),
    field!("discos-objects", "attributes.width", "width_m", "discos_objects", "width"),
    field!("discos-objects", "attributes.height", "height_m", "discos_objects", "height"),
    field!("discos-objects", "attributes.depth", "depth_m", "discos_objects", "depth"),
    field!("discos-objects", "attributes.diameter", "diameter_m", "discos_objects", "diameter"),
    field!("discos-objects", "attributes.span", "span_m", "discos_objects", "span"),
    field!("discos-objects", "attributes.xSectMax", "cross_section_max_m2", "discos_objects", "x_sect_max"),
    field!("discos-objects", "attributes.xSectMin", "cross_section_min_m2", "discos_objects", "x_sect_min"),
    field!("discos-objects", "attributes.xSectAvg", "cross_section_avg_m2", "discos_objects", "x_sect_avg"),
    field!("discos-objects", "attributes.firstEpoch", "first_epoch", "discos_objects", "first_epoch"),
    field!("discos-objects", "attributes.predDecayDate", "predicted_decay_date", "discos_objects", "pred_decay_date"),
    field!("keeptrack-catalogue", "tle1", "norad_id", "keeptrack_object", "norad_id"),
    field!("keeptrack-catalogue", "tle1", "cospar_id", "keeptrack_object", "cospar_id"),
    field!("keeptrack-catalogue", "name", "name", "keeptrack_object", "name"),
    field!("keeptrack-catalogue", "altName", "alt_name", "keeptrack_object", "alt_name"),
    field!("keeptrack-catalogue", "type", "keeptrack_type", "keeptrack_object", "kt_type"),
    field!("keeptrack-catalogue", "launchDate", "launch_date", "keeptrack_object", "launch_date"),
    field!("keeptrack-catalogue", "country", "country", "keeptrack_object", "country"),
    field!("keeptrack-catalogue", "owner", "keeptrack_owner", "keeptrack_object", "owner"),
    field!("keeptrack-catalogue", "launchSite", "launch_site", "keeptrack_object", "launch_site"),
    field!("keeptrack-catalogue", "launchVehicle", "launch_vehicle", "keeptrack_object", "launch_vehicle"),
    field!("keeptrack-catalogue", "manufacturer", "manufacturer", "keeptrack_object", "manufacturer"),
    field!("keeptrack-catalogue", "bus", "bus", "keeptrack_object", "bus"),
    field!("keeptrack-catalogue", "configuration", "configuration", "keeptrack_object", "configuration"),
    field!("keeptrack-catalogue", "shape", "shape", "keeptrack_object", "shape"),
    field!("keeptrack-catalogue", "launchMass", "launch_mass_kg", "keeptrack_object", "launch_mass_kg"),
    field!("keeptrack-catalogue", "dryMass", "dry_mass_kg", "keeptrack_object", "dry_mass_kg"),
    field!("keeptrack-catalogue", "length", "length_m", "keeptrack_object", "length_m"),
    field!("keeptrack-catalogue", "diameter", "diameter_m", "keeptrack_object", "diameter_m"),
    field!("keeptrack-catalogue", "span", "span_m", "keeptrack_object", "span_m"),
    field!("keeptrack-catalogue", "motor", "motor", "keeptrack_object", "motor"),
    field!("keeptrack-catalogue", "rcs", "rcs_m2", "keeptrack_object", "rcs_m2"),
    field!("keeptrack-catalogue", "purpose", "purpose", "keeptrack_object", "purpose"),
    field!("keeptrack-catalogue", "source", "keeptrack_source", "keeptrack_object", "source"),
    field!("keeptrack-catalogue", "sources", "source_urls", "keeptrack_object", "source_urls"),
    field!("spacebook-satcat", "noradId", "norad_id", "sb_catalogue", "norad"),
    field!("spacebook-satcat", "intlId", "cospar_id", "sb_catalogue", "intl"),
    field!("spacebook-satcat", "decayDate", "decay_date", "sb_catalogue", "decay"),
    field!("spacebook-satcat-supplemental", "id", "spacebook_id", "sb_status", "spacebook_id"),
    field!("spacebook-satcat-supplemental", "status", "spacebook_status", "sb_status", "spacebook_status"),
    field!("spacebook-satcat-supplemental", "objectType", "object_type", "sb_status", "object_type"),
    field!("spacebook-satcat-supplemental", "opsStatusCode", "ops_status_code", "sb_status", "ops_status_code"),
    field!("spacebook-satcat-supplemental", "hasCovariancePlotly", "has_covariance_plot", "sb_status", "has_covariance_plot"),
    field!("spacebook-satcat-supplemental", "hasSpCovariancePlotly", "has_sp_covariance_plot", "sb_status", "has_sp_covariance_plot"),
    field!("spacebook-satcat-supplemental", "covarianceStartTime", "covariance_start", "sb_status", "covariance_start"),
    field!("spacebook-satcat-supplemental", "covarianceStopTime", "covariance_stop", "sb_status", "covariance_stop"),
    field!("spacebook-satcat-supplemental", "referenceEphemerisStartTime", "reference_ephemeris_start", "sb_status", "reference_ephemeris_start"),
    field!("spacebook-satcat-supplemental", "referenceEphemerisStopTime", "reference_ephemeris_stop", "sb_status", "reference_ephemeris_stop"),
    field!("spacebook-satcat-details", "noradId", "norad_id", "sb_details", "norad_id"),
    field!("spacebook-satcat-details", "id", "spacebook_id", "sb_details", "spacebook_id"),
    field!("spacebook-satcat-details", "name", "name", "sb_details", "name"),
    field!("spacebook-satcat-details", "intlId", "cospar_id", "sb_details", "cospar_id"),
    field!("spacebook-satcat-details", "noradId", "norad_id", "object_physics", "norad_id"),
    field!("spacebook-satcat-details", "discosMsg.comspocDerivedMessage.adoptedMass", "adopted_mass_kg", "object_physics", "adopted_mass_kg"),
    field!("spacebook-satcat-details", "discosMsg.comspocDerivedMessage.adoptedSpan", "adopted_span_m", "object_physics", "adopted_span_m"),
    field!("spacebook-satcat-details", "discosMsg.comspocDerivedMessage.adoptedDiameter", "adopted_diameter_m", "object_physics", "adopted_diameter_m"),
    field!("spacebook-satcat-details", "discosMsg.comspocDerivedMessage.ballisticCoefficient", "ballistic_coefficient", "object_physics", "ballistic_coefficient"),
    field!("spacebook-satcat-details", "discosMsg.comspocDerivedMessage.hbrMeanMeters", "hbr_mean_m", "object_physics", "hbr_mean_m"),
    field!("spacebook-satcat-details", "discosMsg.comspocDerivedMessage.hbrMedianMeters", "hbr_median_m", "object_physics", "hbr_median_m"),
    field!("spacebook-satcat-details", "discosMsg.comspocDerivedMessage.hbrLoMeters", "hbr_lo_m", "object_physics", "hbr_lo_m"),
    field!("spacebook-satcat-details", "discosMsg.comspocDerivedMessage.hbrHiMeters", "hbr_hi_m", "object_physics", "hbr_hi_m"),
    field!("spacebook-satcat-details", "discosMsg.comspocDerivedMessage.hbrEncap", "hbr_encap_m", "object_physics", "hbr_encap_m"),
    field!("spacebook-satcat-details", "discosMsg.comspocDerivedMessage.crossSectionMedian", "cross_section_median_m2", "object_physics", "cross_section_median_m2"),
    field!("spacebook-satcat-details", "discosMsg.comspocDerivedMessage.solarRadiationPressure", "solar_radiation_pressure", "object_physics", "solar_radiation_pressure"),
    field!("spacebook-satcat-details", "discosMsg.comspocDerivedMessage.shapeNumber", "shape_number", "object_physics", "shape_number"),
    field!("spacebook-satcat-details", "noradId", "norad_id", "object_launch_info", "norad_id"),
    field!("spacebook-satcat-details", "jMcDowellMsg.jcat", "jcat", "object_launch_info", "jcat"),
    field!("spacebook-satcat-details", "jMcDowellMsg.launchTag", "launch_tag", "object_launch_info", "launch_tag"),
    field!("spacebook-satcat-details", "jMcDowellMsg.piece", "gcat_piece", "object_launch_info", "piece"),
    field!("spacebook-satcat-details", "jMcDowellMsg.type", "gcat_type", "object_launch_info", "object_type"),
    field!("spacebook-satcat-details", "jMcDowellMsg.payloadName", "payload_name", "object_launch_info", "payload_name"),
    field!("spacebook-satcat-details", "jMcDowellMsg.launchDate", "gcat_launch_date", "object_launch_info", "launch_date"),
    field!("spacebook-satcat-details", "jMcDowellMsg.separationDate", "separation_date", "object_launch_info", "separation_date"),
    field!("spacebook-satcat-details", "jMcDowellMsg.decayDate", "gcat_decay_date", "object_launch_info", "decay_date"),
    field!("spacebook-satcat-details", "jMcDowellMsg.owner", "gcat_owner", "object_launch_info", "owner"),
    field!("spacebook-satcat-details", "jMcDowellMsg.state", "state", "object_launch_info", "state"),
    field!("spacebook-satcat-details", "jMcDowellMsg.manufacturer", "manufacturer", "object_launch_info", "manufacturer"),
    field!("spacebook-satcat-details", "jMcDowellMsg.bus", "bus", "object_launch_info", "bus"),
    field!("spacebook-satcat-details", "jMcDowellMsg.mass", "gcat_mass_kg", "object_launch_info", "mass_kg"),
    field!("spacebook-satcat-details", "jMcDowellMsg.dryMass", "dry_mass_kg", "object_launch_info", "dry_mass_kg"),
    field!("spacebook-satcat-details", "jMcDowellMsg.length", "length_m", "object_launch_info", "length_m"),
    field!("spacebook-satcat-details", "jMcDowellMsg.diameter", "diameter_m", "object_launch_info", "diameter_m"),
    field!("spacebook-satcat-details", "jMcDowellMsg.span", "span_m", "object_launch_info", "span_m"),
    field!("spacebook-satcat-details", "jMcDowellMsg.shape", "shape", "object_launch_info", "shape"),
    field!("spacebook-satcat-details", "jMcDowellMsg.perigee", "gcat_perigee_km", "object_launch_info", "perigee_km"),
    field!("spacebook-satcat-details", "jMcDowellMsg.apogee", "gcat_apogee_km", "object_launch_info", "apogee_km"),
    field!("spacebook-satcat-details", "jMcDowellMsg.inclination", "gcat_inclination_deg", "object_launch_info", "inclination_deg"),
    field!("spacebook-satcat-details", "jMcDowellMsg.orbitType", "gcat_orbit_type", "object_launch_info", "orbit_type"),
    field!("spacebook-satcat-details", "jMcDowellMsg.motor", "motor", "object_launch_info", "motor"),
    field!("spacebook-satcat-details", "jMcDowellMsg.altNames", "alt_names", "object_launch_info", "alt_names"),
    field!("spacebook-satcat-details", "jMcDowellMsg.id", "gcat_id", "sb_details", "gcat_id"),
    field!("spacebook-satcat-details", "jMcDowellMsg.satcat", "gcat_satcat", "sb_details", "gcat_satcat"),
    field!("spacebook-satcat-details", "jMcDowellMsg.name", "gcat_name", "sb_details", "gcat_name"),
    field!("spacebook-satcat-details", "jMcDowellMsg.parent", "gcat_parent", "sb_details", "gcat_parent"),
    field!("spacebook-satcat-details", "jMcDowellMsg.primary", "gcat_primary", "sb_details", "gcat_primary"),
    field!("spacebook-satcat-details", "jMcDowellMsg.status", "gcat_status", "sb_details", "gcat_status"),
    field!("spacebook-satcat-details", "jMcDowellMsg.dest", "gcat_dest", "sb_details", "gcat_dest"),
    field!("spacebook-satcat-details", "jMcDowellMsg.massFlag", "gcat_mass_flag", "sb_details", "gcat_mass_flag"),
    field!("spacebook-satcat-details", "jMcDowellMsg.dryFlag", "gcat_dry_flag", "sb_details", "gcat_dry_flag"),
    field!("spacebook-satcat-details", "jMcDowellMsg.totalMass", "total_mass_kg", "sb_details", "total_mass_kg"),
    field!("spacebook-satcat-details", "jMcDowellMsg.totalMassFlag", "gcat_total_mass_flag", "sb_details", "gcat_total_mass_flag"),
    field!("spacebook-satcat-details", "jMcDowellMsg.lengthFlag", "gcat_length_flag", "sb_details", "gcat_length_flag"),
    field!("spacebook-satcat-details", "jMcDowellMsg.diameterFlag", "gcat_diameter_flag", "sb_details", "gcat_diameter_flag"),
    field!("spacebook-satcat-details", "jMcDowellMsg.spanFlag", "gcat_span_flag", "sb_details", "gcat_span_flag"),
    field!("spacebook-satcat-details", "jMcDowellMsg.epochDate", "gcat_epoch", "sb_details", "gcat_epoch"),
    field!("spacebook-satcat-details", "jMcDowellMsg.perigeeFlag", "gcat_perigee_flag", "sb_details", "gcat_perigee_flag"),
    field!("spacebook-satcat-details", "jMcDowellMsg.apogeeFlag", "gcat_apogee_flag", "sb_details", "gcat_apogee_flag"),
    field!("spacebook-satcat-details", "jMcDowellMsg.inclinationFlag", "gcat_inclination_flag", "sb_details", "gcat_inclination_flag"),
    field!("spacebook-satcat-details", "jMcDowellMsg.orbitQuality", "gcat_orbit_quality", "sb_details", "gcat_orbit_quality"),
    field!("spacebook-legacy", "norad_id", "norad_id", "satcat", "norad_id"),
    field!("spacebook-legacy", "entity_id", "spacebook_id", "satcat", "entity_id"),
    field!("spacebook-legacy", "status", "spacebook_status", "satcat", "status"),
    field!("spacebook-legacy", "covariance_start", "covariance_start", "satcat", "covariance_start"),
    field!("spacebook-legacy", "covariance_stop", "covariance_stop", "satcat", "covariance_stop"),
    field!("spacebook-legacy", "intl_id", "cospar_id", "satcat", "intl_id"),
    field!("spacebook-legacy", "name", "name", "satcat", "name"),
    field!("spacebook-legacy", "object_type", "object_type", "satcat", "object_type"),
    field!("spacebook-legacy", "owner", "owner", "satcat", "owner"),
    field!("spacebook-legacy", "launch_site", "launch_site", "satcat", "launch_site"),
    field!("spacebook-legacy", "launch_date", "launch_date", "satcat", "launch_date"),
    field!("spacebook-legacy", "decay_date", "decay_date", "satcat", "decay_date"),
    field!("spacebook-legacy", "period", "period_min", "satcat", "period"),
    field!("spacebook-legacy", "inclination", "inclination_deg", "satcat", "inclination"),
    field!("spacebook-legacy", "apogee", "apogee_km", "satcat", "apogee"),
    field!("spacebook-legacy", "perigee", "perigee_km", "satcat", "perigee"),
    field!("spacebook-legacy", "rcs_size", "rcs_size", "satcat", "rcs_size"),
    field!("spacebook-legacy", "ops_status_code", "ops_status_code", "satcat", "ops_status_code"),
    field!("spacebook-legacy", "reference_ephemeris_start", "reference_ephemeris_start", "satcat", "reference_ephemeris_start"),
    field!("spacebook-legacy", "reference_ephemeris_stop", "reference_ephemeris_stop", "satcat", "reference_ephemeris_stop"),
    field!("keeptrack-catalogue", "tle1", "tle_epoch", "keeptrack_object", "tle_epoch"),
    field!("spacebook-satcat-csv", "OBJECT_NAME", "name", "sb_reference", "name"),
    field!("spacebook-satcat-csv", "OBJECT_ID", "cospar_id", "sb_reference", "cospar_id"),
    field!("spacebook-satcat-csv", "NORAD_CAT_ID", "norad_id", "sb_reference", "norad_id"),
    field!("spacebook-satcat-csv", "OBJECT_TYPE", "object_type", "sb_reference", "object_type"),
    field!("spacebook-satcat-csv", "OPS_STATUS_CODE", "ops_status_code", "sb_reference", "ops_status_code"),
    field!("spacebook-satcat-csv", "OWNER", "owner", "sb_reference", "owner"),
    field!("spacebook-satcat-csv", "LAUNCH_DATE", "launch_date", "sb_reference", "launch_date"),
    field!("spacebook-satcat-csv", "LAUNCH_SITE", "launch_site", "sb_reference", "launch_site"),
    field!("spacebook-satcat-csv", "DECAY_DATE", "decay_date", "sb_reference", "decay_date"),
    field!("spacebook-satcat-csv", "PERIOD", "period_min", "sb_reference", "period_min"),
    field!("spacebook-satcat-csv", "INCLINATION", "inclination_deg", "sb_reference", "inclination_deg"),
    field!("spacebook-satcat-csv", "APOGEE", "apogee_km", "sb_reference", "apogee_km"),
    field!("spacebook-satcat-csv", "PERIGEE", "perigee_km", "sb_reference", "perigee_km"),
    field!("spacebook-satcat-csv", "ORBIT_CENTER", "orbit_center", "sb_reference", "orbit_center"),
    field!("spacebook-satcat-csv", "ORBIT_TYPE", "orbit_type", "sb_reference", "orbit_type"),
    field!("spacebook-satcat-csv", "COMSPOC_ID", "comspoc_id", "sb_reference", "comspoc_id"),
    field!("spacebook-satcat-csv", "RCS_SIZE", "rcs_size", "sb_reference", "rcs_size"),
    field!("spacebook-satcat-details-csv", "Spacebook Id", "spacebook_id"),
    field!("spacebook-satcat-details-csv", "Space-Track Name", "name"),
    field!("spacebook-satcat-details-csv", "NORAD Id", "norad_id"),
    field!("spacebook-satcat-details-csv", "Intl Desig", "cospar_id"),
    field!("spacebook-satcat-details-csv", "GCAT Id", "jcat"),
    field!("spacebook-satcat-details-csv", "COMSPOC Cross Section Median (m^2)", "cross_section_median_m2"),
    field!("spacebook-satcat-details-csv", "COMSPOC Adopted Diameter (m)", "adopted_diameter_m"),
    field!("spacebook-satcat-details-csv", "COMSPOC Adopted Mass (kg)", "adopted_mass_kg"),
    field!("spacebook-satcat-details-csv", "COMSPOC Adopted Span (m)", "adopted_span_m"),
    field!("spacebook-satcat-details-csv", "COMSPOC HBR Low (m)", "hbr_lo_m"),
    field!("spacebook-satcat-details-csv", "COMSPOC HBR Median (m)", "hbr_median_m"),
    field!("spacebook-satcat-details-csv", "COMSPOC HBR Mean (m)", "hbr_mean_m"),
    field!("spacebook-satcat-details-csv", "COMSPOC HBR Max (m)", "hbr_hi_m"),
    field!("spacebook-satcat-details-csv", "COMSPOC HBR Encapsulating Sphere (m)", "hbr_encap_m"),
    field!("spacebook-satcat-details-csv", "COMSPOC Ballistic Coefficient", "ballistic_coefficient"),
    field!("spacebook-satcat-details-csv", "COMSPOC Solar Radiation Pressure", "solar_radiation_pressure"),
    field!("spacebook-satcat-details-csv", "GCAT Launch_Tag", "launch_tag"),
    field!("spacebook-satcat-details-csv", "GCAT Piece", "gcat_piece"),
    field!("spacebook-satcat-details-csv", "GCAT Type", "gcat_type"),
    field!("spacebook-satcat-details-csv", "GCAT Name", "gcat_name"),
    field!("spacebook-satcat-details-csv", "GCAT PayloadName", "payload_name"),
    field!("spacebook-satcat-details-csv", "GCAT LaunchDate", "gcat_launch_date"),
    field!("spacebook-satcat-details-csv", "GCAT Parent", "gcat_parent"),
    field!("spacebook-satcat-details-csv", "GCAT SeparationDate", "separation_date"),
    field!("spacebook-satcat-details-csv", "GCAT Primary", "gcat_primary"),
    field!("spacebook-satcat-details-csv", "GCAT DecayDate", "gcat_decay_date"),
    field!("spacebook-satcat-details-csv", "GCAT Status", "gcat_status"),
    field!("spacebook-satcat-details-csv", "GCAT Dest", "gcat_dest"),
    field!("spacebook-satcat-details-csv", "GCAT Owner", "gcat_owner"),
    field!("spacebook-satcat-details-csv", "GCAT State", "state"),
    field!("spacebook-satcat-details-csv", "GCAT Manufacturer", "manufacturer"),
    field!("spacebook-satcat-details-csv", "GCAT Bus", "bus"),
    field!("spacebook-satcat-details-csv", "GCAT Motor", "motor"),
    field!("spacebook-satcat-details-csv", "GCAT Mass (kg)", "gcat_mass_kg"),
    field!("spacebook-satcat-details-csv", "GCAT MassFlag", "gcat_mass_flag"),
    field!("spacebook-satcat-details-csv", "GCAT DryMass (kg)", "dry_mass_kg"),
    field!("spacebook-satcat-details-csv", "GCAT DryFlag", "gcat_dry_flag"),
    field!("spacebook-satcat-details-csv", "GCAT TotalMass (kg)", "total_mass_kg"),
    field!("spacebook-satcat-details-csv", "GCAT TotalMassFlag", "gcat_total_mass_flag"),
    field!("spacebook-satcat-details-csv", "GCAT Length (m)", "length_m"),
    field!("spacebook-satcat-details-csv", "GCAT LengthFlag", "gcat_length_flag"),
    field!("spacebook-satcat-details-csv", "GCAT Diameter (m)", "diameter_m"),
    field!("spacebook-satcat-details-csv", "GCAT DiameterFlag", "gcat_diameter_flag"),
    field!("spacebook-satcat-details-csv", "GCAT Span (m)", "span_m"),
    field!("spacebook-satcat-details-csv", "GCAT SpanFlag", "gcat_span_flag"),
    field!("spacebook-satcat-details-csv", "GCAT Shape", "shape"),
    field!("spacebook-satcat-details-csv", "GCAT Epoch", "gcat_epoch"),
    field!("spacebook-satcat-details-csv", "GCAT Perigee (km)", "gcat_perigee_km"),
    field!("spacebook-satcat-details-csv", "GCAT PerigeeFlag", "gcat_perigee_flag"),
    field!("spacebook-satcat-details-csv", "GCAT Apogee (km)", "gcat_apogee_km"),
    field!("spacebook-satcat-details-csv", "GCAT ApogeeFlag", "gcat_apogee_flag"),
    field!("spacebook-satcat-details-csv", "GCAT Inclination (°)", "gcat_inclination_deg"),
    field!("spacebook-satcat-details-csv", "GCAT InclinationFlag", "gcat_inclination_flag"),
    field!("spacebook-satcat-details-csv", "GCAT OrbitType", "gcat_orbit_type"),
    field!("spacebook-satcat-details-csv", "GCAT OrbitQuality", "gcat_orbit_quality"),
    field!("spacebook-satcat-details-csv", "GCAT AltNames", "alt_names"),
];
#[test]
fn shared_detail_columns_are_unambiguous() {
    let csv = CATALOGUE_FIELDS
        .iter()
        .filter(|f| f.feed == "spacebook-satcat-details-csv")
        .collect::<Vec<_>>();
    assert_eq!(csv.len(), 56);
    for f in csv {
        let json = f.detail_equivalent().unwrap();
        assert_eq!(json.detail_equivalent(), Some(f));
        assert_eq!(f.unit(), json.unit());
        assert!(f.projection.is_none() && f.audit_projection().is_some());
        assert_eq!(f.audit_projection(), json.projection);
        if f.key == "norad_id" {
            assert_eq!(json.projection, Some(("sb_details", "norad_id")));
        }
    }
    assert!(
        CATALOGUE_FIELDS
            .iter()
            .filter(|f| f.provider() != "spacebook")
            .all(|f| f.detail_equivalent().is_none())
    );
}
#[test]
fn definitions_are_distinct() {
    let mut mapped = std::collections::BTreeSet::new();
    for f in CATALOGUE_FIELDS {
        if let Some(p) = f.projection {
            assert!(mapped.insert(p));
        }
        assert!(!f.key.is_empty() && !f.path.is_empty());
    }
    let find = |p| CATALOGUE_FIELDS.iter().find(|f| f.path == p).unwrap();
    assert_ne!(find("launchMass").key, find("attributes.mass").key);
    assert_ne!(find("attributes.predDecayDate").key, find("DECAY").key);
    assert_eq!(find("attributes.xSectAvg").unit(), Some("m²"));
    assert_ne!(find("attributes.xSectAvg").key, find("rcs").key);
}
