//! Translation at the baresip control boundary.

mod event;
mod process;
mod transport;

pub use event::{BaresipCallEvent, BaresipCallEventKind, DecodeError, decode_call_event};
pub use process::{BaresipProcess, ProcessError};
pub use transport::{BaresipControl, TransportError};
