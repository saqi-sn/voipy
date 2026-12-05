//! Translation at the baresip control boundary.

mod event;

pub use event::{BaresipCallEvent, BaresipCallEventKind, DecodeError, decode_call_event};
