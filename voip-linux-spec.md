# Voipy --- Product & Technical Specification

**Application name:** Voipy\
**Status:** Engine proof-of-concept in progress; call domain implementation started\
**Target platform:** Arch Linux first\
**UI:** GTK4 + Relm4\
**Language:** Rust\
**SIP engine:** baresip\
**Media:** Audio-only\
**Database:** SQLite

------------------------------------------------------------------------

## 1. Product goal

Build a reliable, native-feeling Linux VoIP desktop application for
SIP-provider accounts.

The application should work well on Wayland desktops, including Niri,
and integrate with Noctalia where practical without depending on either
desktop environment.

The application owns the user experience, configuration, call history,
contacts, recordings library, notifications, and desktop integration.
baresip is used as the SIP/media engine; the project must not
reimplement SIP, RTP, codecs, or NAT traversal.

### Core principle

**All normal application and telephony settings must be configurable
through the application UI. Users must not need to edit baresip
configuration files, TOML files, environment variables, or systemd unit
files to configure or operate the application.**

Configuration files may exist internally as generated implementation
details, but the application must create, update, validate, and manage
them.

------------------------------------------------------------------------

## 2. V1 scope

### Included

-   Configure one external SIP provider account in the UI. Retain account
    IDs internally; multi-account UI and account priorities are deferred.
-   Register and unregister SIP accounts.
-   Make and receive audio calls.
-   Answer, decline, hang up, mute, hold, and resume calls.
-   Show active-call state and connected-call duration.
-   Send DTMF through an in-call keypad.
-   Call history with incoming, outgoing, missed, and failed calls.
-   Contacts and contact lookup by number or SIP URI.
-   Recording management and playback.
-   Audio input and output device selection.
-   Ringtone and notification settings.
-   `tel:` URL handling.
-   Desktop notifications with answer/decline actions where supported.
-   Background operation while the main window is closed.
-   Start at login setting.
-   Basic CLI for scripting and desktop keybindings.
-   UI-managed diagnostics and log access.

### Explicitly out of scope for V1

-   Video calling.
-   Chat, SMS, and presence.
-   Conference calling.
-   Multiple simultaneous nonterminal calls, including ringing and held calls.
-   Call waiting and multi-account UI.
-   Automatic recording and automatic recording retention/deletion.
-   Built-in PBX/server functionality.
-   Cloud synchronization.
-   Mobile applications.

The internal design should avoid blocking these capabilities forever,
but they must not delay V1.

------------------------------------------------------------------------

## 3. Architecture

Use a Rust Cargo workspace with a GTK application, a background daemon,
a short-lived CLI client, and shared libraries. The daemon additionally
supervises the external baresip process.

``` text
GTK application (voip-gtk)
        |
        | Application D-Bus API
        v
Background daemon (voipd)
        |
        | Baresip control interface
        v
baresip process
        |
        | SIP / RTP / audio
        v
SIP provider
```

### 3.1 `voip-gtk`

Responsibilities:

-   Dialer and number entry.
-   Incoming-call and active-call windows.
-   Contacts.
-   Call history.
-   Recordings library.
-   All application settings.
-   Account setup and editing.
-   Audio-device selection.
-   Diagnostics and log viewer.
-   First-run setup and permission guidance.

The GTK application must not communicate with baresip directly. It
communicates only with `voipd` through the application's D-Bus API.

### 3.2 `voipd`

Responsibilities:

-   Own application state and configuration.
-   Manage SIP accounts.
-   Start, supervise, and restart baresip.
-   Translate baresip events into application domain events.
-   Coordinate calls and enforce call-state transitions.
-   Persist call history and contacts.
-   Manage recording metadata and file lifecycle.
-   Publish the application D-Bus API.
-   Send desktop notifications.
-   Apply settings changes to baresip.
-   Validate settings and report actionable errors.

**V1 process-management decision:** `voipd` should manage baresip as a
child process. This keeps lifecycle management and crash recovery in one
place. Keep the engine adapter isolated so this decision can be changed
later if needed.

### 3.3 baresip

Responsibilities:

-   SIP registration and signaling.
-   SIP call setup and teardown.
-   RTP media transport.
-   Codec negotiation.
-   Audio capture and playback.
-   SIP-level call features supported by the configured provider.

Use baresip's available control interface, preferably its D-Bus control
module, after verifying the exact API and modules shipped by the target
Arch package.

Do not assume every optional baresip module is installed. Detect
required modules at startup and show a useful diagnostic if one is
missing.

------------------------------------------------------------------------

## 4. UI-managed configuration --- mandatory requirement

This is a central product requirement, not a convenience feature.

### 4.1 Settings UX

Every user-facing setting must have:

-   A visible label and explanation.
-   A sensible default.
-   Input validation.
-   A clear indication when a change is saved.
-   An indication when a change requires restarting or reconfiguring the
    SIP engine.
-   A useful error message if the setting cannot be applied.

Settings should be grouped into pages:

1.  Accounts
2.  Audio
3.  Calls
4.  Recording
5.  Notifications
6.  Appearance only when supported preferences exist; follow the desktop
    theme in V1 rather than displaying an empty settings page.
7.  Startup and desktop integration
8.  Advanced
9.  Diagnostics

### 4.2 SIP account settings

The account editor should expose, as applicable:

-   Account display name.
-   SIP username / authentication username.
-   SIP password.
-   SIP domain / registrar.
-   Outbound proxy.
-   SIP transport: UDP, TCP, TLS, where supported.
-   Registration expiry.
-   Registration enabled/disabled.
-   Caller ID / display name.
-   Optional STUN server.
-   Optional outbound proxy settings.
-   The configured account is the default in V1; account priority is deferred.
-   Registration status and last error.

