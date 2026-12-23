//! Source-preserving views over a resolved object. No copies of source values.
use super::{CATALOGUE_FIELDS, Object, rank};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewState {
    Present,
    Absent,
    Quarantined,
}

/// Index into Resolution::candidates for this key, not Object::records.
#[derive(Debug, Clone, Copy)]
pub struct ViewField<'a> {
    pub candidate: usize,
    pub provider: &'static str,
    pub value: &'a str,
}

#[derive(Debug)]
pub struct ProviderView<'a> {
    pub state: ViewState,
    /// Eligible values from this site, even when the global choice differs.
    pub native: BTreeMap<&'static str, ViewField<'a>>,
    /// Keys registered for this site but lacking an eligible local value.
    pub filled: BTreeMap<&'static str, ViewField<'a>>,
    /// Keys outside this site's registered schema.
    pub extended: BTreeMap<&'static str, ViewField<'a>>,
}

#[derive(Debug, Default)]
pub struct Enrichment<'a> {
    pub providers: BTreeMap<&'static str, ProviderView<'a>>,
    /// Projected semantic keys with no eligible choice anywhere.
    pub missing: BTreeSet<&'static str>,
}

impl Object {
    /// Supplement each identified source without modifying it. Descriptive only.
    pub fn enrichment(&self) -> Enrichment<'_> {
        let mut out = Enrichment::default();
        let mut schema = BTreeMap::<_, BTreeSet<_>>::new();
        for f in CATALOGUE_FIELDS.iter().filter(|f| f.projection.is_some()) {
            schema.entry(f.provider()).or_default().insert(f.key);
            if self.fields.get(f.key).and_then(|r| r.selected).is_none() {
                out.missing.insert(f.key);
            }
        }
        let sites = self
            .records
            .iter()
            .map(|r| r.provider())
            .collect::<Vec<_>>();
        for (site, keys) in schema {
            let state = if self.quarantine.contains_key(site) {
                ViewState::Quarantined
            } else if sites.contains(&site) {
                ViewState::Present
            } else {
                ViewState::Absent
            };
            let mut view = ProviderView {
                state,
                native: BTreeMap::new(),
                filled: BTreeMap::new(),
                extended: BTreeMap::new(),
            };
            if state == ViewState::Present {
                for (&key, r) in &self.fields {
                    let Some(selected) = r.selected else { continue };
                    let mut candidates = r
                        .candidates
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| c.excluded.is_none());
                    let native = candidates
                        .clone()
                        .filter(|(_, c)| sites[c.record] == site)
                        .min_by_key(|(_, c)| {
                            (c.record != selected, rank(key, &self.records[c.record]))
                        });
                    let Some((candidate, c)) =
                        native.or_else(|| candidates.find(|(_, c)| c.record == selected))
                    else {
                        continue;
                    };
                    let provider = sites[c.record];
                    let group = if provider == site {
                        &mut view.native
                    } else if keys.contains(key) {
                        &mut view.filled
                    } else {
                        &mut view.extended
                    };
                    if let Some(value) = self.records[c.record].get(key) {
                        group.insert(
                            key,
                            ViewField {
                                candidate,
                                provider,
                                value,
                            },
                        );
                    }
                }
            }
            out.providers.insert(site, view);
        }
        out
    }
}

#[test]
fn preserve_site_and_extend() {
    use super::{Record, fuse};
    let row = |table, key, value: &str| Record {
        table,
        values: BTreeMap::from([("norad_id", "42".into()), (key, value.into())]),
        ..Default::default()
    };
    let rows = vec![
        row("space_track_satcat", "name", "A"),
        row("keeptrack_object", "name", "B"),
        row("discos_objects", "mass_kg", "10"),
        row("sb_reference", "name", "C"),
    ];
    for records in [rows.clone(), rows.into_iter().rev().collect()] {
        let object = fuse(
            42,
            records,
            &BTreeMap::from([("name".into(), "keeptrack_object".into())]),
        )
        .unwrap();
        let views = object.enrichment();
        assert_eq!(views.providers["space-track"].native["name"].value, "A");
        assert_eq!(views.providers["spacebook"].native["name"].value, "C");
        assert_eq!(
            views.providers["discos"].filled["name"].provider,
            "keeptrack"
        );
        assert_eq!(views.providers["keeptrack"].extended["mass_kg"].value, "10");
        assert!(views.missing.contains("launch_mass_kg"));
        for v in views.providers.values() {
            assert_eq!(v.state, ViewState::Present);
            assert_eq!(v.native.len() + v.filled.len() + v.extended.len(), 3);
            for (&key, f) in v.native.iter().chain(&v.filled).chain(&v.extended) {
                let c = object.fields[key].candidates[f.candidate];
                assert!(c.excluded.is_none());
                assert_eq!(object.records[c.record].get(key), Some(f.value));
            }
        }
    }
}
