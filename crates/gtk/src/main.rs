use gtk::{gio, glib, prelude::*};
use relm4::{ComponentParts, ComponentSender, RelmApp, SimpleComponent, gtk};
use uuid::Uuid;

const BUS_NAME: &str = "io.github.voipy.Voipy";
const OBJECT_PATH: &str = "/io/github/voipy/Voipy";
const INTERFACE: &str = "io.github.voipy.Voipy.Preview1";

#[derive(Debug)]
struct Snapshot {
    calls: Vec<(String, String)>,
}

#[derive(Debug)]
enum Action {
    Refresh,
    Dial(String),
    Hangup(String),
    SimulateIncoming,
    Answer(String),
    Decline(String),
}

impl Action {
    async fn execute(self, bus: &gio::DBusConnection) -> Option<String> {
        let (method, args, label) = match self {
            Self::Refresh => return None,
            Self::Dial(number) => (
                "Dial",
                (Uuid::new_v4().to_string(), number).to_variant(),
                "Dial",
            ),
            Self::SimulateIncoming => (
                "SimulateIncoming",
                (Uuid::new_v4().to_string(),).to_variant(),
                "Simulate incoming call",
            ),
            Self::Hangup(id) => ("Hangup", (id,).to_variant(), "Hang up"),
            Self::Answer(id) => ("Answer", (id,).to_variant(), "Answer"),
            Self::Decline(id) => ("Decline", (id,).to_variant(), "Decline"),
        };
        call(bus, method, Some(&args))
            .await
            .err()
            .map(|err| format!("{label} failed: {err}"))
    }
}

#[derive(Debug)]
enum Message {
    Refresh,
    NumberChanged(String),
    Dial,
    Hangup,
    SimulateIncoming,
    Answer,
    Decline,
    Finished {
        action_error: Option<String>,
        snapshot: Result<Snapshot, String>,
    },
}

struct Dialer {
    number: String,
    snapshot: Option<Snapshot>,
    busy: bool,
    status: String,
    feedback: String,
}

impl Dialer {
    fn can_dial(&self) -> bool {
        self.can_start_call() && !self.number.trim().is_empty()
    }

    fn can_start_call(&self) -> bool {
        !self.busy
            && self
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.calls.is_empty())
    }

    fn has_incoming_call(&self) -> bool {
        self.active_call()
            .is_some_and(|(_, state)| state == "incoming")
    }

    fn can_hang_up(&self) -> bool {
        !self.busy && self.active_call().is_some() && !self.has_incoming_call()
    }

    fn active_call(&self) -> Option<&(String, String)> {
        self.snapshot.as_ref()?.calls.first()
    }

    fn run(&mut self, action: Action, sender: ComponentSender<Self>) {
        self.busy = true;
        if !matches!(action, Action::Refresh) {
            self.feedback.clear();
        }
        glib::spawn_future_local(async move {
            let (action_error, snapshot) = match gio::bus_get_future(gio::BusType::Session).await {
                Ok(bus) => {
                    let action_error = action.execute(&bus).await;
                    let snapshot = get_snapshot(&bus).await;
                    (action_error, snapshot)
                }
                Err(err) => (None, Err(err.to_string())),
            };
            let _ = sender.input_sender().send(Message::Finished {
                action_error,
                snapshot,
            });
        });
    }
}

async fn get_snapshot(bus: &gio::DBusConnection) -> Result<Snapshot, String> {
    let reply = call(bus, "GetSnapshot", None).await?;
    reply
        .get::<((String, u64, Vec<(String, String)>),)>()
        .map(|((_, _, calls),)| Snapshot { calls })
        .ok_or_else(|| "Unexpected preview daemon response".into())
}

async fn call(
    bus: &gio::DBusConnection,
    method: &str,
    args: Option<&glib::Variant>,
) -> Result<glib::Variant, String> {
    bus.call_future(
        Some(BUS_NAME),
        OBJECT_PATH,
        INTERFACE,
        method,
        args,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        2_000,
    )
    .await
    .map_err(|mut err| {
        gio::DBusError::strip_remote_error(&mut err);
        err.to_string()
    })
}

#[relm4::component]
impl SimpleComponent for Dialer {
    type Init = ();
    type Input = Message;
    type Output = ();

