use std::time::Duration;

use voip_domain::CallEvent;
use voip_sip_engine::{BaresipCallEventKind, BaresipControl, TransportError};
use zbus::{Connection, connection::Builder};

const NAME: &str = "com.github.Baresip";
const PATH: &str = "/baresip";
const TIMEOUT: Duration = Duration::from_secs(2);

struct FakeBaresip(&'static str);

#[zbus::interface(name = "com.github.Baresip")]
impl FakeBaresip {
    #[zbus(name = "invoke")]
    async fn invoke(&self, command: &str) -> &str {
        if command == "slow" {
            tokio::time::sleep(TIMEOUT * 3).await;
        }
        self.0
    }
}

async fn service(address: &str, reply: &'static str) -> Connection {
    Builder::address(address)
        .serve_at(PATH, FakeBaresip(reply))
        .name(NAME)
        .build()
        .await
        .unwrap()
}

async fn emit(connection: &Connection, kind: &str, payload: &str) {
    connection
        .emit_signal(None::<&str>, PATH, NAME, "event", &("call", kind, payload))
        .await
        .unwrap();
}

#[test]
#[ignore = "requires a freshly created bus: dbus-run-session -- cargo test -p voip-sip-engine --test private_bus -- --ignored"]
fn private_bus_checks_owner_routes_events_and_does_not_follow_replacements() {
    let address = std::env::var("DBUS_SESSION_BUS_ADDRESS").expect("run under dbus-run-session");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let original = service(&address, "original command output").await;
            let pid = std::process::id();
            assert!(matches!(
                BaresipControl::connect(&address, pid + 1, "wrong".into(), TIMEOUT).await,
                Err(TransportError::UnexpectedOwner)
            ));
            let mut control =
                BaresipControl::connect(&address, pid, "first-session".into(), TIMEOUT)
                    .await
                    .unwrap();
            assert_eq!(
                control.invoke("reginfo").await.unwrap(),
                "original command output"
            );
            assert_eq!(control.invoke("slow").await, Err(TransportError::Timeout));

            let other = Builder::address(address.as_str()).build().await.unwrap();
            emit(
                &other,
                "CALL_CLOSED",
                r#"{"class":"call","type":"CALL_CLOSED","id":"wrong-sender"}"#,
            )
            .await;
            emit(&original, "CALL_LOCAL_SDP", "ignored").await;
            emit(
                &original,
                "CALL_ESTABLISHED",
                r#"{"class":"call","type":"CALL_ESTABLISHED","id":"test-call"}"#,
            )
            .await;
            let event = tokio::time::timeout(TIMEOUT, control.next_call_event())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                event.kind,
                BaresipCallEventKind::Lifecycle(CallEvent::Connected)
            );
            assert_eq!(event.key.session_id, "first-session");
            assert_eq!(event.key.call_id, "test-call");

            original.close().await.unwrap();
            let replacement = service(&address, "replacement command output").await;
            let fresh = BaresipControl::connect(&address, pid, "second-session".into(), TIMEOUT)
                .await
                .unwrap();
            assert_eq!(
                fresh.invoke("reginfo").await.unwrap(),
                "replacement command output"
            );
            assert_eq!(control.invoke("reginfo").await, Err(TransportError::Bus));
            emit(
                &replacement,
                "CALL_CLOSED",
                r#"{"class":"call","type":"CALL_CLOSED","id":"test-call"}"#,
            )
            .await;
            let old_stream =
                tokio::time::timeout(Duration::from_millis(100), control.next_call_event()).await;
            assert!(matches!(
                old_stream,
                Err(_) | Ok(Err(TransportError::StreamClosed))
            ));
        });
}
