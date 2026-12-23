use super::*;
use serde::Serialize;
use spacesafety::catalogue::fusion::Object;
type Map<T> = BTreeMap<&'static str, T>;
const PROVIDERS: [&str; 4] = ["space-track", "spacebook", "discos", "keeptrack"];

#[derive(Default, Serialize)]
struct Counts {
    available: u64,
    exclusive: u64,
    filled_by_others: u64,
    missing_after_merge: u64,
    cross_source_difference: u64,
    excluded: u64,
    unverified: u64,
}
#[derive(Default, Serialize)]
struct Site {
    objects: u64,
    absent: u64,
    quarantined: u64,
    field_counts: Counts,
    enrichment: contributions::Summary,
}
#[derive(Default, Serialize)]
struct Field {
    available: u64,
    missing: u64,
    withheld: u64,
    differing: u64,
    difference_counts: Map<u64>,
    review: u64,
    cross_source_difference: u64,
    sites: Map<Counts>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pairs: Vec<pairs::Pair>,
}

#[derive(Default, Serialize)]
pub(super) struct Group {
    pub(super) objects: u64,
    quarantined_objects: u64,
    // Bit positions follow membership_order. Index 0 includes fully isolated objects.
    membership_order: [&'static str; 4],
    source_sets: [u64; 16],
    accepted_sets: [u64; 16],
    difference_counts: Map<u64>,
    review_fields: u64,
    review_objects: u64,
    dimension_check_objects: u64,
    paired_dimension_objects: u64,
    orbit_summary: Map<u64>,
    providers: Map<Site>,
    fields: Map<Field>,
}

impl Group {
    pub(super) fn new(compare: bool) -> Self {
        let mut group = Self {
            membership_order: PROVIDERS,
            ..Default::default()
        };
        for state in ["complete", "partial", "mixed", "none"] {
            group.orbit_summary.insert(state, 0);
        }
        for p in PROVIDERS {
            group.providers.insert(p, Site::default());
        }
        for f in CATALOGUE_FIELDS.iter().filter(|f| f.projection.is_some()) {
            group
                .fields
                .entry(f.key)
                .or_default()
                .sites
                .entry(f.provider())
                .or_default();
        }
        if compare {
            for f in group.fields.values_mut() {
                for (i, &left) in f.sites.keys().enumerate() {
                    for &right in f.sites.keys().skip(i + 1) {
                        f.pairs.push(pairs::Pair::new(left, right));
                    }
                }
            }
        }
        group
    }
    pub(super) fn add(
        &mut self,
        o: &Object,
        columns: &contributions::Columns,
        views: &fusion::Enrichment<'_>,
    ) {
        self.objects += 1;
        let mut indices = spacesafety::catalogue::fusion::ORBIT_SUMMARY_FIELDS
            .into_iter()
            .filter_map(|k| o.fields.get(k)?.selected);
        let state = if let Some(first) = indices.next() {
            let mut count = 1;
            let mut mixed = false;
            for i in indices {
                mixed |= i != first;
                count += 1;
            }
            if mixed {
                "mixed"
            } else if count == 4 {
                "complete"
            } else {
                "partial"
            }
        } else {
            "none"
        };
        *self.orbit_summary.entry(state).or_default() += 1;
        let mut review = false;
        let mut dimensions = false;
        self.quarantined_objects += u64::from(!o.quarantine.is_empty());
        let sources = o.records.iter().map(Record::provider).collect::<Vec<_>>();
        let mut present = 0;
        let mut accepted = 0;
        for (i, site) in PROVIDERS.into_iter().enumerate() {
            if sources.contains(&site) {
                present |= 1 << i;
                if !o.quarantine.contains_key(site) {
                    accepted |= 1 << i;
                }
            }
        }
        self.source_sets[present] += 1;
        self.accepted_sets[accepted] += 1;
        for (&site, t) in &mut self.providers {
            t.enrichment.add(site, o, columns, views);
            t.objects += u64::from(sources.contains(&site));
            t.quarantined += u64::from(o.quarantine.contains_key(site));
        }
        for (&key, field) in &mut self.fields {
            let result = o.fields.get(key);
            let mut eligible = [false; 4];
            let mut rejected = [false; 4];
            if let Some(r) = result {
                for c in &r.candidates {
                    let pos = PROVIDERS
                        .iter()
                        .position(|&p| p == sources[c.record])
                        .unwrap();
                    if c.excluded.is_none() {
                        eligible[pos] = true;
                    } else {
                        rejected[pos] = true;
                    }
                }
            }
            let n = eligible.iter().filter(|e| **e).count();
            let differs = result.is_some_and(|r| r.differs);
            let selected = result.is_some_and(|r| r.selected.is_some());
            if selected && n > 1 {
                for pair in &mut field.pairs {
                    pair.add(o, views, key);
                }
            }
            field.available += u64::from(selected);
            field.withheld += u64::from(!selected && n > 0);
            field.differing += u64::from(differs);
            if differs && let Some(kind) = o.difference(key) {
                *field.difference_counts.entry(kind.code()).or_default() += 1;
                *self.difference_counts.entry(kind.code()).or_default() += 1;
                if kind.needs_review() {
                    review = true;
                    field.review += 1;
                    self.review_fields += 1;
                }
                dimensions |= kind == spacesafety::catalogue::fusion::Difference::CheckDimensions;
            }
            field.cross_source_difference += u64::from(n > 1 && differs);
            for (&site, counts) in &mut field.sites {
                let pos = PROVIDERS.iter().position(|&p| p == site).unwrap();
                let verified = contributions::observed(o, columns, site, key);
                for c in [
                    counts,
                    &mut self.providers.get_mut(site).unwrap().field_counts,
                ] {
                    c.excluded += u64::from(rejected[pos]);
                    if eligible[pos] {
                        c.available += 1;
                        c.exclusive += u64::from(n == 1);
                        c.cross_source_difference += u64::from(n > 1 && differs);
                    } else if !verified {
                        c.unverified += 1;
                    } else if selected {
                        c.filled_by_others += 1;
                    } else {
                        c.missing_after_merge += 1;
                    }
                }
            }
        }
        self.review_objects += u64::from(review);
        self.dimension_check_objects += u64::from(dimensions);
        if dimensions
            && o.fields["length_m"].selected.is_some()
            && o.fields["length_m"].selected == o.fields["diameter_m"].selected
        {
            self.paired_dimension_objects += 1;
        }
    }
    pub(super) fn finish(&mut self) {
        for s in self.providers.values_mut() {
            s.absent = self.objects - s.objects;
        }
        for f in self.fields.values_mut() {
            for pair in &mut f.pairs {
                pair.finish();
            }
            f.missing = self.objects - f.available;
        }
    }
}
