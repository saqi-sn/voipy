use std::{
    fs, net::UdpSocket, os::unix::process::ExitStatusExt, path::Path, process::Stdio,
    time::Duration,
};

use rustix::process::{Pid, Signal, kill_process};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};
use voip_domain::{CallCoordinator, CallError, CallEvent, CallState, EventEffect};
use voip_sip_engine::{
    BaresipCallEvent, BaresipCallEventKind as Kind, BaresipControl, BaresipProcess, ProcessError,
    TransportError,
};

const DEADLINE: Duration = Duration::from_secs(5);

async fn ready<T>(mut probe: impl AsyncFnMut() -> Option<T>) -> T {
    timeout(DEADLINE, async {
        loop {
            if let Some(value) = probe().await {
                return value;
            }
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("loopback endpoint did not become ready")
}

struct Peer {
    config: tempfile::TempDir,
    address: String,
    _bus: Child,
    child: Option<BaresipProcess>,
}

impl Peer {
    async fn new(name: &str, port: u16, frequency: u16) -> Self {
        let config = tempfile::tempdir().unwrap();
        let directory = config.path();
        fs::write(
            directory.join("config"),
            format!(
                "\
module_path /usr/lib/baresip/modules
sip_listen 127.0.0.1:{port}
ctrl_dbus_use session
audio_source ausine,{frequency}
audio_player aubridge,silent
audio_alert aubridge,silent
module g711.so
module ausine.so
module aubridge.so
module_app account.so
module_app menu.so
module_app ctrl_dbus.so
"
            ),
        )
        .unwrap();
        fs::write(directory.join("accounts"), format!("<sip:{name}@127.0.0.1:{port}>;regint=0;answermode=manual;audio_codecs=PCMU/8000/1\n")).unwrap();
        let socket = directory.join("bus");
        let address = format!("unix:path={}", socket.display());
        let bus = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--address", &address])
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        ready(async || socket.exists().then_some(())).await;
        Self {
            config,
            address,
            _bus: bus,
            child: None,
        }
    }

    async fn start(&mut self, session: &str) -> BaresipControl {
        assert!(self.child.is_none());
        let (child, control) = BaresipProcess::start(
            self.config.path(),
            &self.address,
            std::net::Ipv4Addr::LOCALHOST,
            session.into(),
            DEADLINE,
            DEADLINE,
        )
        .await
        .unwrap();
        self.child = Some(child);
        control
    }

    async fn crash(&mut self) {
        let address: zbus::Address = self.address.parse().unwrap();
        let conn = zbus::connection::Builder::address(address)
            .build()
            .await
            .unwrap();
        let bus = zbus::fdo::DBusProxy::new(&conn).await.unwrap();
        let owner = bus
            .get_name_owner("com.github.Baresip".try_into().unwrap())
            .await
            .unwrap();
        let pid = bus
            .get_connection_unix_process_id(owner.as_ref().into())
            .await
            .unwrap();
        kill_process(
            Pid::from_raw(i32::try_from(pid).unwrap()).unwrap(),
            Signal::KILL,
        )
        .unwrap();
        let mut child = self.child.take().unwrap();
        let status = timeout(DEADLINE, child.wait()).await.unwrap().unwrap();
        assert_eq!(status.signal(), Some(Signal::KILL.as_raw()));
    }

    async fn stop(&mut self) {
        let child = self.child.take().unwrap();
        let status = timeout(DEADLINE * 2, child.shutdown(DEADLINE))
            .await
            .unwrap()
            .unwrap();
        assert!(
            status.success(),
            "baresip did not shut down cleanly: {status}"
        );
    }
}

#[path = "recording_poc/mod.rs"]
mod recording_poc;

async fn event(control: &mut BaresipControl, kind: Kind) -> BaresipCallEvent {
    timeout(DEADLINE, async {
        loop {
            let event = control.next_call_event().await.unwrap();
            if event.kind == kind {
                return event;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("did not receive {kind:?}"))
}

#[test]
#[ignore = "requires installed baresip and its CachyOS/Arch modules plus dbus-daemon"]
fn live_loopback_call_lifecycle_and_engine_recovery() {
    assert!(Path::new("/usr/lib/baresip/modules/ctrl_dbus.so").exists());
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let ports = [
                UdpSocket::bind("127.0.0.1:0").unwrap(),
                UdpSocket::bind("127.0.0.1:0").unwrap(),
            ];
            let [alice_port, bob_port] = ports
                .each_ref()
                .map(|socket| socket.local_addr().unwrap().port());
            let mut alice = Peer::new("alice", alice_port, 440).await;
            let mut bob = Peer::new("bob", bob_port, 660).await;
            drop(ports);
            let missing_bus = format!(
                "unix:path={}",
                alice.config.path().join("missing-bus").display()
            );
            let failed = BaresipProcess::start(
                alice.config.path(),
                &missing_bus,
                std::net::Ipv4Addr::LOCALHOST,
                "not-ready".into(),
                Duration::from_millis(200),
                DEADLINE,
            )
            .await;
            assert!(matches!(failed, Err(ProcessError::StartupTimeout)));
            let mut caller = alice.start("alice-1").await;
            let mut callee = bob.start("bob-1").await;

            let mut outgoing = CallCoordinator::new("alice-1".into());
            let mut incoming = CallCoordinator::new("bob-1".into());
            outgoing.reserve_outgoing(1).unwrap();
            caller
                .invoke(&format!("dial sip:bob@127.0.0.1:{bob_port}"))
                .await
                .unwrap();
            let dialed = event(&mut caller, Kind::Outgoing).await;
            let rang = event(&mut callee, Kind::Incoming).await;
            outgoing.bind_outgoing(1, dialed.key.clone()).unwrap();
            assert_eq!(incoming.admit_incoming(2, rang.key.clone()), Ok(true));
            assert_eq!(dialed.key.call_id, rang.key.call_id);
            assert_ne!(dialed.key.session_id, rang.key.session_id);
            callee.invoke("accept").await.unwrap();
            for (control, calls) in [(&mut caller, &mut outgoing), (&mut callee, &mut incoming)] {
                let accepted = event(control, Kind::Lifecycle(CallEvent::Connected)).await;
                assert_eq!(
                    calls.apply(&accepted.key, CallEvent::Connected),
                    Ok(EventEffect::Changed(CallState::Connected))
                );
            }
            caller.invoke("hangup").await.unwrap();
            for (control, calls) in [(&mut caller, &mut outgoing), (&mut callee, &mut incoming)] {
                let closed = event(control, Kind::Lifecycle(CallEvent::Ended)).await;
                assert!(matches!(
                    calls.apply(&closed.key, CallEvent::Ended),
                    Ok(EventEffect::Ended(_))
                ));
                assert!(calls.active().is_none());
            }

            alice.stop().await;
            let mut replacement = alice.start("alice-2").await;
            assert_eq!(caller.invoke("reginfo").await, Err(TransportError::Bus));
            let mut fresh = CallCoordinator::new("alice-2".into());
            fresh.reserve_outgoing(3).unwrap();
            replacement
                .invoke(&format!("dial sip:bob@127.0.0.1:{bob_port}"))
                .await
                .unwrap();
            let new_dial = event(&mut replacement, Kind::Outgoing).await;
            fresh.bind_outgoing(3, new_dial.key.clone()).unwrap();
            assert_eq!(
                fresh.apply(&dialed.key, CallEvent::Ended),
                Err(CallError::WrongSession)
            );
            assert_eq!(fresh.active().unwrap().engine_key(), Some(&new_dial.key));
            let ringing = event(&mut callee, Kind::Incoming).await;
            assert_eq!(ringing.key.call_id, new_dial.key.call_id);
            assert_eq!(incoming.admit_incoming(4, ringing.key.clone()), Ok(true));
            callee.invoke("hangup").await.unwrap();
            for (control, calls, expected_key) in [
                (&mut replacement, &mut fresh, &new_dial.key),
                (&mut callee, &mut incoming, &ringing.key),
            ] {
                let closed = event(control, Kind::Lifecycle(CallEvent::Ended)).await;
                assert_eq!(&closed.key, expected_key);
                assert!(matches!(
                    calls.apply(&closed.key, CallEvent::Ended),
                    Ok(EventEffect::Ended(_))
                ));
                assert!(calls.active().is_none());
            }
            fresh.reserve_outgoing(5).unwrap();
            replacement
                .invoke(&format!("dial sip:bob@127.0.0.1:{bob_port}"))
                .await
                .unwrap();
            let interrupted = event(&mut replacement, Kind::Outgoing).await;
            fresh.bind_outgoing(5, interrupted.key.clone()).unwrap();
            let remote = event(&mut callee, Kind::Incoming).await;
            assert_eq!(remote.key.call_id, interrupted.key.call_id);
            assert_eq!(incoming.admit_incoming(6, remote.key.clone()), Ok(true));
            callee.invoke("accept").await.unwrap();
            for (control, calls) in [(&mut replacement, &mut fresh), (&mut callee, &mut incoming)] {
                let connected = event(control, Kind::Lifecycle(CallEvent::Connected)).await;
                assert_eq!(
                    calls.apply(&connected.key, CallEvent::Connected),
                    Ok(EventEffect::Changed(CallState::Connected))
                );
            }

            timeout(DEADLINE, alice.crash()).await.unwrap();
            let ended = fresh.engine_exited().unwrap();
            assert_eq!(ended.id(), 5);
            assert_eq!(ended.engine_key(), Some(&interrupted.key));
            assert_eq!(ended.state(), CallState::Ended);

            let recovered = alice.start("alice-3").await;
            assert!(recovered.invoke("reginfo").await.is_ok());
            assert_eq!(
                replacement.invoke("reginfo").await,
                Err(TransportError::Bus)
            );

            // The surviving peer may still hold the dialog after an abrupt exit.
            callee.invoke("hangup").await.unwrap();
            let closed = event(&mut callee, Kind::Lifecycle(CallEvent::Ended)).await;
            assert_eq!(closed.key, remote.key);
            assert!(matches!(
                incoming.apply(&closed.key, CallEvent::Ended),
                Ok(EventEffect::Ended(_))
            ));
            alice.stop().await;
            bob.stop().await;
        });
}