Do not expose obscure baresip directives as raw text in the normal
account editor.

Advanced provider options may be added as typed fields after their
behavior is understood. Do not make a generic raw configuration editor a
requirement for normal use.

### 4.3 Audio settings

Expose:

-   Audio input device.
-   Audio output device.
-   Ringtone output device, if independently supported.
-   Input and output volume controls where supported.
-   Microphone mute state during calls.
-   Echo cancellation / noise suppression options when supported by the
    selected audio path.
-   Audio backend selection only if more than one backend is actually
    supported and tested.
-   Test microphone action.
-   Test speaker action.

Device lists should be discovered dynamically. Handle device removal and
default-device changes while the application is running.

PipeWire is the preferred native audio path. PulseAudio compatibility
through `pipewire-pulse` may be supported as a fallback. Avoid
introducing a second application-level audio pipeline unless required.

### 4.4 Call settings

Expose:

-   Show the single configured SIP account used for calls; account
    selection and priorities are deferred.
-   Auto-answer is deferred in V1; calls require an explicit answer action.
-   Call waiting is disabled in V1. Additional incoming calls are rejected
    as busy while any nonterminal call exists.
-   DTMF mode, where configurable.
-   Preferred caller-ID behavior.
-   Confirmation before ending a call, if desired.
-   Number normalization preferences.
-   Missed-call notification behavior.

Only show settings that the engine/provider can actually honor. Clearly
identify provider-dependent features.

### 4.5 Recording settings

Expose:

-   Recording enabled/disabled.
-   Recording mode: manual only in V1; automatic recording is deferred.
-   Recording format supported by the engine.
-   Recording storage directory.
-   Storage usage and available disk space.
-   Manual deletion only in V1; automatic retention is deferred.
-   Open recordings folder.
-   Play, rename, and delete recordings.
-   Recording status during a call.

Recording must be visibly indicated during a call and must never start
without an explicit user action. Manual start/stop is a V1 release
requirement, subject to the engine proof-of-concept gate.

Recording behavior must be designed around applicable consent and local
recording laws. In Germany and other jurisdictions, recording a
conversation may require consent from all participants. The application
should provide a clear consent reminder and must not imply that
recording is automatically lawful.

### 4.6 Notifications

Expose:

-   Incoming-call notifications on/off.
-   Missed-call notifications on/off.
-   Notification sound on/off.
-   Ringtone selection and volume, where supported.
-   Show caller name/number preference.
-   Notification actions where the desktop notification server supports
    them.

Do not assume notification actions are supported by every desktop shell.
Detect failures and keep the incoming-call window as a fallback.

### 4.7 Startup and desktop integration

Expose:

-   Start daemon at login.
-   Open main window at login.
-   Minimize to background / close-to-background behavior.
-   Register `tel:` URL scheme handler.
-   CLI installation/integration status.
-   Desktop notification integration status.

Use standard XDG desktop integration. Niri and Noctalia-specific
enhancements should remain optional.

### 4.8 Advanced settings

Expose safe, typed options such as:

-   SIP engine executable path (normally auto-detected).
-   SIP engine startup timeout.
-   Registration retry policy.
-   Log verbosity.
-   Diagnostic bundle creation.
-   Network-interface selection only if reliably supported.
-   Advanced codec preferences only when validated.

Do not expose arbitrary shell commands or unvalidated configuration
fragments.

------------------------------------------------------------------------

## 5. Configuration management

### 5.1 Source of truth

The application's database/configuration store is the source of truth
for user settings.

Recommended split:

-   SQLite: accounts, contacts, call history, recording metadata, and
    structured settings.
-   Secret Service / libsecret: SIP passwords and other credentials.
-   Generated baresip configuration: runtime artifact generated by
    `voipd`.

The generated baresip configuration is not user-authored configuration
and must never be the required place to make changes.

### 5.2 Applying changes

Track desired configuration, last successfully applied configuration,
a monotonically increasing configuration revision, and apply status
(`pending`, `applying`, `applied`, or `failed`).

When a user saves a setting:

1.  Validate in both UI and daemon; daemon validation is authoritative.
2.  Check the client's expected revision and reject conflicting edits.
3.  Persist the desired revision transactionally in SQLite.
4.  Generate and validate the engine configuration.
5.  Apply live only when the operation is verified safe. Queue disruptive
    changes until no nonterminal call exists; never implicitly restart
    baresip during a call.
6.  Verify application and record the applied revision. Configuration
    application and successful provider registration are separate results.
7.  Report applied, pending, or failed status with an actionable error.

If application fails, retain the last known-good configuration and offer
retry or rollback. Attempt recovery to that revision; if recovery fails,
report degraded engine health rather than claiming success. On restart,
reconcile pending and interrupted application attempts before retrying.

Secret Service and SQLite do not share a transaction. Account creation,
credential replacement, and deletion must use recoverable operation
records: create a new secret before switching its database reference,
retain the old secret until the switch succeeds, and retry cleanup after
failure. Never delete unrelated keyring items. Pending cleanup must be
visible in diagnostics.

### 5.3 First-run setup

On first launch:

1.  Check for baresip and required modules.
2.  Check D-Bus availability.
3.  Check audio backend/device availability.
4.  Explain any missing dependency in plain language.
5.  Guide the user through adding a SIP account.
6.  Validate credentials and attempt registration.
7.  Offer microphone and speaker tests.
8.  Finish with a test-call checklist.

