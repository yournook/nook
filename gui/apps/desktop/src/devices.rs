//! The connection for phones and other computers, which is there as long as the app runs.

use std::path::Path;

use gpui::{App, AppContext as _, Entity, EventEmitter, Global, Task};
use nook_app_link::{Chosen, Device, Host, HostSettings, State, computer_name};
use nook_app_model::LocalDaemon;

use crate::settings;

/// This device was paired just now, also if it was in the list before.
pub struct Paired(pub Device);

pub struct Devices {
    /// Or why there is none, such as when another app of nook has it.
    host: Result<Host, String>,
    only_this_computer: bool,
    _follows: Task<()>,
}

struct TheDevices(Entity<Devices>);

impl Global for TheDevices {}

impl EventEmitter<Paired> for Devices {}

/// Listens at once if the person turned it on before.
pub fn start(home: &Path, cx: &mut App) {
    let (tell, told) = async_channel::bounded(1);
    // A trial is open to the network only if somebody asks for that.
    let only_this_computer =
        !cfg!(feature = "installed") && std::env::var_os("NOOK_APP_NETWORK").is_none();
    let settings = HostSettings {
        // Agents may not write there, and who is in the list may approve.
        dir: home.join(".nook/devices"),
        daemon: LocalDaemon::new(home).nook().socket(),
        name: computer_name(),
        only_this_computer,
    };
    let changed = move || {
        // If one is waiting already, it stands for this one too.
        let _ = tell.try_send(());
    };
    let host = Host::open(settings, changed).map_err(|error| error.to_string());
    let devices = cx.new(|cx| Devices {
        host,
        only_this_computer,
        _follows: cx.spawn(async move |devices, cx| {
            while told.recv().await.is_ok() {
                let told = devices.update(cx, |devices: &mut Devices, cx| {
                    let host = devices.host.as_ref();
                    for device in host.map_or_else(|_| Vec::new(), Host::take_newly_paired) {
                        cx.emit(Paired(device));
                    }
                    cx.notify();
                });
                if told.is_err() {
                    return;
                }
            }
        }),
    });
    cx.set_global(TheDevices(devices));
    tell_chosen(cx);
}

/// What the person has chosen here, for a device that wants the same.
pub fn tell_chosen(cx: &App) {
    let devices = cx.try_global::<TheDevices>();
    if let Some(host) = devices.and_then(|it| it.0.read(cx).host().ok()) {
        host.tell(Chosen::of(settings::in_use(cx)));
    }
}

impl Devices {
    #[must_use]
    pub fn of(cx: &App) -> Entity<Self> {
        cx.global::<TheDevices>().0.clone()
    }

    /// Whether somebody talks to an agent through this app, which ends with it.
    #[must_use]
    pub fn is_in_conversation(cx: &App) -> bool {
        let devices = cx.try_global::<TheDevices>();
        let host = devices.and_then(|it| it.0.read(cx).host().ok());
        host.is_some_and(Host::is_in_conversation)
    }

    pub fn host(&self) -> Result<&Host, &str> {
        self.host.as_ref().map_err(String::as_str)
    }

    /// Then a phone that reads a code does not get here.
    #[must_use]
    pub fn only_this_computer(&self) -> bool {
        self.only_this_computer
    }

    #[must_use]
    pub fn is_on(&self) -> bool {
        self.host
            .as_ref()
            .is_ok_and(|host| matches!(host.state(), State::On { .. }))
    }
}
