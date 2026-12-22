//! Select one reference per object, independent of input order or storage.
use core::cmp::Reverse;

/// Smaller ranks indicate preferred orbit sources. Both GP representations tie.
pub fn source_rank(source: &str) -> u8 {
    match source {
        "operator_ephemeris" => 0,
        "tle" | "omm" => 1,
        "spacex_optical" => 2,
        _ => 99,
    }
}

/// Metadata for an already admitted trajectory. Times use UTC Unix milliseconds.
/// The caller filters allowed roles and supplies only records of the same object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReferenceCandidate<'a> {
    pub trajectory_id: &'a str,
    pub state_source: &'a str,
    pub span_ms: u64,
    pub end_ms: Option<i64>,
    pub point_count: u64,
    pub uploaded_ms: i64,
}

/// Select by source, longest arc, latest end, most points, latest upload, then ID.
/// This comparison does not evaluate freshness or validate orbital data.
pub fn select_reference<'a>(
    candidates: impl IntoIterator<Item = ReferenceCandidate<'a>>,
) -> Option<ReferenceCandidate<'a>> {
    candidates.into_iter().min_by_key(|c| {
        (
            source_rank(c.state_source),
            Reverse(c.span_ms),
            Reverse(c.end_ms),
            Reverse(c.point_count),
            Reverse(c.uploaded_ms),
            c.trajectory_id,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranking_and_permutation() {
        let base = ReferenceCandidate {
            trajectory_id: "b",
            state_source: "tle",
            span_ms: 0,
            end_ms: None,
            point_count: 1,
            uploaded_ms: 1,
        };
        assert!(select_reference([]).is_none());
        let mut prior = base;
        for better in [
            ReferenceCandidate {
                trajectory_id: "a",
                ..base
            },
            ReferenceCandidate {
                state_source: "omm",
                uploaded_ms: 2,
                ..base
            },
            ReferenceCandidate {
                point_count: 2,
                ..base
            },
            ReferenceCandidate {
                end_ms: Some(0),
                ..base
            },
            ReferenceCandidate { span_ms: 1, ..base },
            ReferenceCandidate {
                state_source: "operator_ephemeris",
                ..base
            },
            ReferenceCandidate {
                trajectory_id: "itc",
                state_source: "operator_ephemeris",
                span_ms: 3 * 86_400_000,
                point_count: 500,
                ..base
            },
            ReferenceCandidate {
                trajectory_id: "ocm",
                state_source: "operator_ephemeris",
                span_ms: 7 * 86_400_000,
                ..base
            },
        ] {
            assert_eq!(select_reference([prior, better]), Some(better));
            assert_eq!(select_reference([better, prior]), Some(better));
            prior = better;
        }
        assert!(source_rank("tle") < source_rank("spacex_optical"));
        assert!(source_rank("spacex_optical") < source_rank("unknown"));
    }
}
