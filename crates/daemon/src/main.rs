use std::{collections::HashMap, sync::Mutex};

use serde::{Deserialize, Serialize};
use uuid::Uuid;
use voip_domain::{CallCoordinator, CallEvent, CallState, EngineCallKey, TrackedCall};
use zbus::{connection::Builder, zvariant::Type};

const NAME: &str = "io.github.voipy.Voipy";
const PATH: &str = "/io/github/voipy/Voipy";
const REQUEST_LIMIT: usize = 1024;

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "io.github.voipy.Voipy.Preview1.Error")]
enum PreviewError {
    InvalidInput(String),
    InvalidState(String),
    Conflict(String),
    Busy(String),
    RequestLimit(String),
    #[zbus(error)]
    ZBus(zbus::Error),
}

#[derive(Debug, Deserialize, Serialize, Type)]
struct Snapshot {
    instance_id: String,
    revision: u64,
    active_calls: Vec<(String, String)>,
}

#[derive(PartialEq, Eq)]
enum CallRequest {
    Dial(String),
    SimulateIncoming,
}

struct Preview {
    instance_id: String,
    revision: u64,
    calls: CallCoordinator,
    requests: HashMap<Uuid, (CallRequest, Uuid)>,
}

impl Preview {
    fn new() -> Self {
        let instance_id = Uuid::new_v4().to_string();
        Self {
            calls: CallCoordinator::new(instance_id.clone()),
            instance_id,
            revision: 0,
            requests: HashMap::new(),
        }
    }

    fn request_call(
        &mut self,
        request_id: Uuid,
        request: CallRequest,
    ) -> Result<String, PreviewError> {
        if let Some((original, id)) = self.requests.get(&request_id) {
            return if *original == request {
                Ok(id.to_string())
            } else {
                Err(PreviewError::Conflict(
                    "request ID already used for a different action or number".into(),
                ))
            };
        }
        if self.requests.len() == REQUEST_LIMIT {
            return Err(PreviewError::RequestLimit(
                "preview request limit reached".into(),
            ));
        }
        if self.calls.active().is_some() {
            return Err(PreviewError::Busy(
                "another call is already in progress".into(),
            ));
        }
        let id = Uuid::new_v4();
        let key = EngineCallKey {
            session_id: self.instance_id.clone(),
            call_id: id.to_string(),
        };
        match &request {
            CallRequest::Dial(_) => {
                self.calls
                    .reserve_outgoing(id.as_u128())
                    .expect("call slot is free");
                self.calls
                    .bind_outgoing(id.as_u128(), key.clone())
                    .expect("new fake call binds to its reservation");
                self.calls
                    .apply(&key, CallEvent::Connected)
                    .expect("fake call connects from outgoing");
            }
            CallRequest::SimulateIncoming => {
                self.calls
                    .admit_incoming(id.as_u128(), key)
                    .expect("call slot is free");
            }
        }
        self.requests.insert(request_id, (request, id));
        self.revision += 1;
        Ok(id.to_string())
    }

    fn transition(
        &mut self,
        id: Uuid,
        can_apply: impl FnOnce(&TrackedCall) -> bool,
        event: CallEvent,
    ) -> Result<(), PreviewError> {
        let key = self
            .calls
            .active()
            .filter(|call| call.id() == id.as_u128())
            .filter(|call| can_apply(call))
            .and_then(|call| call.engine_key().cloned())
            .ok_or_else(|| {
                PreviewError::InvalidState(
                    "call is not active or does not accept this action".into(),
                )
            })?;
        self.calls
            .apply(&key, event)
            .expect("validated fake call transition");
        self.revision += 1;
        Ok(())
    }
}

// Commands and the fake engine's synchronous events commit as one state change.
struct PreviewService(Mutex<Preview>);

#[zbus::interface(name = "io.github.voipy.Voipy.Preview1")]
impl PreviewService {
    fn get_snapshot(&self) -> (Snapshot,) {
        let state = self.0.lock().unwrap();
        (Snapshot {
            instance_id: state.instance_id.clone(),
            revision: state.revision,
            active_calls: state
                .calls
                .active()
                .into_iter()
                .map(|call| {
                    let label = match call.state() {
                        CallState::Outgoing => "outgoing",
                        CallState::Ringing => "ringing",
                        CallState::Incoming => "incoming",
                        CallState::Connected => "connected",
                        CallState::Held => "held",
                        CallState::Ended => "ended",
                    };
                    (Uuid::from_u128(call.id()).to_string(), label.into())
                })
                .collect(),
        },)
    }

    fn dial(&self, request_id: &str, number: &str) -> Result<String, PreviewError> {
        let request_id = parse_id(request_id)?;
        let digits = number.strip_prefix('+').unwrap_or(number);
        if digits.is_empty()
            || digits.len() > 32
            || !digits.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(PreviewError::InvalidInput(
                "expected 1–32 digits with an optional leading +".into(),
            ));
        }
        self.0
            .lock()
            .unwrap()
            .request_call(request_id, CallRequest::Dial(number.into()))
    }

    fn simulate_incoming(&self, request_id: &str) -> Result<String, PreviewError> {
        let request_id = parse_id(request_id)?;
        self.0
            .lock()
            .unwrap()
            .request_call(request_id, CallRequest::SimulateIncoming)
    }

    fn answer(&self, call_id: &str) -> Result<(), PreviewError> {
        let id = parse_id(call_id)?;
        self.0.lock().unwrap().transition(
            id,
            |call| call.state() == CallState::Incoming,
            CallEvent::Connected,
        )
    }

    fn decline(&self, call_id: &str) -> Result<(), PreviewError> {
        let id = parse_id(call_id)?;
        self.0.lock().unwrap().transition(
            id,
            |call| call.state() == CallState::Incoming,
            CallEvent::Ended,
        )
    }

    fn hangup(&self, call_id: &str) -> Result<(), PreviewError> {
        let id = parse_id(call_id)?;
        self.0.lock().unwrap().transition(
            id,
            |call| call.state() != CallState::Incoming,
            CallEvent::Ended,
        )
    }
}

