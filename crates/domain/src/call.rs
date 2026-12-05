use std::{error::Error, fmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallState {
    Outgoing,
    Ringing,
    Incoming,
    Connected,
    Held,
    Ended,
}

/// An event already correlated to this call by the caller of this API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallEvent {
    Ringing,
    Connected,
    Held,
    Resumed,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidState {
    pub state: CallState,
    pub event: CallEvent,
}

impl fmt::Display for InvalidState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "cannot apply {:?} to a {:?} call",
            self.event, self.state
        )
    }
}

impl Error for InvalidState {}

#[derive(Debug, PartialEq, Eq)]
pub struct CallLifecycle {
    state: CallState,
}

impl CallLifecycle {
    pub const fn outgoing() -> Self {
        Self {
            state: CallState::Outgoing,
        }
    }

    pub const fn incoming() -> Self {
        Self {
            state: CallState::Incoming,
        }
    }

    pub const fn state(&self) -> CallState {
        self.state
    }

    /// Applies an ordered event. `Ok(false)` means it repeated the current state.
    /// Invalid events leave the call unchanged. Correlation and ordering across
    /// engine sessions belong to the layer that feeds this lifecycle.
    pub fn apply(&mut self, event: CallEvent) -> Result<bool, InvalidState> {
        use CallState::*;

        let next = match (self.state, event) {
            (Outgoing | Ringing, CallEvent::Ringing) => Ringing,
            (Outgoing | Ringing | Incoming | Connected, CallEvent::Connected) => Connected,
            (Connected | Held, CallEvent::Held) => Held,
            (Held | Connected, CallEvent::Resumed) => Connected,
            (_, CallEvent::Ended) => Ended,
            (state, event) => return Err(InvalidState { state, event }),
        };
        let changed = next != self.state;
        self.state = next;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outgoing_calls_can_connect_with_or_without_ringing() {
        for rings in [false, true] {
            let mut call = CallLifecycle::outgoing();
            if rings {
                assert_eq!(call.apply(CallEvent::Ringing), Ok(true));
                assert_eq!(call.apply(CallEvent::Ringing), Ok(false));
                assert_eq!(call.state(), CallState::Ringing);
            }
            assert_eq!(call.apply(CallEvent::Connected), Ok(true));
            assert_eq!(call.state(), CallState::Connected);
            assert_eq!(call.apply(CallEvent::Connected), Ok(false));
        }
    }

    #[test]
    fn incoming_call_can_connect_hold_resume_and_end() {
        let mut call = CallLifecycle::incoming();
        assert_eq!(call.state(), CallState::Incoming);
        for (event, state) in [
            (CallEvent::Connected, CallState::Connected),
            (CallEvent::Held, CallState::Held),
            (CallEvent::Resumed, CallState::Connected),
            (CallEvent::Ended, CallState::Ended),
        ] {
            assert_eq!(call.apply(event), Ok(true));
            assert_eq!(call.state(), state);
            assert_eq!(call.apply(event), Ok(false));
        }
    }

    #[test]
    fn any_nonterminal_state_can_end_but_cannot_be_revived() {
        for state in [
            CallState::Outgoing,
            CallState::Ringing,
            CallState::Incoming,
            CallState::Connected,
            CallState::Held,
        ] {
            let mut call = CallLifecycle { state };
            assert_eq!(call.apply(CallEvent::Ended), Ok(true));
            for event in [
                CallEvent::Ringing,
                CallEvent::Connected,
                CallEvent::Held,
                CallEvent::Resumed,
            ] {
                assert_eq!(
                    call.apply(event),
                    Err(InvalidState {
                        state: CallState::Ended,
                        event
                    })
                );
                assert_eq!(call.state(), CallState::Ended);
            }
        }
    }

    #[test]
    fn invalid_or_stale_events_leave_the_call_unchanged() {
        for (state, event) in [
            (CallState::Incoming, CallEvent::Ringing),
            (CallState::Outgoing, CallEvent::Held),
            (CallState::Ringing, CallEvent::Resumed),
            (CallState::Connected, CallEvent::Ringing),
            (CallState::Held, CallEvent::Connected),
        ] {
            let mut call = CallLifecycle { state };
            assert_eq!(call.apply(event), Err(InvalidState { state, event }));
            assert_eq!(call.state(), state);
        }
    }
}
