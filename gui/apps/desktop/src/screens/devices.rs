//! Which phones and other computers can use nook on this Mac, and what each may do.

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClipboardItem, Context, Div, FocusHandle, Focusable,
    Render, SharedString, Subscription, Window, black, canvas, div, fill, point, prelude::*, px,
    size, white,
};
use nook_app_link::{Device, Host, PairingCode, PublicKey, Qr, Rights, State};
use nook_app_model::clean::{one_line, sentence};
use nook_app_model::nook_client::text::age;

use super::decide::cancel;
use super::sending::Sending;
use crate::devices::Devices;
use crate::keys;
use crate::nook::{Nook, NookEvent};
use crate::shell::{self, close, close_view, say};
use crate::ui::button::button;
use crate::ui::sheet::{Dialog, label};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::toggle::toggle;
use crate::ui::words::{line, medium, words};

/// The square with the code, with its border.
const CODE: f32 = 200.;
/// How many modules the white border needs.
const BORDER: usize = 4;

pub fn open(window: &mut Window, cx: &mut App) {
    let view = cx.new(DevicesDialog::new);
    shell::open(view, window, cx);
}

struct DevicesDialog {
    focus: FocusHandle,
    rights: Rights,
    code: Option<(PairingCode, Qr)>,
    problem: Option<SharedString>,
    /// Removed while it could not be saved, so it has to be done once more.
    unsaved: Option<PublicKey>,
    _subscriptions: [Subscription; 3],
}

impl DevicesDialog {
    fn new(cx: &mut Context<Self>) -> Self {
        let mut dialog = Self {
            focus: cx.focus_handle(),
            rights: Rights::default(),
            code: None,
            problem: None,
            unsaved: None,
            _subscriptions: [
                cx.observe(&Devices::of(cx), |_, _, cx| cx.notify()),
                // The time of the code is over at some point.
                cx.subscribe(&Nook::of(cx), |_, _, event, cx| {
                    if matches!(event, NookEvent::Ticked) {
                        cx.notify();
                    }
                }),
                // Nobody can see it anymore.
                cx.on_release(|_, cx| {
                    if let Ok(host) = Devices::of(cx).read(cx).host() {
                        host.cancel_code();
                    }
                }),
            ],
        };
        dialog.make_code(cx);
        dialog
    }

