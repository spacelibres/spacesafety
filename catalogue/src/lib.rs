//! Local four-provider catalogue. No network client or automatic data refresh.
#![forbid(unsafe_code)]
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[cfg(feature = "sqlite")]
pub mod assessment;
pub mod report;
pub use spacesafety::catalogue::{LeoStatus, fusion};

#[cfg(feature = "sqlite")]
mod preferences;
#[cfg(feature = "sqlite")]
pub mod query;
#[cfg(feature = "sqlite")]
pub use preferences::PreferenceCounts;
#[cfg(feature = "sqlite")]
mod snapshot;
#[cfg(feature = "sqlite")]
pub use snapshot::{
    Catalogue, Columns, Entry, Options, Scope, Summary, Target, leo_ids, scan_snapshot,
    scan_with_preferences,
};