The user should not need to open a terminal or edit a config file for
normal setup.

------------------------------------------------------------------------

## 6. Application D-Bus API

Use a stable application-owned D-Bus interface. The GTK app, CLI, and
future Noctalia integration should all use this API.

Suggested methods:

  Method                          Purpose
  ------------------------------- ---------------------------
  `Dial(number, account_id?)`     Start an outgoing call
  `Answer(call_id)`               Answer a call
  `Decline(call_id)`              Decline a call
  `Hangup(call_id)`               End a call
  `Hold(call_id)`                 Hold a call
  `Resume(call_id)`               Resume a call
  `SetMuted(call_id, muted)`      Set microphone mute
  `StartRecording(call_id)`       Start recording
  `StopRecording(call_id)`        Stop recording
  `GetActiveCalls()`              Get active calls
  `GetCallHistory(query)`         Query history
  `GetContacts(query)`            Search contacts
  `GetAccounts()`                 List accounts and status
  `CreateAccount(settings)`       Add account
  `UpdateAccount(id, settings)`   Edit account
  `DeleteAccount(id)`             Remove account
  `GetSettings()`                 Read application settings
  `UpdateSettings(settings)`      Update settings
  `GetAudioDevices()`             List audio devices
  `GetDiagnostics()`              Read health status

Suggested signals:

``` text
CallIncoming
CallRinging
CallConnected
CallHeld
CallResumed
CallEnded

AccountRegistrationChanged
AccountRegistrationFailed

RecordingStarted
RecordingFinished
RecordingFailed

AudioDevicesChanged
SettingsApplied
EngineStateChanged
```

Use typed, versioned data structures. Do not expose raw baresip event
JSON as the public application API.

### 6.0 Preview calling wire contract

The local fake-backed daemon uses application ID and session-bus name
`io.github.voipy.Voipy`, object path `/io/github/voipy/Voipy`, and interface
`io.github.voipy.Voipy.Preview1`. This is a development interface, not the
stable V1 API. It never places real calls or handles credentials.

| Method | Input → output | Preview behavior |
| --- | --- | --- |
| `GetSnapshot` | `() → (sta(ss))` | Single struct: daemon-instance UUID, revision, and active calls as `(call UUID, state)` pairs. |
| `Dial` | `ss → s` | Request UUID and number; returns the call UUID. The fake connects immediately. Account selection is not exposed yet. |
| `SimulateIncoming` | `s → s` | Request UUID; injects a preview-only incoming call and returns its call UUID. |
| `Answer` | `s → ()` | Connects the matching incoming call. |
| `Decline` | `s → ()` | Ends the matching incoming call without connecting it. |
| `Hangup` | `s → ()` | Ends the matching active call after dialing or answering. |

Preview clients poll snapshots; signals, operations, accounts, and durable
history are not implemented here. Revisions increment on visible state changes.
Dial and incoming simulation retries with the same request UUID and arguments
return the same call UUID, even after the call ends, within the same daemon
instance. Reusing the request UUID with a different action or number returns
`Conflict`. A different request cannot claim the occupied call slot. The
preview retains up to 1024 accepted requests rather than evicting retry records.
Errors use `io.github.voipy.Voipy.Preview1.Error` as their namespace.

Run the GTK preview from a graphical session with GTK4 development libraries
installed. In two terminals on the same session bus, run:

```sh
cargo run -p voip-daemon
cargo run -p voip-gtk --features preview
```

Enter a number, choose **Dial**, then **Hang Up**. To try the incoming flow,
choose **Simulate Incoming Call**, then **Answer** or **Decline**. Answering
connects the simulated call; declining returns to idle. The window polls
snapshots without blocking the UI and reconnects when the daemon becomes available.
The preview feature keeps GTK system dependencies out of headless builds.

To inspect the contract, use
`busctl --user introspect io.github.voipy.Voipy /io/github/voipy/Voipy`.
Run the client round trip on an isolated bus with
`dbus-run-session -- cargo test -p voip-daemon --offline -- --ignored`.

### 6.1 Required API coverage

The methods above are an outline, not a complete wire contract. Before
implementing IPC, specify methods and typed responses for:

-   Contact creation, editing, and deletion.
-   Account registration/unregistration and credential replacement.
-   `SendDtmf(call_id, digits)` with bounded, validated input.
-   Recording listing, renaming, deletion, and playback access.
-   Microphone/speaker tests and cancellation; reject tests that would
    interfere with an ongoing call.
-   Pending-settings inspection, retry, and rollback.
-   Startup and desktop-integration settings.
-   Diagnostic export and health/capability discovery.
-   A complete current-state snapshot for connecting clients.

### 6.2 Wire and consistency contract

Before the daemon milestone begins, document the chosen application ID,
versioned bus/interface names, object paths, and exact D-Bus signatures
in the IPC design. The `account_id?` notation above is conceptual; choose
an explicit D-Bus representation rather than assuming nullable types.

-   Use typed errors including `Busy`, `InvalidState`, `InvalidInput`,
    `Conflict`, `EngineUnavailable`, `SecretStoreLocked`, and
    `UnsupportedCapability`.
-   Define bounded pagination, ordering, and filters for list queries.
-   Non-idempotent commands such as dialing carry a client request ID.
    Deduplicate retries within a daemon instance. After daemon replacement,
    clients reconcile state rather than blindly retrying a dial request.
