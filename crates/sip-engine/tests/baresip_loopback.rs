use std::{fs, net::UdpSocket, path::Path, process::Stdio, time::Duration};

use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};
use voip_domain::{CallCoordinator, CallError, CallEvent, CallState, EventEffect};
use voip_sip_engine::{
    BaresipCallEvent, BaresipCallEventKind as Kind, BaresipControl, TransportError,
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
    child: Option<Child>,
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
        let log = fs::File::create(self.config.path().join("engine.log")).unwrap();
        let child = Command::new("baresip")
            .args(["-4", "-n", "127.0.0.1", "-c", "-f"])
            .arg(self.config.path())
            .env("DBUS_SESSION_BUS_ADDRESS", &self.address)
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        self.child = Some(child);
        let address = &self.address;
        ready(async || {
            let child = self.child.as_mut().unwrap();
            if let Some(status) = child.try_wait().unwrap() {
                let log = fs::read_to_string(self.config.path().join("engine.log")).unwrap();
                panic!("loopback baresip exited with {status}:\n{log}");
            }
            let control =
                BaresipControl::connect(address, pid, session.into(), Duration::from_millis(500))
                    .await
                    .ok()?;
            control.invoke("reginfo").await.ok()?;
            Some(control)
        })
        .await
    }

    async fn stop(&mut self) {
        let mut child = self.child.take().unwrap();
        assert!(
            timeout(DEADLINE, child.kill())
                .await
                .is_ok_and(|result| result.is_ok())
        );
    }
}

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
fn live_loopback_dial_answer_hangup_and_restart() {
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
            replacement.invoke("hangup").await.unwrap();
            let closed = event(&mut replacement, Kind::Lifecycle(CallEvent::Ended)).await;
            assert!(matches!(
                fresh.apply(&closed.key, CallEvent::Ended),
                Ok(EventEffect::Ended(_))
            ));
            alice.stop().await;
            bob.stop().await;
        });
}
