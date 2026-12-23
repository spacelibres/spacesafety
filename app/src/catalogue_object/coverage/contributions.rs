//! Aggregate the same borrowed views used for a single object, including
//! parameters outside each recipient's own field registry.
use super::*;
use fusion::{Enrichment, Object, ViewState};
use serde::Serialize;
type Map<T> = BTreeMap<&'static str, T>;
pub(super) type Columns = Map<Vec<(&'static str, &'static str)>>;

pub(super) fn observed(o: &Object, columns: &Columns, site: &str, key: &str) -> bool {
    !o.quarantine.contains_key(site)
        && columns.get(key).is_some_and(|defs| {
            defs.iter()
                .any(|&(p, t)| p == site && o.records.iter().any(|r| r.table == t))
        })
}

#[derive(Default, Serialize)]
struct Donor {
    objects: u64,
    filled: Map<u64>,
    unverified: Map<u64>,
    extended: Map<u64>,
}

#[derive(Default, Serialize)]
pub(super) struct Summary {
    objects: u64,
    supplemented_objects: u64,
    native: u64,
    filled: u64,
    unverified: u64,
    extended: u64,
    missing: u64,
    by_provider: Map<Donor>,
}

impl Summary {
    pub(super) fn add(
        &mut self,
        site: &str,
        o: &Object,
        columns: &Columns,
        views: &Enrichment<'_>,
    ) {
        let v = &views.providers[site];
        if v.state != ViewState::Present {
            return;
        }
        self.objects += 1;
        self.native += v.native.len() as u64;
        self.missing += views.missing.len() as u64;
        if v.filled.is_empty() && v.extended.is_empty() {
            return;
        }
        self.supplemented_objects += 1;
        // A site contributing many fields counts once per recipient object.
        let mut seen = std::collections::BTreeSet::new();
        for (&key, f) in &v.filled {
            let donor = self.by_provider.entry(f.provider).or_default();
            donor.objects += u64::from(seen.insert(f.provider));
            if observed(o, columns, site, key) {
                self.filled += 1;
                *donor.filled.entry(key).or_default() += 1;
            } else {
                self.unverified += 1;
                *donor.unverified.entry(key).or_default() += 1;
            }
        }
        for (&key, f) in &v.extended {
            let donor = self.by_provider.entry(f.provider).or_default();
            donor.objects += u64::from(seen.insert(f.provider));
            self.extended += 1;
            *donor.extended.entry(key).or_default() += 1;
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    pub(in crate::catalogue_object::coverage) fn verify(g: &Value) {
        let fields = g["fields"].as_object().unwrap().len() as u64;
        for (site, p) in g["providers"].as_object().unwrap() {
            let v = &p["enrichment"];
            let n = p["objects"].as_u64().unwrap() - p["quarantined"].as_u64().unwrap();
            assert_eq!(v["objects"], n);
            assert_eq!(v["filled"], p["field_counts"]["filled_by_others"]);
            let donors = v["by_provider"].as_object().unwrap();
            assert!(!donors.contains_key(site));
            let mut total = v["native"].as_u64().unwrap() + v["missing"].as_u64().unwrap();
            for group in ["filled", "extended", "unverified"] {
                let count = donors
                    .values()
                    .flat_map(|d| d[group].as_object().unwrap().values())
                    .map(|x| x.as_u64().unwrap())
                    .sum::<u64>();
                assert_eq!(v[group], count);
                total += count;
            }
            assert_eq!(total, n * fields);
            for d in donors.values() {
                assert!(
                    d["objects"].as_u64().unwrap() <= v["supplemented_objects"].as_u64().unwrap()
                );
            }
            assert!(v["supplemented_objects"].as_u64().unwrap() <= n);
        }
    }
    #[test]
    fn donor_counts_match_views() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE space_track_satcat(norad_id,sat_name,country,inclination_deg);
          INSERT INTO space_track_satcat VALUES(1,'one','DE',0),(2,'two','FR',80);
          CREATE TABLE keeptrack_object(norad_id,name,country,purpose);
          INSERT INTO keeptrack_object VALUES(1,NULL,NULL,'weather'),(2,'duplicate',NULL,NULL),(2,'other',NULL,NULL);
          CREATE TABLE sb_catalogue(norad,name);
          INSERT INTO sb_catalogue VALUES(1,NULL);
          CREATE TABLE sb_reference(norad_id,comspoc_id,inclination_deg);
          INSERT INTO sb_reference VALUES(2,'sb2',80);
          CREATE TABLE discos_objects(norad_id,mass);
          INSERT INTO discos_objects VALUES(1,34);")?;
        let audit = audit(&db)?;
        let p = &audit["all"]["providers"];
        let kt = &p["keeptrack"]["enrichment"];
        assert_eq!(kt["objects"], 1);
        assert_eq!(kt["supplemented_objects"], 1);
        let st = &kt["by_provider"]["space-track"];
        assert_eq!(st["objects"], 1);
        assert_eq!(st["filled"], json!({"name":1,"country":1}));
        assert_eq!(st["extended"]["inclination_deg"], 1);
        assert_eq!(kt["by_provider"]["discos"]["extended"]["mass_kg"], 1);
        assert_eq!(
            p["discos"]["enrichment"]["by_provider"]["space-track"]["unverified"]["name"],
            1
        );
        assert_eq!(
            p["spacebook"]["enrichment"]["by_provider"]["space-track"]["unverified"]["inclination_deg"],
            1
        );
        let object = super::super::super::lookup(&db, None, 1)?;
        for site in ["keeptrack", "discos"] {
            let summary = &p[site]["enrichment"];
            let v = &object["enrichment"]["providers"][site];
            for group in ["native", "extended", "filled"] {
                let mut total = summary[group].as_u64().unwrap();
                if group == "filled" {
                    total += summary["unverified"].as_u64().unwrap();
                }
                assert_eq!(total, v[group].as_object().unwrap().len() as u64);
            }
        }
        Ok(())
    }
}