-   Distinguish command acceptance from completion. Return an operation ID
    for asynchronous work and expose completion/failure status.
-   Include a daemon-instance ID and state revision in snapshots and
    change notifications. Clients subscribe before fetching a snapshot,
    reconcile buffered changes by revision, and resynchronize on gaps or
    daemon replacement. D-Bus signals alone are not durable state.
-   Never return stored passwords from ordinary account/settings queries.
-   Capability discovery reports verified support, not presumed support
    based only on a module name.

------------------------------------------------------------------------

## 7. Domain model and call lifecycle

The domain crate must not depend on GTK, SQLite, D-Bus, or baresip.

Call lifecycle:

``` text
Outgoing ──> Ringing ──> Connected <──> Held
    └──────────────────> Connected
Incoming ──────────────> Connected

Any nonterminal state ──> Ended
```

`Incoming` already represents an incoming ringing call. Outgoing calls
may connect without a separate ringing event. `Idle` means no current
call and is not a persisted call state. Recording and microphone mute
are independent state, never mutually exclusive call lifecycle states.

V1 permits exactly one nonterminal call, including dialing, ringing,
connected, or held. The daemon serializes admission and state changes,
rejects additional incoming calls as busy, and rejects conflicting
outgoing requests with `Busy`. Invalid transitions return `InvalidState`.

Persist outcomes separately from lifecycle: completed, missed, declined,
cancelled, busy, failed, or interrupted. A locally rejected incoming call
is not a missed call. Record setup time separately from connected duration;
connected duration includes time on hold. Use monotonic time for live
elapsed displays and UTC timestamps for persisted events.

Suggested domain events:

``` rust
pub enum CallEvent {
    Incoming { call_id: String, remote_uri: String },
    Outgoing { call_id: String, remote_uri: String },
    Ringing { call_id: String },
    Connected { call_id: String },
    Held { call_id: String },
    Resumed { call_id: String },
    Ended { call_id: String, reason: Option<String> },
}
```

Use an application-generated UUID as the persistent call ID. Keep the
baresip call identifier together with an engine-session ID as the external
correlation key, preventing identifier collisions after engine restart.

Event processing must be idempotent and tolerate duplicate, delayed, or
out-of-order engine events. Ended calls cannot be revived. Unknown or
ambiguous events trigger reconciliation/diagnostics rather than attaching
them to an arbitrary active call.

------------------------------------------------------------------------

## 8. Database design

SQLite is sufficient for V1.

### `accounts`

-   `id`
-   `name`
-   `username`
-   `domain`
-   `registrar`
-   `outbound_proxy`
-   `transport`
-   `enabled`
-   `is_default`
-   `secret_reference`
-   `created_at`
-   `updated_at`

Never store SIP passwords in plaintext in SQLite.

### `calls`

-   `id`
-   `engine_call_id`
-   `engine_session_id`
-   `account_id`
-   `remote_uri`
-   `contact_id`
-   `direction`
-   `status`
-   `outcome`
-   `started_at`
-   `answered_at`
-   `ended_at`
-   `duration_seconds`
-   `end_reason`

### `contacts`

-   `id`
-   `name`
-   `phone`
-   `sip_uri`
-   `notes`
-   `created_at`
-   `updated_at`

### `recordings`

-   `id`
-   `call_id`
-   `file_path`
-   `display_name`
-   `status`
-   `error_reason`
-   `format`
-   `duration_seconds`
-   `file_size`
-   `created_at`
-   `finalized_at`

### `settings`

Use a versioned settings model. Avoid an unstructured key/value store
for everything; typed Rust structures and migrations should define the
supported settings.

### 8.1 Integrity and recovery

The field lists are conceptual, not a migration-ready schema. Before
storage implementation, specify column types, nullability, constraints,
and indexes, including history ordering and engine-session correlation.
Persist every supported account option, including a distinct authentication
username when required; never silently discard UI-managed values.

-   Enable foreign keys and use versioned transactional migrations.
-   Preserve call history and recordings when accounts/contacts are
    removed: use nullable references or retained snapshots, not cascading
    deletion. Account removal explicitly deletes its credentials.
-   Index call timestamps and recording-to-call relationships. Constrain
    direction, lifecycle, outcome, and recording status values.
-   On startup, reconcile unfinished calls as interrupted when their engine
    session cannot be recovered; reconcile incomplete recording files.
-   Define backup/recovery before destructive migrations and reject newer,
    unsupported schema versions without modifying the database.
-   Filesystem and SQLite updates are not atomic together. Recording
    deletion/finalization needs recoverable operation state and retries.

------------------------------------------------------------------------

## 9. Recording design

Investigate baresip's recording modules and their exact capabilities in
the target Arch package.

The initial implementation should support:

-   Manual recording start/stop, verified through the engine integration.
-   A visible recording indicator.
-   Recording-to-call association.
-   Recording finalization and error handling.
-   Recording playback and file management.

If the available baresip recording module only supports automatic
recording when enabled, do not pretend it provides manual recording
controls. Either implement a small custom baresip module or revise the
feature design based on a tested integration.

Use a predictable application data directory, for example:

``` text
~/.local/share/voip/recordings/YYYY/MM/<call-uuid>/<recording-uuid>.wav
```

Do not delete recordings automatically in V1.

Recording lifecycle is independent of the call:

``` text
Starting ──> Recording ──> Finalizing ──> Ready
Any unfinished recording ──> Failed / Interrupted
```

Define and verify how mute and hold affect recorded audio before exposing
recording controls. Muting must not misleadingly imply that local microphone
audio is excluded from a recording if the engine still captures it; make
any such limitation explicit in the UI and consent flow.

