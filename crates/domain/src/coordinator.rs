use std::{collections::HashSet, error::Error, fmt};

use crate::{CallEvent, CallLifecycle, CallState, InvalidState};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EngineCallKey {
    pub session_id: String,
    pub call_id: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TrackedCall {
    id: u128,
    engine_key: Option<EngineCallKey>,
    lifecycle: CallLifecycle,
}

impl TrackedCall {
    /// The application-generated UUID, represented by its 128 bits.
    pub fn id(&self) -> u128 {
        self.id
    }

    pub fn engine_key(&self) -> Option<&EngineCallKey> {
        self.engine_key.as_ref()
    }

    pub fn state(&self) -> CallState {
        self.lifecycle.state()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallError {
    Busy,
    WrongSession,
    UnknownCall,
    ConflictingBinding,
    InvalidState(InvalidState),
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("another call is already in progress"),
            Self::WrongSession => f.write_str("call event belongs to a different engine session"),
            Self::UnknownCall => f.write_str("call has not been correlated"),
            Self::ConflictingBinding => {
                f.write_str("engine call ID conflicts with an existing binding")
            }
            Self::InvalidState(error) => error.fmt(f),
        }
    }
}

impl Error for CallError {}

#[derive(Debug, PartialEq, Eq)]
pub enum EventEffect {
    Unchanged,
    Changed(CallState),
    Ended(TrackedCall),
}

/// Owns the single V1 call slot for one engine session. Create a new coordinator
/// with a fresh session ID after the engine exits.
#[derive(Debug)]
pub struct CallCoordinator {
    session_id: String,
    active: Option<TrackedCall>,
    // Keep ended and rejected IDs until session exit so delayed events cannot readmit them.
    retired: HashSet<String>,
}

impl CallCoordinator {
    pub fn new(session_id: String) -> Self {
        Self {
            session_id,
            active: None,
            retired: HashSet::new(),
        }
    }

    pub fn active(&self) -> Option<&TrackedCall> {
        self.active.as_ref()
    }

    /// Reserve before invoking dial so that other requests cannot claim the slot
    /// while the engine call ID is still unknown.
    pub fn reserve_outgoing(&mut self, id: u128) -> Result<(), CallError> {
        self.admit(TrackedCall {
            id,
            engine_key: None,
            lifecycle: CallLifecycle::outgoing(),
        })
    }

    /// Release a reservation when the adapter knows dial failed before creating a call.
    pub fn abort_outgoing(&mut self, id: u128) -> Result<TrackedCall, CallError> {
        let call = self
            .active
            .as_ref()
            .filter(|call| call.id == id)
            .ok_or(CallError::UnknownCall)?;
        if call.engine_key.is_some() {
            return Err(CallError::ConflictingBinding);
        }
        Ok(self.finish())
    }

    /// Attach the engine key after the adapter has matched it to this dial request.
    pub fn bind_outgoing(&mut self, id: u128, key: EngineCallKey) -> Result<(), CallError> {
        self.check_session(&key)?;
        let call = self
            .active
            .as_mut()
            .filter(|call| call.id == id)
            .ok_or(CallError::UnknownCall)?;
        match call.engine_key.as_ref() {
            Some(current) if current == &key => Ok(()),
            Some(_) => Err(CallError::ConflictingBinding),
            None if self.retired.contains(&key.call_id) => Err(CallError::ConflictingBinding),
            None => {
                call.engine_key = Some(key);
                Ok(())
            }
        }
    }

    /// Returns `Ok(false)` for an already-seen incoming call. A `Busy` result
    /// tells the adapter to reject the additional incoming call at the engine.
    pub fn admit_incoming(&mut self, id: u128, key: EngineCallKey) -> Result<bool, CallError> {
        self.check_session(&key)?;
        if self.retired.contains(&key.call_id)
            || self.active().and_then(TrackedCall::engine_key) == Some(&key)
        {
            return Ok(false);
        }
        if self.active.is_some() {
            self.retired.insert(key.call_id);
            return Err(CallError::Busy);
        }
        self.active = Some(TrackedCall {
            id,
            engine_key: Some(key),
            lifecycle: CallLifecycle::incoming(),
        });
        Ok(true)
    }

    pub fn apply(
        &mut self,
        key: &EngineCallKey,
        event: CallEvent,
    ) -> Result<EventEffect, CallError> {
        self.check_session(key)?;
        if self.retired.contains(&key.call_id) {
            return Ok(EventEffect::Unchanged);
        }
        let call = self
            .active
            .as_mut()
            .filter(|call| call.engine_key() == Some(key))
            .ok_or(CallError::UnknownCall)?;
        if !call
            .lifecycle
            .apply(event)
            .map_err(CallError::InvalidState)?
        {
            return Ok(EventEffect::Unchanged);
        }
        if call.state() == CallState::Ended {
            Ok(EventEffect::Ended(self.finish()))
        } else {
            Ok(EventEffect::Changed(call.state()))
        }
    }

    /// Consumes this session on engine exit and returns the interrupted call, if any.
    pub fn engine_exited(mut self) -> Option<TrackedCall> {
        self.active.as_ref()?;
        Some(self.finish())
    }

    fn check_session(&self, key: &EngineCallKey) -> Result<(), CallError> {
        if key.session_id == self.session_id {
            Ok(())
        } else {
            Err(CallError::WrongSession)
        }
    }

    fn admit(&mut self, call: TrackedCall) -> Result<(), CallError> {
        if self.active.is_some() {
            return Err(CallError::Busy);
        }
        self.active = Some(call);
        Ok(())
    }

    fn finish(&mut self) -> TrackedCall {
        let mut call = self.active.take().expect("finish requires an active call");
        let _ = call.lifecycle.apply(CallEvent::Ended);
        if let Some(key) = call.engine_key() {
            self.retired.insert(key.call_id.clone());
        }
        call
    }
}
