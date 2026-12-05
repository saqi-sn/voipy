use std::{error::Error, fmt, time::Duration};

use futures_util::StreamExt;
use zbus::{
    Address, Proxy, address::Transport, connection::Builder, fdo::DBusProxy,
    names::OwnedUniqueName, proxy::SignalStream,
};

use crate::{BaresipCallEvent, DecodeError, decode_call_event};

const SERVICE: &str = "com.github.Baresip";
const PATH: &str = "/baresip";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportError {
    InvalidAddress,
    Timeout,
    Bus,
    UnexpectedOwner,
    StreamClosed,
    InvalidSignal,
    Decode(DecodeError),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAddress => f.write_str("expected a Unix D-Bus address"),
            Self::Timeout => f.write_str("baresip D-Bus operation timed out"),
            Self::Bus => f.write_str("baresip D-Bus operation failed"),
            Self::UnexpectedOwner => {
                f.write_str("baresip D-Bus name is not owned by the expected process")
            }
            Self::StreamClosed => f.write_str("baresip D-Bus signal stream closed"),
            Self::InvalidSignal => f.write_str("unexpected baresip D-Bus signal arguments"),
            Self::Decode(error) => error.fmt(f),
        }
    }
}

impl Error for TransportError {}

/// One connection to one supervised baresip process. Does not follow name changes.
pub struct BaresipControl {
    proxy: Proxy<'static>,
    signals: SignalStream<'static>,
    owner: OwnedUniqueName,
    session_id: String,
    timeout: Duration,
}

impl BaresipControl {
    /// Call on a Tokio runtime with timers enabled, using the supervisor's private bus address.
    /// The caller is responsible for making that bus private and restarting this transport
    /// with a fresh session ID after engine exit. No desktop/system bus fallback is used.
    pub async fn connect(
        private_address: &str,
        expected_pid: u32,
        session_id: String,
        timeout: Duration,
    ) -> Result<Self, TransportError> {
        let address = Self::validate_address(private_address)?;
        tokio::time::timeout(timeout, async {
            let conn = Builder::address(address)
                .build()
                .await
                .map_err(|_| TransportError::Bus)?;
            let bus = DBusProxy::new(&conn)
                .await
                .map_err(|_| TransportError::Bus)?;
            let owner = bus
                .get_name_owner(SERVICE.try_into().expect("constant bus name"))
                .await
                .map_err(|_| TransportError::Bus)?;
            let pid = bus
                .get_connection_unix_process_id(owner.as_ref().into())
                .await
                .map_err(|_| TransportError::Bus)?;
            if pid != expected_pid {
                return Err(TransportError::UnexpectedOwner);
            }
            let proxy = Proxy::new_owned(conn, owner.clone(), PATH, SERVICE)
                .await
                .map_err(|_| TransportError::Bus)?;
            let signals = proxy
                .receive_signal("event")
                .await
                .map_err(|_| TransportError::Bus)?;
            Ok(Self {
                proxy,
                signals,
                owner,
                session_id,
                timeout,
            })
        })
        .await
        .map_err(|_| TransportError::Timeout)?
    }

    pub(crate) fn validate_address(private_address: &str) -> Result<Address, TransportError> {
        let address: Address = private_address
            .parse()
            .map_err(|_| TransportError::InvalidAddress)?;
        if !matches!(address.transport(), Transport::Unix(_)) {
            return Err(TransportError::InvalidAddress);
        }
        Ok(address)
    }

    /// A reply is command output, not proof of success. Never retry a timed-out dial blindly.
    /// Only pass commands constructed by the adapter, not raw user text.
    pub async fn invoke(&self, command: &str) -> Result<String, TransportError> {
        tokio::time::timeout(self.timeout, self.proxy.call("invoke", &(command,)))
            .await
            .map_err(|_| TransportError::Timeout)?
            .map_err(|_| TransportError::Bus)
    }

    /// Waits for the next supported call event. The supervisor must select this alongside
    /// child exit; the bus can stay up after the pinned engine has exited.
    pub async fn next_call_event(&mut self) -> Result<BaresipCallEvent, TransportError> {
        while let Some(message) = self.signals.next().await {
            if message.header().sender() != Some(&self.owner.as_ref()) {
                continue;
            }
            let body = message.body();
            let (class, kind, payload): (&str, &str, &str) = body
                .deserialize()
                .map_err(|_| TransportError::InvalidSignal)?;
            if let Some(event) = decode_call_event(&self.session_id, class, kind, payload)
                .map_err(TransportError::Decode)?
            {
                return Ok(event);
            }
        }
        Err(TransportError::StreamClosed)
    }
}
