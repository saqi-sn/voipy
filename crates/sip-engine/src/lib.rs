//! Translation at the baresip control boundary.

mod event;
mod transport;

pub use event::{BaresipCallEvent, BaresipCallEventKind, DecodeError, decode_call_event};
pub use transport::{BaresipControl, TransportError};
