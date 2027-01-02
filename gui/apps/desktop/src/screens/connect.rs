//! Pairs this Mac with another machine, whose nook the app then shows, and removes one.

use std::str::FromStr as _;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, Pixels, Point, Render, Window,
    div, prelude::*,
};
use nook_app_link::{Invitation, PublicKey, computer_name};
use nook_app_model::MachineId;
use nook_app_model::clean::{one_line, sentence};
use nook_words::say;

use super::decide::cancel;
use super::menu::{Item, Menu};
use super::sending::Sending;
use crate::keys;
use crate::machines::{self, Named};
use crate::nook::Nook;
use crate::shell::{self, close, close_then};
use crate::told::Told;
use crate::ui::button::button;
use crate::ui::field::{Field, FieldEvent};
use crate::ui::sheet::{Dialog, label, well};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::words;

fn not_connected() -> &'static str {
    say!("This Mac is not connected to another one.")
}

fn said(error: &str) -> String {
    sentence(&one_line(error))
}

/// With a `link`, which any page can open, it asks first. Otherwise the person gives one.
pub fn open(link: Option<&str>, window: &mut Window, cx: &mut App) {
    let invitation = match link.map(Invitation::from_str).transpose() {
        Ok(invitation) => invitation,
        Err(error) => {
            return Told::wrong(not_connected(), said(&error.to_string())).tell(Some(window), cx);
        }
    };
    let view = cx.new(|cx| Connect::new(invitation, window, cx));
    let has_text = |view: &Connect, cx: &App| !view.link.read(cx).text().is_empty();
    shell::open_to_write(view, has_text, window, cx);
}

/// The menu of another machine in the sidebar.
pub fn open_menu(machine: &Named, place: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let Some(computer) = machine.computer else {
        return;
    };
    let name = machine.name.clone();
    let remove = Item::new(
        say!("Remove"),
        say!("This Mac forgets it"),
        move |window, cx| {
            let name = name.clone();
            let asks = cx.new(|cx| Remove {
                computer,
                name,
                focus: cx.focus_handle(),
                sending: Sending::default(),
            });
            shell::open(asks, window, cx);
        },
    );
    let menu = cx.new(|cx| Menu::at(place, machine.name.clone(), vec![remove], cx));
    shell::open_menu(menu, window, cx);
}

struct Connect {
    link: Entity<Field>,
    /// Once there is one, the person is asked about it.
    invitation: Option<Invitation>,
    focus: FocusHandle,
    sending: Sending,
}

impl Connect {
    fn new(invitation: Option<Invitation>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let link = cx.new(|cx| Field::new(|| "nook://pair?c=…", cx).mono());
        cx.subscribe_in(&link, window, |view, _, event, window, cx| {
            if matches!(event, FieldEvent::Submitted) {
                view.read_link(window, cx);
            }
        })
        .detach();
        Self {
            link,
            invitation,
            focus: cx.focus_handle(),
            sending: Sending::default(),
        }
    }

    fn read_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.link.read(cx).text().parse() {
            Ok(invitation) => {
                self.invitation = Some(invitation);
                self.sending = Sending::default();
                // It works once, and nobody has to read it.
                self.link.update(cx, |link, cx| link.set_text("", cx));
                let focus = self.focus.clone();
                shell::give_keys(&cx.weak_entity(), focus, window, cx);
            }
            Err(error) => {
                let error: nook_app_link::Error = error;
                self.sending.problem = Some(said(&error.to_string()).into());
            }
        }
        cx.notify();
    }

    fn pair(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(invitation) = self.invitation.clone() else {
            return;
        };
        if !self.sending.begin() {
            return;
        }
        cx.notify();
        let computers = machines::computers(cx);
        // The other machine can take some seconds to answer.
        let paired = cx.background_executor().spawn(async move {
            let paired = computers?.pair(&invitation, &computer_name());
            paired.map_err(|error| error.to_string())
        });
        cx.spawn_in(window, async move |view, cx| {
            let paired = paired.await;
            let window_is_there = cx.update(|window, cx| {
                let record = match paired {
                    Ok(record) => record,
                    Err(why) => {
                        let why = said(&why);
                        let shown = view.update(cx, |view, cx| {
                            view.sending.end();
                            view.sending.problem = Some(why.clone().into());
                            cx.notify();
                        });
                        if shown.is_err() {
                            Told::wrong(not_connected(), why).tell(Some(window), cx);
                        }
                        return;
                    }
                };
                let says = say!("Connected to {name}.", name = record.name);
                Told::done(says).tell(Some(window), cx);
                let id = machines::id_of(record.key);
                close_then(&view, window, cx, move |was_in_front, shell, window, cx| {
                    if was_in_front {
                        shell.turn_to_machine(&id, window, cx);
                    }
                    cx.notify();
                });
            });
            // Without the window, the machine is in the list of the next one.
            drop(window_is_there);
        })
        .detach();
    }
}

