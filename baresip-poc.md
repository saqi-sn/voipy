# Milestone 1: baresip proof-of-concept evidence

**Status: in progress.** Package inventory, private D-Bus startup/restart, basic loopback calling, and one answered provider call in each direction are verified on the CachyOS build. The outbound call opened Bluetooth headset playback and capture through PulseAudio on PipeWire; the tester confirmed speech was audible in both directions. The loopback test used temporary, credential-free accounts. The provider call used the host's installed packages and did not enable recording.

## Observations

| Capability | Result | Evidence |
| --- | --- | --- |
| Arch package inventory | Verified in local repository metadata | `extra/baresip` `4.6.0-4` lists `ctrl_dbus.so`, `ctrl_tcp.so`, `pipewire.so`, `pulse.so`, and `sndfile.so`. The Arch binary was not run. |
| CachyOS package inventory | Verified in archive | `cachyos-extra-v4/baresip` `4.6.0-4.1`, `x86_64_v4`, contains the same five modules. The archive matched the local sync database SHA-256 and its detached signature verified with the local pacman keyring. |
| Host audio services | Verified | CachyOS host with PipeWire and `pipewire-pulse` `1:1.6.12-1`, WirePlumber `0.5.19-1.1`. `pactl info` reported PulseAudio on PipeWire. The outbound provider test used PulseAudio on PipeWire; the native PipeWire module has not been tested in a call. |
| Host desktop services | Verified presence only | Noctalia's notification server advertised `actions` and `activation-token`; the session bus also listed Secret Service and the systemd user manager. Notification delivery/action fallback and keyring access are untested. |
| Engine runtime and D-Bus | Verified for startup, query, and restart | Both packages downloaded successfully on retry; their SHA-256 hashes matched the local sync database and detached signatures verified against the local pacman keyring. On two launches using the same private bus, introspection matched `.invoke s → s`, `.event sss`, and `.message ssss`. `reginfo` reported zero user agents. Both processes exited with status 0 on SIGTERM and released the name; restart acquired a new unique owner. Call events were also exercised in the loopback test below. Access isolation beyond private-bus use is untested. |
| Rust adapter transport | Mock service and installed baresip loopback verified | The mock test covers process-ID checks, invocation, timeouts, sender filtering, and owner replacement. The live test used two test-managed baresip children on separate Unix session buses and verified dial, answer, hangup, and restart. A production supervisor and bus access policy remain untested. |
| Engine audio modules | Pulse streams verified in a provider call; native PipeWire initialized | Native PipeWire connected (headers 1.6.11, runtime 1.6.12), and Pulse initialized. Both registered an audio source and player. Pulse opened uncorked playback and capture streams using the configured Bluetooth headset. The tester confirmed speech was audible in both directions; hotplug remains untested. |
| Manual recording with stock `sndfile` | Unsupported by the inspected upstream module | The version-pinned source registers an audio filter that writes separate encoder and decoder WAV files as frames arrive. It exposes no manual start/stop command. Package runtime behavior, other recording approaches, and failure handling still need testing. Do not load this module in ordinary calling as a substitute for manual recording. |
| Loopback calling and synthetic media | Verified as detailed below | Two local peers dialed, answered, exchanged PCMU RTP, held/resumed, sent DTMF, hung up, and declined a second call. The test only checked mute command acknowledgement, not sample suppression. No physical audio device was used. |
| Provider registration | Verified on three runs | The dedicated test account emitted `REGISTER_OK` on the VPN in the registration-only, outbound-call, and incoming-call tests, using the verified CachyOS build with no outbound proxy. The temporary engines exited with status 0. Registration refresh and registrar acknowledgement of unregister were not tested. |
| Provider calls and credential integration | One connected call verified in each direction | The dedicated test account registered over `tun0`. One authorized outbound call reached `CALL_PROGRESS`, `CALL_RTPESTAB`, `CALL_ESTABLISHED`, and `CALL_CLOSED`. The engine reported PCMU transmit and receive pipelines and 741 transmitted packets at the sample point. Both PulseAudio streams were uncorked, and the tester confirmed speech was audible in both directions. Receive packet counts were not captured. The incoming call connected and ended as described below. Production Secret Service integration remains unverified. |