    fn with_host<T>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Host) -> nook_app_link::Result<T>,
    ) -> Option<T> {
        let devices = Devices::of(cx);
        let done = work(devices.read(cx).host().ok()?);
        cx.notify();
        match done {
            Ok(done) => {
                self.problem = None;
                Some(done)
            }
            Err(error) => {
                self.problem = Some(sentence(&one_line(&error.to_string())).into());
                None
            }
        }
    }

    fn make_code(&mut self, cx: &mut Context<Self>) {
        self.code = None;
        if Devices::of(cx).read(cx).is_on() {
            let rights = self.rights;
            let code = self.with_host(cx, |host| host.make_code(rights));
            self.code = code.map(|code| {
                let qr = code.qr();
                (code, qr)
            });
        }
    }

    fn turn(&mut self, is_on: bool, cx: &mut Context<Self>) {
        self.with_host(cx, |host| if is_on { host.start() } else { host.stop() });
        self.make_code(cx);
    }

    fn remove(&mut self, device: PublicKey, cx: &mut Context<Self>) {
        self.unsaved = Some(device);
        if self.with_host(cx, |host| host.revoke(device)).is_some() {
            self.unsaved = None;
        }
    }

    fn rights(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let ground = if theme.is_dark {
            theme.card_hover
        } else {
            theme.card
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(6.))
            .children(Rights::ALL.map(|rights| {
                let is_chosen = rights == self.rights;
                let dot = div().size(px(6.)).rounded(px(3.)).bg(theme.ink);
                div()
                    .id(rights.name())
                    .role(gpui::Role::RadioButton)
                    .aria_label(rights.name())
                    .flex()
                    .items_center()
                    .gap(px(13.))
                    .px(px(16.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(is_chosen, |it| it.bg(theme.card_hover))
                    .when(!is_chosen, |it| it.hover(move |style| style.bg(ground)))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(11.))
                            .rounded(px(5.5))
                            .border_1()
                            .border_color(if is_chosen { theme.ink } else { theme.dim })
                            .children(is_chosen.then_some(dot)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(medium(rights.name(), 14., theme.ink))
                            .child(words(rights.explanation(), 13., theme.muted)),
                    )
                    .on_click(cx.listener(move |dialog, _, _, cx| {
                        if dialog.rights != rights {
                            dialog.rights = rights;
                            dialog.make_code(cx);
                        }
                    }))
            }))
    }

    fn code(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let is_valid = { Devices::of(cx).read(cx).host() }.is_ok_and(Host::has_valid_code);
        let code = self.code.as_ref().filter(|_| is_valid);
        let square = div().size(px(CODE)).rounded(px(8.)).overflow_hidden();
        let column = div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap(px(8.));
        let Some((code, qr)) = code else {
            let again = button("again", "Make a new code")
                .on_click(cx.listener(|dialog, _, _, cx| dialog.make_code(cx)));
            return column.child(
                square
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .bg(if theme.is_dark {
                        theme.card_hover
                    } else {
                        theme.card
                    })
                    .child(words("The code is used or too old.", 12.5, theme.muted))
                    .child(again),
            );
        };
        let link = code.link().to_owned();
        let copy = button("copy", "Copy the link").quiet().height(px(22.));
        column
            .child(square.bg(white()).child(drawn(qr.clone())))
            .child(copy.on_click(move |_, window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                say(
                    "The link is copied. It works once, like the code.",
                    window,
                    cx,
                );
            }))
    }

    fn device(at: usize, device: &Device, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let now = Nook::read(cx).now().at;
        let seen = match device.last_seen {
            _ if device.is_connected => "connected".to_owned(),
            Some(seen) => format!("seen {} ago", age(seen, now)),
            None => format!("paired {} ago", age(device.paired_at, now)),
        };
        let about = format!("{} · {seen}", device.rights.name());
        let (key, name) = (device.id, device.name.clone());
        let view = cx.entity();
        let remove =
            button(("remove", at), "Remove")
                .height(px(30.))
                .on_click(move |_, window, cx| {
                    let (name, view) = (name.clone(), view.clone());
                    let asks = cx.new(|cx| Remove {
                        key,
                        name,
                        view,
                        focus: cx.focus_handle(),
                        sending: Sending::default(),
                    });
                    shell::open(asks, window, cx);
                });
        div()
            .flex()
            .items_center()
            .gap(px(14.))
            .py(px(6.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(medium(device.name.clone(), 14., theme.ink).truncate())
                    .child(line(about, 12.5, theme.muted)),
            )
            .child(remove)
            .into_any_element()
    }
}

/// Dark on white also in the dark, because not every camera reads it the other way round.
fn drawn(qr: Qr) -> impl IntoElement {
    let paint = move |bounds: Bounds<gpui::Pixels>, (), window: &mut Window, _: &mut App| {
        // Whole pixels, so that no light lines are between the modules.
        let scale = window.scale_factor();
        #[expect(clippy::cast_precision_loss, reason = "no code has that many modules")]
        let count = |modules: usize| modules as f32;
        let all = count(qr.size + 2 * BORDER);
        let module = px((bounds.size.width.as_f32() * scale / all).floor() / scale);
        let aside = (bounds.size.width - module * all) / 2. + module * count(BORDER);
        let start = bounds.origin + point(aside, aside);
        for (at, _) in qr.dark.iter().enumerate().filter(|(_, is_dark)| **is_dark) {
            let place = point(module * count(at % qr.size), module * count(at / qr.size));
            window.paint_quad(fill(
                Bounds::new(start + place, size(module, module)),
                black(),
            ));
        }
    };
    canvas(|_, _, _| {}, paint).size_full()
}