Confirm engine acknowledgement before showing an active recording
indicator. A failed stop must not imply recording has stopped; display
uncertainty and offer an explicit call-ending action. Gate manual recording
on verified capture of both local and remote audio. Define whether multiple
manual segments create separate files; V1 should use one metadata entry per
segment with a unique recording ID, not overwrite a prior segment.

Use private partial files until finalization succeeds. Handle disk-full,
permission loss, engine crash, and missing files with actionable errors.
Only finalized, validated files are marked ready. Renaming changes the
library display name rather than allowing arbitrary filesystem paths.

Playback is a concrete media requirement distinct from call transport.
Before implementing the library, select and document a tested local-file
playback mechanism. If it requires an additional playback dependency,
justify that narrow use; do not duplicate baresip's live media pipeline.
Playback must not interfere with an active call.

Deletion must operate only on validated, application-managed recording
entries, avoid symlink traversal, and recover from partial database/file
failures. Explicitly selected custom storage directories need the same
permissions and path-safety checks.

------------------------------------------------------------------------

## 10. Audio reliability requirements

Audio reliability is a release-blocking requirement.

Test at minimum:

-   PipeWire native audio, if supported by the installed baresip build.
-   PulseAudio compatibility through `pipewire-pulse`.
-   USB headset input/output.
-   Bluetooth headset input/output, with documented limitations.
-   Device removal during a call.
-   Default device changes.
-   Suspend/resume.
-   Microphone mute/unmute.
-   Long calls.
-   Incoming call while the GTK window is closed.

The application must expose audio diagnostics in its UI and show which
input/output devices the engine is actually using.

Do not add GStreamer or a second media pipeline in V1 unless a concrete
requirement demands it.

------------------------------------------------------------------------

## 11. Desktop integration

### `tel:` URL handling

Register an XDG desktop entry as the `x-scheme-handler/tel` handler.

The handler launches or activates GTK with a validated URI and shows a
prefilled dial confirmation screen. An external link must never immediately
place a potentially chargeable call. Define supported `tel:` parameters,
normalization, and length bounds; reject unsupported or malformed content
rather than silently changing its meaning. Never invoke a shell for dialing.
Explicit CLI dial commands may initiate calls without a GUI confirmation.

### Notifications

Use the Freedesktop Notifications specification. Request actions when
supported, but keep a GTK incoming-call window as a fallback. When GTK is
not running, the daemon requests application activation for that fallback.
Wayland may prevent focus stealing: window activation must not be treated
as guaranteed visibility. Keep ringtone behavior independent of notification
action support and expose integration failures in diagnostics.

### Niri

Provide documented example keybindings using the CLI. Do not require
Niri.

### Noctalia

Consider an optional Noctalia widget/plugin after the core application
API is stable. It should use the same D-Bus API or CLI as every other
client.

### systemd

Use a user service for `voipd`. Start-at-login must be configurable in
the application. The UI should manage the relevant user-level
integration rather than asking users to edit unit files. D-Bus activation,
manual launch, and login startup must converge on one daemon instance.
Disabling login startup does not prohibit explicit on-demand activation.

### 11.1 Lifecycle and failure behavior

-   Closing GTK leaves the daemon, registration, and current call running.
    Distinguish closing the window from an explicit stop-telephony action;
    stopping during a call requires confirmation in the UI.
-   `voipd` supervises its baresip child and avoids orphan engine processes.
    Graceful shutdown has a bounded timeout and records interrupted work.
-   Engine crashes end affected call records as interrupted exactly once.
    Never automatically redial. Restart with bounded exponential backoff;
    repeated failure enters a visible failed state with manual retry.
-   Daemon restart reconciles unfinished calls, recordings, settings
    operations, and credential cleanup before accepting conflicting work.
-   Network loss and suspend/resume trigger engine-state reconciliation and
    registration recovery. Do not promise that existing calls survive.
-   Missing or locked Secret Service produces an actionable setup/health
    state. Never fall back silently to plaintext credential storage.
-   Serialize registration retries with engine restarts, and expose current
    health, retry state, and last error without leaking credentials.

------------------------------------------------------------------------

## 12. CLI

Provide a small CLI for scripting, Niri keybindings, and debugging.

Example commands:

``` bash
voipctl status
voipctl dial "+49123456789"
voipctl answer
voipctl decline
voipctl hangup
voipctl mute
voipctl unmute
voipctl history
voipctl accounts
voipctl recordings
voipctl open
```

The CLI must call the application D-Bus API. It must not communicate
with baresip directly.

------------------------------------------------------------------------

## 13. Repository structure

``` text
voip/
├── Cargo.toml
├── Cargo.lock
├── README.md
├── LICENSE
│
├── apps/
│   ├── voipd/
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── main.rs
│   │       ├── daemon.rs
│   │       ├── lifecycle.rs
│   │       └── shutdown.rs
│   │
│   ├── voip-gtk/
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── main.rs
│   │       ├── application.rs
│   │       ├── window.rs
│   │       ├── components/
│   │       │   ├── dialer.rs
│   │       │   ├── incoming_call.rs
│   │       │   ├── active_call.rs
│   │       │   ├── contacts.rs
│   │       │   ├── history.rs
│   │       │   ├── recordings.rs
│   │       │   └── settings/
│   │       └── styles/
│   │
│   └── voipctl/
│       ├── Cargo.toml
│       └── src/main.rs
│
├── crates/
│   ├── domain/
│   ├── sip-engine/
│   ├── storage/
│   ├── ipc/
│   ├── config/
│   └── desktop/
│
├── data/
│   ├── migrations/
│   ├── sounds/
│   └── icons/
│
├── packaging/
│   ├── PKGBUILD
│   ├── systemd/
│   ├── dbus/
│   └── desktop/
│
├── docs/
│   ├── ARCHITECTURE.md
│   ├── SPEC.md
│   ├── SIP_ENGINE.md
│   ├── AUDIO.md
│   ├── DATABASE.md
│   ├── IPC.md
│   ├── CONFIGURATION.md
│   └── DEVELOPMENT.md
│
└── tests/
    ├── integration/
    └── fixtures/
```

