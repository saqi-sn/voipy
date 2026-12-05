use std::{error::Error, fmt};

use serde::Deserialize;
use voip_domain::{CallEvent, EngineCallKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaresipCallEventKind {
    Incoming,
    Outgoing,
    Progress,
    MediaEstablished,
    // These describe peer events, not confirmation that a local hold or resume completed.
    PeerHold,
    PeerResume,
    Lifecycle(CallEvent),
}

#[derive(PartialEq, Eq)]
pub struct BaresipCallEvent {
    pub key: EngineCallKey,
    pub kind: BaresipCallEventKind,
    pub peer_uri: Option<String>,
}

impl fmt::Debug for BaresipCallEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BaresipCallEvent")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    InvalidPayload,
    SignalMismatch,
    MissingCallId,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidPayload => "invalid baresip call event payload",
            Self::SignalMismatch => "baresip call event does not match its signal header",
            Self::MissingCallId => "baresip call event has no call ID",
        })
    }
}

impl Error for DecodeError {}

#[derive(Deserialize)]
struct Payload {
    class: String,
    #[serde(rename = "type")]
    event_type: String,
    id: Option<String>,
    peeruri: Option<String>,
}

/// Decodes the three arguments of `ctrl_dbus.event` in baresip v4.6.0.
/// The transport must authenticate the sender and supply its engine session ID;
/// neither the payload nor its D-Bus arguments can select a session.
/// Unsupported signals return `Ok(None)` without inspecting their payloads.
pub fn decode_call_event(
    session_id: &str,
    class: &str,
    event_type: &str,
    json: &str,
) -> Result<Option<BaresipCallEvent>, DecodeError> {
    use BaresipCallEventKind::*;
    let kind = match event_type {
        "CALL_INCOMING" => Incoming,
        "CALL_OUTGOING" => Outgoing,
        "CALL_PROGRESS" => Progress,
        "CALL_RTPESTAB" => MediaEstablished,
        "CALL_HOLD" => PeerHold,
        "CALL_RESUME" => PeerResume,
        "CALL_RINGING" => Lifecycle(CallEvent::Ringing),
        "CALL_ESTABLISHED" => Lifecycle(CallEvent::Connected),
        "CALL_CLOSED" => Lifecycle(CallEvent::Ended),
        _ => return Ok(None),
    };
    if class != "call" {
        return Err(DecodeError::SignalMismatch);
    }
    let payload: Payload = serde_json::from_str(json).map_err(|_| DecodeError::InvalidPayload)?;
    if payload.class != class || payload.event_type != event_type {
        return Err(DecodeError::SignalMismatch);
    }
    let call_id = payload
        .id
        .filter(|id| !id.trim().is_empty())
        .ok_or(DecodeError::MissingCallId)?;
    Ok(Some(BaresipCallEvent {
        key: EngineCallKey {
            session_id: session_id.into(),
            call_id,
        },
        kind,
        peer_uri: payload
            .peeruri
            .filter(|_| matches!(kind, Incoming | Outgoing)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use voip_domain::{CallCoordinator, CallState, EventEffect};

    #[test]
    fn outgoing_fixture_drives_the_call_coordinator() {
        let outgoing = decode_call_event("test-session", "call", "CALL_OUTGOING", r#"{
            "class":"call","type":"CALL_OUTGOING","id":"fixture-call",
            "direction":"outgoing","peeruri":"sip:bob@example.test","accountaor":"sip:alice@example.test"
        }"#).unwrap().unwrap();
        assert_eq!(outgoing.kind, BaresipCallEventKind::Outgoing);
        assert_eq!(outgoing.peer_uri.as_deref(), Some("sip:bob@example.test"));
        assert!(!format!("{outgoing:?}").contains("fixture-call"));
        assert!(!format!("{outgoing:?}").contains("example.test"));

        let mut calls = CallCoordinator::new("test-session".into());
        calls.reserve_outgoing(1).unwrap();
        calls.bind_outgoing(1, outgoing.key).unwrap();
        for (event_type, expected) in [
            ("CALL_RINGING", CallState::Ringing),
            ("CALL_ESTABLISHED", CallState::Connected),
            ("CALL_CLOSED", CallState::Ended),
        ] {
            let signal =
                decode_call_event("test-session", "call", event_type, &fixture(event_type))
                    .unwrap()
                    .unwrap();
            let BaresipCallEventKind::Lifecycle(event) = signal.kind else {
                panic!("expected lifecycle event")
            };
            match calls.apply(&signal.key, event).unwrap() {
                EventEffect::Changed(state) => assert_eq!(state, expected),
                EventEffect::Ended(call) => assert_eq!(call.state(), expected),
                EventEffect::Unchanged => panic!("expected a state change"),
            }
        }
        assert!(calls.active().is_none());
    }

    #[test]
    fn progress_media_and_peer_hold_do_not_imply_local_lifecycle_changes() {
        use BaresipCallEventKind::*;
        for (event_type, expected) in [
            ("CALL_INCOMING", Incoming),
            ("CALL_PROGRESS", Progress),
            ("CALL_RTPESTAB", MediaEstablished),
            ("CALL_HOLD", PeerHold),
            ("CALL_RESUME", PeerResume),
        ] {
            let signal =
                decode_call_event("test-session", "call", event_type, &fixture(event_type))
                    .unwrap()
                    .unwrap();
            assert_eq!(signal.kind, expected);
        }
        assert_eq!(
            decode_call_event("test-session", "call", "CALL_DTMF_START", "ignored"),
            Ok(None)
        );
    }

    #[test]
    fn rejects_bad_payloads_without_echoing_their_contents() {
        for (class, payload, expected) in [
            ("call", "not JSON", DecodeError::InvalidPayload),
            (
                "ua",
                r#"{"class":"call","type":"CALL_CLOSED","id":"x"}"#,
                DecodeError::SignalMismatch,
            ),
            (
                "call",
                r#"{"class":"ua","type":"CALL_CLOSED","id":"x"}"#,
                DecodeError::SignalMismatch,
            ),
            (
                "call",
                r#"{"class":"call","type":"CALL_RINGING","id":"x"}"#,
                DecodeError::SignalMismatch,
            ),
            (
                "call",
                r#"{"class":"call","type":"CALL_CLOSED"}"#,
                DecodeError::MissingCallId,
            ),
            (
                "call",
                r#"{"class":"call","type":"CALL_CLOSED","id":"  "}"#,
                DecodeError::MissingCallId,
            ),
            (
                "call",
                r#"{"class":"call","type":"CALL_CLOSED","id":17}"#,
                DecodeError::InvalidPayload,
            ),
        ] {
            assert_eq!(
                decode_call_event("test-session", class, "CALL_CLOSED", payload),
                Err(expected)
            );
        }
    }

    fn fixture(event_type: &str) -> String {
        serde_json::json!({"class":"call", "type":event_type, "id":"fixture-call"}).to_string()
    }
}
