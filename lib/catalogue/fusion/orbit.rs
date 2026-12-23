//! SATCAT descriptors do not establish a shared epoch, even for equal values.
use super::{Object, rank};
use std::cmp::Reverse;

/// Descriptive fields selected from one row, never a state for propagation.
pub const ORBIT_SUMMARY_FIELDS: [&str; 4] =
    ["period_min", "inclination_deg", "apogee_km", "perigee_km"];

impl Object {
    pub(super) fn select_orbit_summary(&mut self) {
        let mut manual = None;
        let mut conflicting = false;
        let mut scores = std::collections::BTreeMap::<usize, usize>::new();
        for key in ORBIT_SUMMARY_FIELDS {
            let Some(field) = self.fields.get(key) else {
                continue;
            };
            if field.manual {
                conflicting |= manual.is_some() && manual != field.selected;
                manual = field.selected;
            }
            for candidate in &field.candidates {
                if candidate.excluded.is_none() {
                    *scores.entry(candidate.record).or_default() += 1;
                }
            }
        }
        if scores.len() < 2 {
            return;
        }
        let choice = if conflicting {
            None
        } else {
            manual.or_else(|| {
                scores
                    .into_iter()
                    .min_by_key(|&(i, n)| (Reverse(n), rank("period_min", &self.records[i])))
                    .map(|(i, _)| i)
            })
        };
        for key in ORBIT_SUMMARY_FIELDS {
            if let Some(field) = self.fields.get_mut(key) {
                field.selected = choice.filter(|&i| {
                    field
                        .candidates
                        .iter()
                        .any(|c| c.record == i && c.excluded.is_none())
                });
                field.manual &= field.selected.is_some();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::fusion::{Record, fuse};
    use std::collections::BTreeMap;
    fn row(table: &'static str, entries: &[(&'static str, &str)]) -> Record {
        let mut r = Record {
            table,
            observed_at: Some("same capture".into()),
            ..Default::default()
        };
        r.values.insert("norad_id", "42".into());
        for &(k, v) in entries {
            r.values.insert(k, v.into());
        }
        r
    }
    #[test]
    fn complete_row_wins_and_manual_conflicts_are_not_spliced() {
        let mut rows = vec![
            row(
                "space_track_satcat",
                &[
                    ("period_min", "91"),
                    ("apogee_km", "400"),
                    ("perigee_km", "380"),
                ],
            ),
            row(
                "sb_reference",
                &[
                    ("period_min", "90"),
                    ("inclination_deg", "0"),
                    ("apogee_km", "390"),
                    ("perigee_km", "370"),
                ],
            ),
            row("object_launch_info", &[("gcat_perigee_km", "385")]),
        ];
        for _ in 0..2 {
            rows.reverse();
            let o = fuse(42, rows.clone(), &BTreeMap::new()).unwrap();
            assert_eq!(o.value("period_min"), Some("90"));
            assert_eq!(o.value("inclination_deg"), Some("0"));
            assert_eq!(o.value("gcat_perigee_km"), Some("385"));
            for key in ORBIT_SUMMARY_FIELDS {
                assert_eq!(
                    o.records[o.fields[key].selected.unwrap()].table,
                    "sb_reference"
                );
            }
            let mut prefs = BTreeMap::from([("period_min".into(), "space_track_satcat".into())]);
            let manual = fuse(42, rows.clone(), &prefs).unwrap();
            assert_eq!(manual.value("period_min"), Some("91"));
            assert_eq!(manual.value("inclination_deg"), None);
            assert_eq!(manual.fields["inclination_deg"].candidates.len(), 1);
            prefs.insert("inclination_deg".into(), "sb_reference".into());
            let conflict = fuse(42, rows.clone(), &prefs).unwrap();
            for key in ORBIT_SUMMARY_FIELDS {
                assert_eq!(conflict.value(key), None);
                assert!(!conflict.fields[key].manual);
            }
        }
    }
    #[test]
    fn partial_rows_keep_evidence_and_reject_invalid_heights() {
        let o = fuse(
            42,
            vec![
                row(
                    "sb_reference",
                    &[("period_min", "90"), ("apogee_km", "NaN")],
                ),
                row(
                    "space_track_satcat",
                    &[
                        ("inclination_deg", "0"),
                        ("apogee_km", "5"),
                        ("perigee_km", "7"),
                    ],
                ),
            ],
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(o.value("inclination_deg"), Some("0"));
        assert_eq!(o.value("period_min"), None);
        assert_eq!(o.value("apogee_km"), None);
        assert_eq!(o.value("perigee_km"), None);
        assert_eq!(o.fields["period_min"].candidates[0].excluded, None);
        assert!(o.enrichment().missing.contains("period_min"));
    }
}
