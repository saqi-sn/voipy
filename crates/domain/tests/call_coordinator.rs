use voip_domain::{CallCoordinator, CallError, CallEvent, CallState, EngineCallKey, EventEffect};

fn key(session: &str, call: &str) -> EngineCallKey {
    EngineCallKey {
        session_id: session.into(),
        call_id: call.into(),
    }
}

#[test]
fn pending_dial_owns_the_slot_before_an_engine_id_exists() {
    let mut calls = CallCoordinator::new("current".into());
    let incoming = key("current", "incoming");
    calls.reserve_outgoing(1).unwrap();
    assert_eq!(calls.reserve_outgoing(2), Err(CallError::Busy));
    assert_eq!(
        calls.admit_incoming(3, incoming.clone()),
        Err(CallError::Busy)
    );
    assert_eq!(calls.abort_outgoing(2), Err(CallError::UnknownCall));
    assert_eq!(calls.abort_outgoing(1).unwrap().state(), CallState::Ended);
    assert_eq!(calls.admit_incoming(3, incoming.clone()), Ok(false));
    assert_eq!(
        calls.apply(&incoming, CallEvent::Ended),
        Ok(EventEffect::Unchanged)
    );
    assert_eq!(calls.admit_incoming(4, key("current", "new")), Ok(true));
}

#[test]
fn events_are_never_applied_to_an_unbound_or_mismatched_call() {
    let mut calls = CallCoordinator::new("current".into());
    let bound = key("current", "reused");
    calls.reserve_outgoing(1).unwrap();
    assert_eq!(
        calls.apply(&bound, CallEvent::Connected),
        Err(CallError::UnknownCall)
    );
    assert_eq!(
        calls.bind_outgoing(2, bound.clone()),
        Err(CallError::UnknownCall)
    );
    calls.bind_outgoing(1, bound.clone()).unwrap();
    calls.bind_outgoing(1, bound.clone()).unwrap();
    assert_eq!(calls.abort_outgoing(1), Err(CallError::ConflictingBinding));
    assert_eq!(
        calls.bind_outgoing(1, key("current", "other")),
        Err(CallError::ConflictingBinding)
    );
    assert_eq!(
        calls.apply(&key("old", "reused"), CallEvent::Ended),
        Err(CallError::WrongSession)
    );
    assert_eq!(
        calls.apply(&key("current", "other"), CallEvent::Ended),
        Err(CallError::UnknownCall)
    );
    assert_eq!(calls.active().unwrap().state(), CallState::Outgoing);
    assert_eq!(
        calls.apply(&bound, CallEvent::Connected),
        Ok(EventEffect::Changed(CallState::Connected))
    );
}

#[test]
fn duplicates_do_not_admit_or_complete_a_call_twice() {
    let mut calls = CallCoordinator::new("current".into());
    let incoming = key("current", "incoming");
    assert_eq!(calls.admit_incoming(1, incoming.clone()), Ok(true));
    assert_eq!(calls.admit_incoming(2, incoming.clone()), Ok(false));
    let EventEffect::Ended(ended) = calls.apply(&incoming, CallEvent::Ended).unwrap() else {
        panic!("first terminal event should return the ended call");
    };
    assert_eq!(ended.id(), 1);
    assert_eq!(ended.state(), CallState::Ended);
    assert!(calls.active().is_none());
    assert_eq!(calls.admit_incoming(3, incoming.clone()), Ok(false));
    calls.reserve_outgoing(4).unwrap();
    assert_eq!(
        calls.bind_outgoing(4, incoming.clone()),
        Err(CallError::ConflictingBinding)
    );
    for event in [CallEvent::Ended, CallEvent::Connected] {
        assert_eq!(calls.apply(&incoming, event), Ok(EventEffect::Unchanged));
    }
    assert_eq!(calls.active().unwrap().id(), 4);
}

#[test]
fn engine_exit_returns_interrupted_call_and_new_session_can_reuse_engine_id() {
    let old_key = key("old", "reused");
    let mut old = CallCoordinator::new("old".into());
    old.admit_incoming(1, old_key.clone()).unwrap();
    let interrupted = old.engine_exited().unwrap();
    assert_eq!(interrupted.state(), CallState::Ended);
    assert_eq!(interrupted.engine_key(), Some(&old_key));

    let mut new = CallCoordinator::new("new".into());
    let new_key = key("new", "reused");
    assert_eq!(new.admit_incoming(2, new_key.clone()), Ok(true));
    assert_eq!(
        new.apply(&old_key, CallEvent::Ended),
        Err(CallError::WrongSession)
    );
    assert_eq!(
        new.apply(&new_key, CallEvent::Connected),
        Ok(EventEffect::Changed(CallState::Connected))
    );
}
