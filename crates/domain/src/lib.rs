//! Application-owned call rules, independent of the SIP engine and UI.

mod call;
mod coordinator;

pub use call::{CallEvent, CallLifecycle, CallState, InvalidState};
pub use coordinator::{CallCoordinator, CallError, EngineCallKey, EventEffect, TrackedCall};