impl Focusable for Connect {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.invitation.is_some() {
            self.focus.clone()
        } else {
            self.link.focus_handle(cx)
        }
    }
}

impl Render for Connect {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sending.draw(cx);
        let theme = cx.theme().clone();
        let (mut dialog, next) = if let Some(invitation) = &self.invitation {
            let name = invitation.computer_name();
            let about = say!(
                "This Mac can then do with nook what you can do there, and so run anything on \
                 that machine. Go on only if you made the link yourself."
            );
            let dialog = Dialog::new(say!("Connect to {computer}?", computer = name))
                .child(words(about, 14., theme.body));
            let connect = button("connect", say!("Connect"))
                .main(true)
                .disabled(self.sending.is_sent())
                .on_click(cx.listener(|view, _, window, cx| view.pair(window, cx)));
            (dialog, connect)
        } else {
            let about = say!(
                "Open nook on the other Mac, choose Devices there, and copy the link. It works \
                 once, for 5 minutes."
            );
            let dialog = Dialog::new(say!("Connect to another Mac"))
                .child(words(about, 14., theme.body))
                .child(label(say!("The link"), cx))
                .child(well(self.link.clone(), cx));
            let next = button("next", say!("Next"))
                .main(true)
                .on_click(cx.listener(|view, _, window, cx| view.read_link(window, cx)));
            (dialog, next)
        };
        dialog.problem.clone_from(&self.sending.problem);
        dialog.buttons = vec![cancel(), next];
        div()
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(cx.listener(|view, _: &keys::Confirm, window, cx| {
                if view.sending.takes_enter(cx) {
                    view.pair(window, cx);
                }
            }))
            .child(dialog.build(cx))
    }
}

/// Asks before a machine is removed.
struct Remove {
    computer: PublicKey,
    name: String,
    focus: FocusHandle,
    sending: Sending,
}

impl Remove {
    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let removed = machines::computers(cx).and_then(|computers| {
            let removed = computers.remove(self.computer);
            removed.map_err(|error| error.to_string())
        });
        // It is not in the list anymore in any case.
        if Nook::read(cx).snapshot().machine == machines::id_of(self.computer) {
            machines::show(&MachineId::this_computer(), cx);
        }
        match removed {
            Ok(()) => close(window, cx),
            Err(why) => self.sending.problem = Some(said(&why).into()),
        }
        cx.notify();
    }
}

impl Focusable for Remove {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Remove {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sending.draw(cx);
        let says = say!(
            "This Mac can come back only with a new link. Remove this Mac there too, under \
             Devices."
        );
        let mut dialog = Dialog::new(say!("Remove {name}?", name = self.name)).child(words(
            says,
            14.,
            cx.theme().muted,
        ));
        dialog.problem.clone_from(&self.sending.problem);
        let remove = button("do", say!("Remove")).harsh(true);
        let remove = remove.on_click(cx.listener(|view, _, window, cx| view.remove(window, cx)));
        dialog.buttons = vec![cancel(), remove];
        div()
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(cx.listener(|view, _: &keys::Confirm, window, cx| {
                if view.sending.takes_enter(cx) {
                    view.remove(window, cx);
                }
            }))
            .child(dialog.build(cx))
    }
}

#[cfg(test)]
mod tests;