impl Focusable for DevicesDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DevicesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let devices = Devices::of(cx);
        let found = devices
            .read(cx)
            .host()
            .map(|host| (host.state(), host.devices(), host.unsaved()));
        let found = found.map_err(|why| sentence(&one_line(why)));
        let mut dialog = Dialog::new("Devices");
        (dialog.width, dialog.has_cross) = (760., true);
        // That it was not saved is said below.
        if !matches!(&found, Ok((_, _, Some(_)))) {
            dialog.problem.clone_from(&self.problem);
        }
        match found {
            Err(why) => dialog = dialog.child(words(why, 14., theme.red)),
            Ok((state, paired, unsaved)) => {
                let is_on = state != State::Off;
                let view = cx.entity().downgrade();
                let switch = toggle(
                    "devices-on",
                    "Let paired devices use nook on this Mac",
                    is_on,
                    move |is_on, _, cx| {
                        let _ = view.update(cx, |dialog, cx| dialog.turn(is_on, cx));
                    },
                );
                dialog = dialog.child(switch);
                match state {
                    State::Off => {
                        let says = "A phone can then show the board and decide, as long as this \
                                    app is open here and the phone reaches this Mac.";
                        dialog = dialog.child(words(says, 14., theme.muted));
                    }
                    State::Failed { why } if self.problem.is_none() => {
                        let again = button("try", "Try again")
                            .on_click(cx.listener(|dialog, _, _, cx| dialog.turn(true, cx)));
                        let why = sentence(&one_line(&why));
                        dialog = dialog
                            .child(words(why, 14., theme.red))
                            .child(div().flex().child(again));
                    }
                    State::Failed { .. } => {}
                    State::On { .. } => {
                        let says = "Scan this with the nook app on a phone. It works once, for 5 \
                                    minutes.";
                        dialog = dialog.child(words(says, 14., theme.body)).child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(20.))
                                .py(px(8.))
                                .child(self.code(cx))
                                .child(self.rights(cx)),
                        );
                    }
                }
                if let Some(why) = unsaved {
                    let why = sentence(&one_line(&why));
                    let says = format!(
                        "The last change could not be saved, so it holds only until the app is \
                         closed. {why}"
                    );
                    let again = self.unsaved.map(|key| {
                        button("save", "Save it again")
                            .on_click(cx.listener(move |dialog, _, _, cx| dialog.remove(key, cx)))
                    });
                    dialog = dialog
                        .child(words(says, 14., theme.red))
                        .children(again.map(|again| div().flex().child(again)));
                }
                if !paired.is_empty() {
                    dialog = dialog.child(label("Paired", cx).pt(px(8.)));
                    let rows = paired.iter().enumerate();
                    dialog = dialog.children(
                        rows.map(|(at, it)| Self::device(at, it, cx))
                            .collect::<Vec<_>>(),
                    );
                }
            }
        }
        let done = button("done", "Done")
            .main(true)
            .on_click(|_, window, cx| close(window, cx));
        dialog.buttons = vec![done];
        div()
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(|_: &keys::Confirm, window, cx| close(window, cx))
            .child(dialog.build(cx))
    }
}

/// Asks before a device is removed.
struct Remove {
    key: PublicKey,
    name: String,
    view: gpui::Entity<DevicesDialog>,
    focus: FocusHandle,
    sending: Sending,
}

impl Remove {
    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending.begin() {
            let key = self.key;
            self.view.update(cx, |dialog, cx| dialog.remove(key, cx));
            close_view(&cx.weak_entity(), window, cx);
        }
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
        let theme = cx.theme().clone();
        let says = "It is disconnected at once, and can come back only with a new code.";
        let mut dialog =
            Dialog::new(format!("Remove {}?", self.name)).child(words(says, 14., theme.muted));
        let remove = button("do", "Remove").harsh(true);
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
