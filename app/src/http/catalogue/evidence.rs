//! Single-object evidence. Resolve identity and differences before filtering the output.
use super::*;
use spacesafety::catalogue::CATALOGUE_FIELDS;
use std::collections::BTreeSet;

fn projection(query: Option<&str>) -> Api<BTreeSet<String>> {
    let mut keys = BTreeSet::new();
    let Some(raw) = query.filter(|s| !s.is_empty()) else {
        return Ok(keys);
    };
    if raw.contains('&') || raw.len() > 8192 {
        return Err(lists::bad("fields"));
    }
    let parsed = lists::Query::parse(raw)?;
    let fields = parsed.0.get("fields").ok_or_else(|| lists::bad("fields"))?;
    for key in fields.split(',') {
        if key != "gp_elements"
            && !CATALOGUE_FIELDS
                .iter()
                .any(|f| f.projection.is_some() && f.key == key)
            || !keys.insert(key.to_owned())
        {
            return Err(lists::bad("fields"));
        }
    }
    Ok(keys)
}

pub(in crate::http) fn get(db: &Connection, id: &str, query: Option<&str>) -> Api<Reply> {
    let n = id
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=999999999).contains(n) && id.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| lists::bad("norad_id"))?;
    let keys = projection(query)?;
    let wide = authorized_preferences()?;
    let report = crate::catalogue_object::find_filtered(db, wide.as_ref(), n, &|key| {
        keys.is_empty() || keys.contains(key)
    })
    .map_err(|_| Failure::internal())?
    .ok_or_else(missing)?;
    let bytes = serde_json::to_vec(&report).map_err(|_| Failure::internal())?;
    if bytes.len() > 384 * 1024 {
        return Err(Failure(
            422,
            "response_too_large",
            "request fewer catalogue fields".into(),
            json!({"parameter":"fields"}),
        ));
    }
    Ok(Response::builder()
        .status(200)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(bytes)))
        .unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(db: &Connection, id: &str, q: Option<&str>) -> (Value, usize) {
        let body = get(db, id, q).unwrap().into_body();
        let data = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(body.collect())
            .unwrap()
            .to_bytes();
        (serde_json::from_slice(&data).unwrap(), data.len())
    }
    #[test]
    fn source_specific_fields_survive_projection_with_provenance() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../space_track/satcat.sql"))
            .unwrap();
        db.execute_batch(include_str!("../../keeptrack/catalogue.sql"))
            .unwrap();
        db.execute_batch(include_str!("../../discos.sql")).unwrap();
        db.execute_batch(
            "INSERT INTO space_track_satcat(norad_id,intl_des,object_name,object_id,object_number,updated_at)
             VALUES(42,'2000-001A','Example','2000-001A','00042','2026-01-01T00:00:00Z');
             INSERT INTO keeptrack_object(norad_id,cospar_id,mass_raw,adcs,equipment,launch_pad,mission,
                 payload,stable_date,status,transmitter_frequencies,vmag,fetched_at)
             VALUES(42,'2000-001A','2 t','spin','camera','pad A','survey','sensor','2020','inactive',
                 '123 MHz',-1.25,'2026-01-02T00:00:00Z');
             INSERT INTO discos_objects(discos_id,norad_id,cospar_id,active,catalogued_fragments,
                 on_orbit_catalogued_fragments,vimpel_id,updated_at)
             VALUES('123',42,'2000-001A',0,8,0,345,'2026-01-03T00:00:00Z');"
        ).unwrap();
        let cases = [
            ("space_track_object_name", "OBJECT_NAME", "Example"),
            ("space_track_object_id", "OBJECT_ID", "2000-001A"),
            ("space_track_object_number", "OBJECT_NUMBER", "00042"),
            ("keeptrack_mass_raw", "Mass", "2 t"),
            ("keeptrack_adcs", "adcs", "spin"),
            ("keeptrack_equipment", "equipment", "camera"),
            ("keeptrack_launch_pad", "launchPad", "pad A"),
            ("keeptrack_mission", "mission", "survey"),
            ("keeptrack_payload", "payload", "sensor"),
            ("keeptrack_stable_date", "stableDate", "2020"),
            ("keeptrack_status", "status", "inactive"),
            (
                "keeptrack_transmitter_frequencies",
                "transmitterFrequencies",
                "123 MHz",
            ),
            ("keeptrack_vmag", "vmag", "-1.25"),
            ("discos_active", "attributes.active", "0"),
            (
                "discos_catalogued_fragments",
                "attributes.cataloguedFragments",
                "8",
            ),
            (
                "discos_on_orbit_catalogued_fragments",
                "attributes.onOrbitCataloguedFragments",
                "0",
            ),
            ("discos_vimpel_id", "attributes.vimpelId", "345"),
        ];
        let full = spacesafety_catalogue::query::lookup(&db, None, 42).unwrap();
        assert!(full["fields"]["mass_kg"].is_null());
        for (key, path, expected) in cases {
            let (one, _) = read(&db, "42", Some(&format!("fields={key}")));
            assert_eq!(one["selected_fields"], 1, "{key}");
            assert_eq!(one["fields"].as_object().unwrap().len(), 1);
            let field = &one["fields"][key];
            assert_eq!(field, &full["fields"][key], "{key}");
            assert_eq!(field["value"], expected, "{key}");
            assert_eq!(field["evidence"][0]["path"], path, "{key}");
            assert!(field["evidence"][0]["observed_at"].is_string(), "{key}");
        }
    }
    #[test]
    fn paired_even_when_projected() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE keeptrack_object(norad_id,length_m,diameter_m);
        INSERT INTO keeptrack_object VALUES(42,2.8,0.2);
        CREATE TABLE object_launch_info(norad_id,length_m,diameter_m);
        INSERT INTO object_launch_info VALUES(42,0.2,2.8);",
        )
        .unwrap();
        let (v, _) = read(&db, "42", Some("fields=diameter_m"));
        assert!(v.get("gp_elements").is_none());
        let (gp, _) = read(&db, "42", Some("fields=gp_elements"));
        assert_eq!(gp["gp_elements"]["space-track"]["state"], "missing_table");
        assert_eq!(gp["fields"], json!({}));
        assert_eq!(v["selected_fields"], 1);
        assert_eq!(v["fields"]["diameter_m"]["value"], "2.8");
        assert_eq!(v["fields"]["diameter_m"]["reason"], "paired_dimensions");
        assert_eq!(v["fields"]["diameter_m"]["needs_review"], true);
        assert!(v["fields"].get("length_m").is_none());
    }
    #[test]
    fn orbit_projection_uses_full_context() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE space_track_satcat(norad_id,period_min);
        INSERT INTO space_track_satcat VALUES(1,93),(2,90);
        CREATE TABLE sb_reference(norad_id,period_min,inclination_deg);
        INSERT INTO sb_reference VALUES(1,92,0),(2,NULL,10);",
        )
        .unwrap();
        let (v, _) = read(&db, "1", Some("fields=period_min"));
        assert_eq!(v["fields"]["period_min"]["value"], "92");
        assert_eq!(v["fields"]["period_min"]["reason"], "orbit_record");
        let (partial, _) = read(&db, "2", Some("fields=inclination_deg"));
        assert_eq!(
            partial["fields"]["inclination_deg"]["reason"],
            "orbit_withheld"
        );
        assert_eq!(
            partial["fields"]["inclination_deg"]["evidence"][0]["value"],
            "10"
        );
        assert_eq!(partial["enrichment"]["missing"], json!(["inclination_deg"]));
        for site in partial["enrichment"]["audit"].as_object().unwrap().values() {
            assert!(site["confirmed"].as_object().unwrap().is_empty());
            assert!(site["unverified"].as_object().unwrap().is_empty());
            assert!(
                site["missing"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|k| k == "inclination_deg")
            );
        }
    }
    #[test]
    fn inputs() {
        for query in [
            "fields=",
            "fields=name,name",
            "fields=name,",
            "fields=name&fields=mass_kg",
            "fields=unknown",
            "token=private",
            "fields=%FF",
        ] {
            assert_eq!(projection(Some(query)).unwrap_err().0, 400);
        }
        assert_eq!(projection(Some("fields=name%2Cmass_kg")).unwrap().len(), 2);
    }
    #[test]
    fn limits_and_quarantine() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE space_track_satcat(norad_id,sat_name,intl_des,inclination_deg);
        INSERT INTO space_track_satcat VALUES(1,'one','2000-001A',0);
        CREATE TABLE keeptrack_object(norad_id,cospar_id,purpose);
        INSERT INTO keeptrack_object VALUES(1,'2000-001B','private')",
        )
        .unwrap();
        db.execute(
            "UPDATE space_track_satcat SET sat_name=?",
            ["X".repeat(400000)],
        )
        .unwrap();
        assert_eq!(get(&db, "1", None).unwrap_err().0, 422);
        let (v, _) = read(&db, "1", Some("fields=inclination_deg,mass_kg"));
        assert!(v.get("gp_elements").is_none());
        let (gp, _) = read(&db, "1", Some("fields=gp_elements"));
        assert_eq!(gp["gp_elements"]["space-track"]["state"], "missing_table");
        assert_eq!(gp["fields"], json!({}));
        assert_eq!(v["selected_fields"], 1);
        assert_eq!(v["fields"]["inclination_deg"]["value"], "0");
        assert_eq!(v["enrichment"]["missing"], json!(["mass_kg"]));
        assert_eq!(
            v["enrichment"]["providers"]["keeptrack"]["state"],
            "quarantined"
        );
        assert!(!v.to_string().contains("private"));
    }
    #[test]
    #[ignore = "requires projected catalogue"]
    fn observed() {
        let db = database(false).unwrap();
        let mut totals = (0, 0);
        for id in [
            "25544", "20580", "44714", "1", "50185", "59629", "88780", "37367",
        ] {
            let (full, n) = read(&db, id, None);
            assert_eq!(
                full,
                crate::catalogue_object::run(&[id.to_string()]).unwrap()
            );
            let (subset, m) = read(&db, id, Some("fields=name,length_m,mass_kg"));
            assert!(subset["public_orbit_reference"].is_null());
            if full["public_orbit_reference"].is_object() {
                let (one, _) = read(&db, id, Some("fields=period_min"));
                let fields = &one["public_orbit_reference"]["fields"];
                assert_eq!(fields.as_object().unwrap().len(), 1);
                assert_eq!(
                    fields["period_min"],
                    full["public_orbit_reference"]["fields"]["period_min"]
                );
            }
            totals.0 += n;
            totals.1 += m;
            assert!(m < n);
            for k in ["quarantine", "identity_link", "tables"] {
                assert_eq!(subset[k], full[k])
            }
            for k in ["name", "length_m", "mass_kg"] {
                assert_eq!(subset["fields"][k], full["fields"][k]);
                for site in ["discos", "space-track", "spacebook", "keeptrack"] {
                    for group in ["native", "filled", "extended"] {
                        let a = &subset["enrichment"]["providers"][site][group];
                        assert_eq!(a[k], full["enrichment"]["providers"][site][group][k]);
                        assert!(
                            a.as_object()
                                .unwrap()
                                .keys()
                                .all(|x| matches!(x.as_str(), "name" | "length_m" | "mass_kg"))
                        );
                    }
                }
            }
        }
        eprintln!(
            "catalogue evidence bytes {} projected {}",
            totals.0, totals.1
        );
    }
}