The repository can begin smaller than this tree. Add modules when
implementation requires them; do not create empty abstractions just to
match the diagram.

------------------------------------------------------------------------

## 14. Rust dependencies

Initial candidates:

  Purpose                       Crate
  ----------------------------- --------------
  GTK                           `gtk4`
  GTK component architecture    `relm4`
  D-Bus                         `zbus`
  Async runtime                 `tokio`
  Serialization                 `serde`
  JSON                          `serde_json`
  SQLite                        `sqlx`
  Logging                       `tracing`
  Configuration serialization   `toml`
  Errors                        `thiserror`
  CLI                           `clap`
  IDs                           `uuid`

Verify compatibility with the current stable Rust toolchain and Arch
packages before pinning versions.

------------------------------------------------------------------------

## 15. Security and privacy

-   Store SIP credentials using Secret Service/libsecret.
-   Never log passwords, authentication headers, or sensitive SIP URIs.
-   Restrict access to local control interfaces.
-   Validate all D-Bus method inputs.
-   Validate `tel:` URIs before dialing.
-   Use restrictive permissions for recordings and application data.
-   Make recording state visible.
-   Do not silently enable recording.
-   Do not automatically delete recordings in V1.
-   Provide a way to delete account credentials when an account is
    removed.
-   Ensure diagnostic exports redact credentials and sensitive
    identifiers.

### 15.1 Additional security boundaries

-   SIP TLS and media encryption are separate capabilities. Do not label
    a call secure solely because signaling uses TLS. Verify certificate
    validation and do not silently downgrade transport or encryption.
-   If baresip requires credentials in generated files, keep them in a
    private application directory under `XDG_RUNTIME_DIR`, with directory
    mode `0700` and file mode `0600`. Verify this integration in the proof
    of concept. Do not put secrets in argv, environment variables, logs,
    or persistent generated configuration. Clean up runtime artifacts on
    shutdown and reconcile stale artifacts after failure.
-   The session bus is not a strong security boundary against malicious
    processes running as the same user. Document this limitation and
    restrict engine-control access as far as the selected interface allows.
-   Validate configuration values against newline/directive injection.
    Spawn executables directly, not through a shell.
-   Diagnostic bundles redact passwords, authentication material, phone
    numbers, contact names, SIP identifiers, and sensitive paths by default.
    Allow preview before export; exclude recordings and raw secret-bearing
    engine files. No telemetry or diagnostic upload occurs automatically.
-   User data and recordings use private permissions. Log rotation and
    retention are bounded and must not retain unredacted protocol dumps.

------------------------------------------------------------------------

## 16. Testing strategy

### SIP engine tests

-   Provider registration success/failure.
-   Registration expiry and refresh.
-   Outgoing call.
-   Incoming call.
-   Decline and hangup.
-   Hold/resume.
-   DTMF.
-   Engine crash and restart.
-   Missing module detection.

### Audio tests

-   Microphone and speaker selection.
-   PipeWire and PulseAudio compatibility.
-   Device hotplug.
-   Mute.
-   Long-running calls.
-   Suspend/resume.
-   Recording output validity.

### Application tests

-   Call state transitions.
-   Duplicate event handling.
-   Database persistence.
-   Settings validation and migration.
-   Secret storage.
-   Daemon restart.
-   GTK closed while receiving calls.
-   Notification fallback.
-   `tel:` URI handling.

Create a fake SIP-engine adapter so most UI and daemon tests do not
require a live provider or real telephone call. Build automated tests during
each milestone, not only during release packaging.

Include fault injection for duplicated/reordered events, admission races,
engine identifier reuse, IPC reconnects, conflicting configuration revisions,
locked keyrings, partial secret updates, disk-full recording failures, and
interrupted migrations. Test that a terminal call never reopens and that
retries cannot accidentally place a second call.

Use a controlled SIP test environment for repeatable signaling tests and
explicitly authorized provider calls for real-world validation. Document
potential call charges and never place unattended external test calls.

------------------------------------------------------------------------

## 17. Development milestones

### Milestone 0 --- Planning approval

-   Review the V1 scope decisions and failure-handling contracts.
-   Accept the proof-of-concept checklist and permitted test environment.
-   The display name is Voipy. Choose the technical application identity,
    license, and ownership of release decisions before packaging.

**Exit criterion:** scope and proof-of-concept requirements are approved.
Documentation edits alone do not authorize implementation or live calls.

### Milestone 1 --- Validate baresip on Arch

-   Install baresip and inspect available modules.
-   Verify its D-Bus control interface, event correlation, reconnect
    behavior, and access restrictions; select an alternative only through
    an explicit documented decision if D-Bus is insufficient.
-   Register a real provider account.
-   Test incoming and outgoing calls.
-   Test PipeWire audio.
-   Test manual recording start/stop, both audio directions, format, and
    finalization after normal hangup and engine failure.