    view! {
        gtk::ApplicationWindow {
            set_title: Some("Voipy Preview"),
            set_default_width: 380,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 12,
                set_margin_top: 24,
                set_margin_bottom: 24,
                set_margin_start: 24,
                set_margin_end: 24,

                gtk::Label {
                    set_label: "Simulated calls only — no SIP or audio",
                    set_xalign: 0.0,
                    set_wrap: true,
                    add_css_class: "dim-label",
                },
                #[name = "entry"]
                gtk::Entry {
                    set_placeholder_text: Some("Enter a number"),
                    set_input_purpose: gtk::InputPurpose::Phone,
                    set_max_length: 33,
                    connect_changed[sender] => move |entry| {
                        sender.input(Message::NumberChanged(entry.text().into()));
                    },
                    connect_activate => Message::Dial,
                },
                gtk::Box {
                    set_spacing: 8,
                    gtk::Button {
                        set_label: "_Dial",
                        set_use_underline: true,
                        set_hexpand: true,
                        add_css_class: "suggested-action",
                        #[watch]
                        set_sensitive: model.can_dial(),
                        connect_clicked => Message::Dial,
                    },
                    gtk::Button {
                        set_label: "_Hang Up",
                        set_use_underline: true,
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.can_hang_up(),
                        connect_clicked => Message::Hangup,
                    },
                },
                gtk::Label {
                    set_xalign: 0.0,
                    set_wrap: true,
                    #[watch]
                    set_label: &model.status,
                },
                gtk::Box {
                    set_spacing: 8,
                    #[watch]
                    set_visible: model.has_incoming_call(),
                    #[watch]
                    set_sensitive: !model.busy,
                    gtk::Button {
                        set_label: "_Answer",
                        set_use_underline: true,
                        set_hexpand: true,
                        add_css_class: "suggested-action",
                        connect_clicked => Message::Answer,
                    },
                    gtk::Button {
                        set_label: "De_cline",
                        set_use_underline: true,
                        set_hexpand: true,
                        connect_clicked => Message::Decline,
                    },
                },
                gtk::Button {
                    set_label: "Simulate _Incoming Call",
                    set_use_underline: true,
                    #[watch]
                    set_visible: !model.has_incoming_call(),
                    #[watch]
                    set_sensitive: model.can_start_call(),
                    connect_clicked => Message::SimulateIncoming,
                },
                gtk::Label {
                    set_xalign: 0.0,
                    set_wrap: true,
                    add_css_class: "error",
                    #[watch]
                    set_visible: !model.feedback.is_empty(),
                    #[watch]
                    set_label: &model.feedback,
                },
            },
        }
    }

    fn init(_: (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let model = Self {
            number: String::new(),
            snapshot: None,
            busy: false,
            status: "Connecting to the preview daemon…".into(),
            feedback: String::new(),
        };
        let widgets = view_output!();
        widgets.entry.grab_focus();
        let input = sender.input_sender().clone();
        glib::timeout_add_seconds_local(1, move || {
            if input.send(Message::Refresh).is_ok() {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
        sender.input(Message::Refresh);
        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Message, sender: ComponentSender<Self>) {
        match message {
            Message::NumberChanged(number) => self.number = number,
            Message::Refresh if !self.busy => self.run(Action::Refresh, sender),
            Message::Dial if self.can_dial() => {
                self.run(Action::Dial(self.number.trim().into()), sender);
            }
            Message::SimulateIncoming if self.can_start_call() => {
                self.run(Action::SimulateIncoming, sender);
            }
            Message::Answer | Message::Decline if !self.busy && self.has_incoming_call() => {
                let (id, _) = self.active_call().unwrap();
                let action = if matches!(message, Message::Answer) {
                    Action::Answer(id.clone())
                } else {
                    Action::Decline(id.clone())
                };
                self.run(action, sender);
            }
            Message::Hangup if self.can_hang_up() => {
                let (id, _) = self.active_call().unwrap();
                self.run(Action::Hangup(id.clone()), sender);
            }
            Message::Finished {
                action_error,
                snapshot,
            } => {
                self.busy = false;
                if let Some(error) = action_error {
                    self.feedback = error;
                }
                match snapshot {
                    Ok(snapshot) => {
                        self.snapshot = Some(snapshot);
                        self.status = match self.active_call() {
                            Some((_, state)) if state == "incoming" => {
                                "Simulated incoming call".into()
                            }
                            Some((_, state)) if state == "connected" => {
                                "Simulated call connected".into()
                            }
                            Some((_, state)) => format!("Simulated call: {state}"),
                            None => "Ready — no active call".into(),
                        };
                    }
                    Err(_) => {
                        self.snapshot = None;
                        self.status =
                            "Preview daemon unavailable. Run `cargo run -p voip-daemon`.".into();
                    }
                }
            }
            _ => {}
        }
    }
}

fn main() {
    RelmApp::new("io.github.voipy.Voipy.PreviewGtk").run::<Dialer>(());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires voip-daemon on a private session bus"]
    fn gtk_client_round_trip() {
        glib::MainContext::default().block_on(async {
            let bus = gio::bus_get_future(gio::BusType::Session).await.unwrap();
            assert!(get_snapshot(&bus).await.unwrap().calls.is_empty());
            let args = (Uuid::new_v4().to_string(), "+1234").to_variant();
            let reply = call(&bus, "Dial", Some(&args)).await.unwrap();
            let (id,) = reply.get::<(String,)>().unwrap();
            assert_eq!(
                get_snapshot(&bus).await.unwrap().calls,
                [(id.clone(), "connected".into())]
            );
            call(&bus, "Hangup", Some(&(id,).to_variant()))
                .await
                .unwrap();
            assert!(get_snapshot(&bus).await.unwrap().calls.is_empty());

            for answer in [true, false] {
                assert!(Action::SimulateIncoming.execute(&bus).await.is_none());
                let incoming = get_snapshot(&bus).await.unwrap().calls;
                let [(id, state)] = incoming.as_slice() else {
                    panic!("expected one incoming call")
                };
                assert_eq!(state, "incoming");
                if answer {
                    assert!(Action::Answer(id.clone()).execute(&bus).await.is_none());
                    assert_eq!(
                        get_snapshot(&bus).await.unwrap().calls,
                        [(id.clone(), "connected".into())]
                    );
                    assert!(Action::Hangup(id.clone()).execute(&bus).await.is_none());
                } else {
                    assert!(Action::Decline(id.clone()).execute(&bus).await.is_none());
                }
                assert!(get_snapshot(&bus).await.unwrap().calls.is_empty());
            }
        });
    }
}
