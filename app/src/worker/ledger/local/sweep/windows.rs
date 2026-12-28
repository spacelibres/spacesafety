//! Adapt worker tracks to the public screening index.
use crate::feeds::Track;
pub(super) use spacesafety::windows::WindowIndex as Index;
pub(super) fn build(tracks: &[Track], ms: i64) -> spacesafety::Result<Vec<Index>> {
    tracks.iter().map(|t| Index::new(&t.samples, ms)).collect()
}