fn parse_id(id: &str) -> Result<Uuid, PreviewError> {
    Uuid::parse_str(id).map_err(|_| PreviewError::InvalidInput("expected a UUID".into()))
}

async fn serve(builder: Builder<'_>) -> zbus::Result<zbus::Connection> {
    builder
        .serve_at(PATH, PreviewService(Mutex::new(Preview::new())))
        .name(NAME)
        .build()
        .await
}

fn main() -> zbus::Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let _service = serve(Builder::session()).await?;
            eprintln!("Voipy preview ready (simulated calls only)");
            std::future::pending().await
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a private session bus via dbus-run-session"]
    fn client_can_dial_reconcile_and_hang_up() {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let _service = serve(Builder::session()).await.unwrap();
            let client = zbus::Connection::session().await.unwrap();
            let proxy = zbus::Proxy::new(&client, NAME, PATH, "io.github.voipy.Voipy.Preview1").await.unwrap();
            let (initial,): (Snapshot,) = proxy.call("GetSnapshot", &()).await.unwrap();
            assert!(initial.active_calls.is_empty());
            assert_eq!(initial.revision, 0);

            let request = Uuid::new_v4().to_string();
            let id: String = proxy.call("Dial", &(&request, "1234")).await.unwrap();
            let retry: String = proxy.call("Dial", &(&request, "1234")).await.unwrap();
            assert_eq!(retry, id);
            let (active,): (Snapshot,) = proxy.call("GetSnapshot", &()).await.unwrap();
            assert_eq!(active.instance_id, initial.instance_id);
            assert_eq!(active.revision, 1);
            assert_eq!(active.active_calls, [(id.clone(), "connected".into())]);

            let other = Uuid::new_v4().to_string();
            for (request_id, number, suffix) in [
                (&request, "5678", "Conflict"),
                (&other, "5678", "Busy"),
                (&other, "bad number", "InvalidInput"),
            ] {
                let error = proxy.call::<_, _, String>("Dial", &(request_id, number)).await.unwrap_err();
                assert!(matches!(error, zbus::Error::MethodError(name, _, _) if name.as_str() == format!("io.github.voipy.Voipy.Preview1.Error.{suffix}")));
            }
            let error = proxy.call::<_, _, ()>("Hangup", &(&other,)).await.unwrap_err();
            assert!(matches!(error, zbus::Error::MethodError(name, _, _) if name.as_str() == "io.github.voipy.Voipy.Preview1.Error.InvalidState"));
            proxy.call::<_, _, ()>("Hangup", &(&id,)).await.unwrap();
            let retry: String = proxy.call("Dial", &(&request, "1234")).await.unwrap();
            assert_eq!(retry, id);
            let (ended,): (Snapshot,) = proxy.call("GetSnapshot", &()).await.unwrap();
            assert_eq!(ended.revision, 2);
            assert!(ended.active_calls.is_empty());

            let incoming_request = Uuid::new_v4().to_string();
            let incoming: String = proxy.call("SimulateIncoming", &(&incoming_request,)).await.unwrap();
            let (ringing,): (Snapshot,) = proxy.call("GetSnapshot", &()).await.unwrap();
            assert_eq!(ringing.revision, 3);
            assert_eq!(ringing.active_calls, [(incoming.clone(), "incoming".into())]);
            let duplicate: String = proxy.call("SimulateIncoming", &(&incoming_request,)).await.unwrap();
            assert_eq!(duplicate, incoming);
            for (method, args, suffix) in [
                ("Dial", (&other, "1234"), "Busy"),
                ("Dial", (&incoming_request, "1234"), "Conflict"),
            ] {
                let error = proxy.call::<_, _, String>(method, &args).await.unwrap_err();
                assert!(matches!(error, zbus::Error::MethodError(name, _, _) if name.as_str() == format!("io.github.voipy.Voipy.Preview1.Error.{suffix}")));
            }
            for (method, target) in [("Answer", &id), ("Hangup", &incoming)] {
                let error = proxy.call::<_, _, ()>(method, &(target,)).await.unwrap_err();
                assert!(matches!(error, zbus::Error::MethodError(name, _, _) if name.as_str() == "io.github.voipy.Voipy.Preview1.Error.InvalidState"));
            }
            proxy.call::<_, _, ()>("Answer", &(&incoming,)).await.unwrap();
            let (answered,): (Snapshot,) = proxy.call("GetSnapshot", &()).await.unwrap();
            assert_eq!(answered.revision, 4);
            assert_eq!(answered.active_calls, [(incoming.clone(), "connected".into())]);
            proxy.call::<_, _, ()>("Hangup", &(&incoming,)).await.unwrap();

            let next: String = proxy.call("SimulateIncoming", &(&other,)).await.unwrap();
            proxy.call::<_, _, ()>("Decline", &(&next,)).await.unwrap();
            let duplicate: String = proxy.call("SimulateIncoming", &(&other,)).await.unwrap();
            assert_eq!(duplicate, next);
            let (declined,): (Snapshot,) = proxy.call("GetSnapshot", &()).await.unwrap();
            assert_eq!(declined.revision, 7);
            assert!(declined.active_calls.is_empty());
        });
    }
}