-   Test hold/resume, DTMF, device discovery, selection, and hotplug. Listening
    verification of mute/unmute is deferred to Milestone 4 GUI acceptance.
-   Verify credential delivery and runtime-file permissions.
-   Record exact package/build/module versions, commands, sanitized event
    examples, reproduction steps, and package limitations in an evidence
    report. Mark each capability verified, unsupported, or unresolved.

**Exit criterion:** reliable two-way audio and a repeatable call flow on
the target machine, with a tested control/audio/recording combination and
safe credential handling. Missing mandatory capabilities block progress:
approve a custom module or revise scope explicitly. Module presence alone
is not proof of capability. No full UI implementation before this gate.

### Fast path to the GTK preview

1. Start the Milestone 2 calling client contract with a fake engine: a snapshot,
   dial, and hangup over the application bus. Use this to validate a small GTK
   preview without credentials, physical audio, or recording.
2. In parallel, finish the Milestone 1 evidence: incoming two-way PipeWire audio,
   device selection/hotplug, registration refresh, control access restrictions,
   safe credential handling, and an explicit decision on the V1 recording path.
3. Connect the same client flow to real calling through the headless daemon.
   Complete the Milestone 2 exit criterion before full GTK settings and calling
   work. Recording UI, playback, and the library remain Milestone 5 work.

The fake-backed preview is not an engine-gate pass or the start of full GTK
implementation. Keep unsupported functionality out of the preview.

### Milestone 2 --- Headless calling vertical slice

-   Create Cargo workspace.
-   Implement domain types.
-   Implement baresip process supervisor.
-   Implement engine adapter.
-   Implement application D-Bus service.
-   Implement structured configuration storage.
-   Implement Secret Service integration.
-   Finalize IPC signatures, storage schema, and migration/recovery rules.
-   Add a minimal CLI and fake adapter for repeatable integration tests.
-   Persist call history and handle engine failure.

**Exit criterion:** configure an account, register, dial, receive, hang up,
and persist history without GTK; engine recovery does not redial or create
duplicate history entries. All application clients use the same API.

### Milestone 3 --- UI-managed settings

-   First-run wizard.
-   SIP account editor.
-   Audio settings and device testing.
-   Call settings.
-   Manual recording settings, exposing only verified capabilities.
-   Notification settings.
-   Startup settings.
-   Diagnostics page.

**Exit criterion:** normal setup requires no manual configuration-file
edits; locked-keyring, invalid-credential, pending-settings, and rollback
flows are tested. Changes cannot implicitly interrupt an ongoing call.

### Milestone 4 --- Core calling

-   Dialer.
-   Incoming-call flow.
-   Active-call controls including hold/resume, mute, and DTMF.
-   Verify with a test caller that GUI mute suppresses microphone audio and
    unmute restores it.
-   Call history.
-   Contacts.
-   Missed-call notifications.

**Exit criterion:** incoming/outgoing flows, single-call admission,
contacts, and history work end to end. Closing GTK does not end calls or
prevent incoming calls; notification fallback can activate GTK.

### Milestone 5 --- Recording and desktop integration

-   Manual recording controls, finalization/recovery, and recording library.
-   Choose and validate playback implementation.
-   `tel:` handler with explicit dial confirmation.
-   Complete CLI, including machine-readable output and documented exit codes.
-   systemd user service management and single-instance activation.
-   Notification action/fallback testing.
-   Niri examples. Noctalia integration remains optional post-V1 work.

**Exit criterion:** recording start/stop, playback, deletion, and crash
recovery pass; startup settings, external links, and desktop fallbacks work
without manual file edits.

### Milestone 6 --- Packaging and release

-   Arch PKGBUILD.
-   Install/uninstall testing.
-   Configuration/data migration.
-   Documentation.
-   Run the accumulated automated tests and release acceptance matrix.
-   AUR preparation.

**Exit criterion:** clean install and upgrade on the declared Arch baseline
pass all release-blocking checks, migrations preserve user data, and
uninstall behavior is documented. Removing packages must not silently
remove personal data or recordings.

------------------------------------------------------------------------

## 18. Definition of done for V1

V1 is complete when:

1.  A user can install the application on Arch Linux.
2.  A user can add and configure a SIP provider entirely through GTK.
3.  No manual baresip configuration edits are required.
4.  The application can register and maintain its SIP account.
5.  Incoming and outgoing audio calls work reliably.
6.  The daemon keeps receiving calls when the GTK window is closed.
7.  Call history and contacts persist across restarts.
8.  Recording works with visible status and explicit user control.
9.  Audio devices can be selected and tested in the UI.
10. `tel:` links open the application.
11. Notifications work with a sensible fallback.
12. The application can be diagnosed without requiring users to
    understand baresip internals.

### 18.1 Release acceptance matrix

Record the tested Arch snapshot, package versions, provider/test environment,
audio backend, devices, desktop, and notification server. Declare one
supported baseline; distinguish release-blocking configurations from
best-effort Bluetooth/desktop combinations. Record limitations explicitly.

On the supported baseline, require:

-   Ten consecutive incoming and ten outgoing calls with correct state,
    two-way audio, and exactly one history record per call.
-   A 60-minute two-way-audio call, with mute, hold/resume, and DTMF checks.
-   Consistent rejection of extra calls while dialing, ringing, connected,
    or held; no admission races between CLI and GTK.
-   An engine crash during a call yields one interrupted history entry,
    bounded restart behavior, and no automatic redial.