## Control interface findings from upstream v4.6.0

The [interface definition](https://github.com/baresip/baresip/blob/v4.6.0/modules/ctrl_dbus/com.github.Baresip.xml) and [module implementation](https://github.com/baresip/baresip/blob/v4.6.0/modules/ctrl_dbus/ctrl_dbus.c) specify bus name and interface `com.github.Baresip`, object path `/baresip`, `invoke(s) → s`, `event(sss)` with a JSON payload, and `message(ssss)`. Explicitly set `ctrl_dbus_use session` for the private session-bus test; the module otherwise selects the system bus.

`invoke` returns command text, not a typed operation result. The adapter must reconcile command replies with events or state queries; a successful D-Bus reply alone does not establish that a call operation succeeded. The Rust adapter now has a transport that connects only to a supplied Unix-bus address, checks the expected service process ID, pins its proxy and event stream to the unique owner, filters signals from other senders, and bounds method-call timeouts. A private `dbus-run-session` integration test with a mock service verified wrong-PID rejection, command invocation, timeout, signal filtering, and owner replacement; the old connection did not follow the replacement. This test does not exercise baresip itself, prove isolation of a child bus, or test supervisor/process lifecycle. The public desktop session bus is not the proposed engine-control boundary; the supervisor must provide and protect a private bus address.

The [stock recording source](https://github.com/baresip/baresip/blob/v4.6.0/modules/sndfile/sndfile.c) also incorporates peer identifiers into output filenames. Do not use those filenames in diagnostic exports. Keep manual recording as a gate: validate another approach or explicitly revise scope; do not treat automatic dumping as a pass.

## Reproduce the smoke test

1. Use `pacman -Si baresip`, `pacman -Fl extra/baresip`, and `pacman -Sp --print-format %l cachyos-extra-v4/baresip` to identify the current artifacts. Obtain matching baresip and `libre.so.41` packages, verify checksums and signatures against system package metadata/keyring, then extract to a temporary directory. Recheck versions when changing mirrors. This does not require installing packages.
2. Use a private temporary config with an empty `accounts` file, the absolute extracted `module_path`, `sip_listen 127.0.0.1:0`, `ctrl_dbus_use session`, and `module_app ctrl_dbus.so`, `module_app menu.so`, `module pipewire.so`, `module pulse.so`, and `module g711.so`. Leave recording and external provider accounts disabled. Use the extracted library directory for the test process only. Run the engine with `-4 -f` pointing at the temporary config, under `dbus-run-session`, with a bounded lifetime.
3. From a second process on that same private bus, run `busctl --user --timeout=2 introspect com.github.Baresip /baresip com.github.Baresip` and `busctl --user --timeout=2 call com.github.Baresip /baresip com.github.Baresip invoke s reginfo`. Expect a zero-user-agent response. Send SIGTERM, verify a zero exit status and that `NameHasOwner` reports false, then repeat on the same bus and check that `GetNameOwner` returns a different unique owner.

## Loopback call evidence

Run two copies of the verified build with separate private D-Bus buses and private temporary config directories. Give each a different `sip_listen 127.0.0.1:<port>` and a corresponding `<sip:alice@127.0.0.1:<port>>` or `<sip:bob@127.0.0.1:<port>>` account with `regint=0`, `answermode=manual`, `audio_codecs=PCMU/8000/1`, and `dtmfmode=rtpevent`. Load `account.so`, `menu.so`, `ctrl_dbus.so`, `g711.so`, `ausine.so`, and `aubridge.so`. Use `ausine,440` and `ausine,660` as audio sources and `aubridge,silent` as the player/alert sink. Disable ring tones. Start both with `-4 -n 127.0.0.1`: without the explicit address, the initial dial returned `no laddr for 127.0.0.1` before signaling.

Monitor `com.github.Baresip.event` before issuing commands via `invoke`. Observed results:

| Flow | Verified observation |
| --- | --- |
| `dial <loopback URI>` and `accept` | Caller emitted `CALL_OUTGOING` and `CALL_RINGING`; callee emitted `CALL_INCOMING`; both emitted `CALL_ESTABLISHED`. A stable `id` correlated the events, and both peers reported the same ID for this call. |
| Synthetic RTP | Both peers emitted `CALL_RTPESTAB`; `audio_debug` showed PCMU encode/decode and received packets on both peers. This does not establish physical-device audio quality. |
| `mute yes` and `mute no` | Acknowledged as muted and unmuted. The test did not inspect samples. |
| `hold` and `resume` | Peer emitted `CALL_HOLD`/`CALL_RESUME` and received SDP offers with `remoteaudiodir` `recvonly`/`sendrecv`. The caller received SDP answers. Wait for the prior offer/answer to finish before sending the next control; an immediate resume returned an empty response but did not produce the expected exchange. |
| `sndcode 5` | Peer emitted `CALL_DTMF_START` with `param` `5`, followed by `CALL_DTMF_END`. |
| `hangup` on an established call | Both peers emitted `CALL_CLOSED` for the same ID. Raw reasons differed by side and did not by themselves describe the completed call outcome. |
| `hangup` on the pending incoming call | Both peers closed, and the caller observed `486 Busy Here`. A separate negative probe, `hangup 486 Busy Here`, interpreted `486` as a call ID, returned `call 486 not found` inside a successful D-Bus method reply, and did not close the call. This probe caused the final harness invocation to exit nonzero after the positive checks. |

## Rust adapter transport test

Run `dbus-run-session -- cargo test -p voip-sip-engine --test private_bus --offline -- --ignored` to exercise the mock-service transport test on a newly created session bus. The test checks process-ID validation, D-Bus invocation and timeout behavior, unique-owner sender filtering, and that a connection pinned to an exited service does not follow a replacement owner. It does not start baresip or place calls.

Run `cargo test -p voip-sip-engine --test baresip_loopback --offline -- --ignored` to exercise the installed engine. This passed on CachyOS baresip `4.6.0-4.1`: the harness started two children on separate Unix session buses in temporary directories, dialed a loopback SIP URI, bound the outgoing call ID, answered, and observed both peers end the call. It then killed and restarted the caller on the same bus, verified that the old transport could not invoke commands on the new owner, and verified that the coordinator rejected an old-session event during a new dial. The harness used synthetic audio sources and no provider credentials, recording, or external calls. This does not verify production process supervision, bus access policy, or physical audio.

## Provider registration and next tests

The registrar resolved over IPv4 and its route selected `tun0`. The registration-only engine used the VPN source address, a private D-Bus bus, and a temporary runtime directory with a mode `0600` account file copied from the user-provided private directory. The harness reported only the registration event type and exit status, then removed the temporary copy. The original local file was left untouched. No account identifiers, credentials, or protocol traces are retained in this report.

The outbound provider test used installed CachyOS `baresip` `4.6.0-4.1` and `libre` `4.6.0-2.1`, a temporary private configuration, and a private D-Bus session. Baresip exited with status 0 and the temporary configuration was removed. No call recording, destination number, or raw SIP trace is retained in this report.

The incoming provider test registered over `tun0` and observed `CALL_INCOMING`, `CALL_ESTABLISHED`, `CALL_RTPESTAB`, and `CALL_CLOSED`. The harness answered through the private D-Bus control interface and used PulseAudio on PipeWire with the built-in audio devices. The engine exited with status 0. No recording was enabled.

The harness detected the expected acknowledgement for `mute yes`, but did not detect the expected `unmuted` text for `mute no`. The raw command output was not retained, so this does not establish whether the unmute action succeeded. Incoming-call audibility and the mute/unmute sequence still need explicit listening confirmation. Registration refresh also remains untested. Use only synthetic or consented material for recording tests.

**Gate decision:** not passed. No daemon or GTK implementation should rely on unverified engine behavior.
