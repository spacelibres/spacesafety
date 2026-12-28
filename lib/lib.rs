//! SpaceSafety orbital mechanics. No I/O, runtime, native libraries or external dependencies.
//!
//! ```
//! use spacesafety::State;
//! let state = State { r: [6900.,0.,0.], v: [0.,5.3,5.4] };
//! let future = state.propagate(600., 5.)?;
//! assert!(future.r[1] > 2900.);
//! # Ok::<(), spacesafety::Error>(())
//! ```
#![forbid(unsafe_code)]
pub mod accuracy;
pub mod batch;
pub mod catalogue;
pub mod covariance;
pub mod encounter;
pub mod manifest;
pub mod norad;
pub mod propagation;
pub mod queue;
pub mod radial;
pub mod risk;
pub mod windows;
pub use covariance::{Matrix, Position, PositionFrame, transport};
pub use encounter::{Approach, Sample, Screening, ScreeningEvent, closest, screen, screen_with};
pub use propagation::{OrbitalElements, Residual, State, Vector};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid(&'static str),
    Cancelled,
    Deadline,
}
impl From<&'static str> for Error {
    fn from(message: &'static str) -> Self {
        Self::Invalid(message)
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid(s) => s,
            Self::Cancelled => "screening cancelled",
            Self::Deadline => "screening deadline exceeded",
        })
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;