-   Disruptive settings remain pending until the current call ends.
-   Incoming calls while GTK is closed work both with and without desktop
    notification action support.
-   Locked keyring, invalid credentials, provider unavailability, missing
    modules, and disk-full conditions produce actionable UI errors.
-   Manual recording captures both intended audio directions, stops on
    request, finalizes, plays back, and handles interrupted output without
    falsely reporting success.
-   Device removal and suspend/resume produce coherent state and recovery,
    not silent microphone/device changes or falsely connected calls.
-   Duplicate/delayed events and IPC reconnects do not duplicate records,
    revive ended calls, or repeat non-idempotent commands.
-   Generated configuration and exported diagnostics pass secret/privacy
    checks; malicious URI/configuration input is rejected.
-   Clean install, upgrade, supported migrations, and uninstall are tested.

These are planned acceptance checks, not claims that testing has occurred.

------------------------------------------------------------------------

## 19. Open technical questions

These must be answered during the proof-of-concept phase rather than
guessed:

-   Which baresip package and optional modules are available in the
    target Arch repositories?
-   Does the packaged `ctrl_dbus` module expose all required commands
    and events?
-   Which PipeWire audio path is most reliable with the packaged build?
-   Can recording be started and stopped reliably through the available
    interface, or is a custom module needed?
-   Which provider-specific SIP settings are required?
-   Which notification actions are supported by the target desktop
    notification server?
-   Which audio-device controls can be applied without restarting
    baresip?

Additional decisions required before their implementation milestone:

-   Exact application identity, versioned IPC signatures, and error types.
-   Recording playback mechanism and any justified playback dependency.
-   Provider requirements for TLS, media encryption, NAT traversal, and
    credential delivery; do not imply that STUN alone solves every NAT case.
-   Reliable GTK activation and notification fallback on the target desktop.
-   Supported baseline versus best-effort audio/device configurations.
-   Concrete shutdown timeouts, restart limits, and retry bounds, chosen
    from proof-of-concept observations rather than presented as verified now.

Do not begin full UI implementation until the first four engine questions
have been tested and the complete Milestone 1 exit criterion is satisfied.
Unresolved required capabilities are blockers, not permission to guess.

### 19.1 Current execution status

Milestone 1 evidence gathering is in progress; see [the proof-of-concept
report](baresip-poc.md). Private D-Bus startup/restart and basic loopback
calling with synthetic media have been verified. A dedicated test account
registered over the VPN and completed one outbound call with confirmed
two-way Bluetooth headset audio through PulseAudio on PipeWire. One incoming
provider call was answered and reached established media and clean hangup
with built-in audio configured. Audibility and mute/unmute on that call
are not yet confirmed. Mute/unmute listening verification is deferred to
Milestone 4 GUI acceptance. A test-only custom filter verified manual
start/stop, two-sided synthetic audio, WAV conversion after hangup, and
readable partial tracks after an engine crash. On the synthetic PCMU path,
mute silenced the recorded transmit samples without silencing receive,
and unmute restored the transmit tone. Local hold still captured the
local tone while receive stopped appending; after resume, both tracks
captured their expected tones again. Production recording must not rely
on SIP hold to suppress local capture. The engine gate remains open: the
production recording path, registration refresh, and Secret Service
integration still need validation.

The fake-backed `voip-daemon` serves the preview calling contract in §6.0.
A private-bus client test covers dial, snapshot, hangup, and dial retry
deduplication. The first GTK4/Relm4 preview window uses that contract for
number entry, simulated outgoing and incoming calls, and call status. It does not use a
provider account, physical audio, or recording.

The Cargo workspace also contains the engine-independent `voip-domain`
crate. It checks per-call lifecycle transitions, reserves the sole call
slot before dialing, and matches lifecycle events by engine session and
call ID. Ended or rejected calls cannot reclaim the slot. The
`voip-sip-engine` crate decodes baresip v4.6.0 call signals and keeps early
media and peer hold/resume distinct from local lifecycle transitions. Its
D-Bus transport accepts only an explicit Unix-bus address, checks the
expected baresip process ID, pins the connection to the current unique bus
owner, and rejects signals from other senders. A private-session-bus mock
test verifies owner checks, event delivery, timeouts, and owner replacement.
A separate live loopback test on installed CachyOS baresip verifies dial,
answer, hangup, and caller restart. It now uses the `BaresipProcess`
supervisor for bounded control readiness, startup-timeout cleanup, and
clean shutdown. The same test verifies that the supervisor observes a
SIGKILL during a connected call, the coordinator ends the interrupted call,
and the old control connection cannot reach a manually restarted engine.
The supervisor owns the child but not bus creation or configuration, and
does not automatically restart the engine. The harness
binds outgoing IDs in a controlled flow; production dial correlation, busy
rejection, ambiguous-event reconciliation, restart policy, and bus access
policy still need implementation or validation. UI integration is not
implemented.

------------------------------------------------------------------------

## 20. Non-negotiable project principles

1.  **No manual configuration-file editing for normal users.**
2.  The application owns configuration and generates engine
    configuration internally.
3.  baresip is an implementation detail behind a Rust adapter.
4.  GTK never talks directly to baresip.
5.  The daemon remains functional without the GTK window.
6.  Niri and Noctalia are integrations, not dependencies.
7.  Audio reliability takes priority over visual polish.
8.  Recording is explicit, visible, and privacy-conscious.
9.  Keep V1 small and test each layer before expanding.
10. Do not write application code until the architecture and
    proof-of-concept requirements are agreed.
