//! A conversation with an agent, in its terminal or as a chat: with that of a task, beside what it changed so far,
//! or with the lead of a project or a group.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable, Render,
    SharedString, Subscription, Task as Running, WeakEntity, Window, div, prelude::*, px,
};
use nook_app_model::action::Do;
use nook_app_model::card::Card;
use nook_app_model::clean::one_line;
use nook_app_model::nook_client::ui_settings::{self, KeyAction};
use nook_app_model::nook_protocol::changes::ChangesSoFar;
use nook_app_model::nook_protocol::task::Task;
use nook_app_model::talk::{self as model, NoTexts, Phase, Stand, View, Whom};
use nook_app_model::{LeadKey, TaskKey};
use nook_words::say;

use super::decide::{self, cancel};
use super::issues;
use super::sending::{Sending, Sends};
use super::task::sources::Text;
use super::task::{self, TaskWindow, window_size};
use crate::keys;
use crate::nook::{Nook, ask, order, said};
use crate::settings::in_use;
use crate::shell::{self, close, close_then, close_view, give_keys, hush, warn};
use crate::told::Told;
use crate::ui::button::{button, switch};
use crate::ui::lines::{Lines, Source as _};
use crate::ui::sheet::{Dialog, cross, sheet};
use crate::ui::terminal::{Terminal, TerminalEvent};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::toggle::toggle;
use crate::ui::words::{medium, mono, words};
use chat::{Chat, ChatEvent};

mod changes;
mod chat;
#[cfg(test)]
mod tests;

/// After an answer, before the changes are asked for again.
const PAUSE: Duration = Duration::from_millis(500);
pub fn open(key: TaskKey, window: &mut Window, cx: &mut App) {
    begin(Whom::Task(key), window, cx);
}

pub fn open_lead(of: LeadKey, window: &mut Window, cx: &mut App) {
    begin(Whom::Lead(of), window, cx);
}

fn begin(whom: Whom, window: &mut Window, cx: &mut App) {
    shell::with(window, cx, move |_, window, cx| {
        let view = cx.new(|cx| Talk::new(whom, window, cx));
        shell::open(view, window, cx);
    });
}

pub(crate) struct Talk {
    whom: Whom,
    model: Arc<model::Talk>,
    stand: Stand,
    pub(super) terminal: Entity<Terminal>,
    chat: Entity<Chat>,
    /// For the keys while they do not go to the program.
    focus: FocusHandle,
    changes: Entity<Lines>,
    /// How many files have changed, and the number of what was read last.
    so_far: Option<(u64, u64)>,
    changes_failure: Option<SharedString>,
    _hears: Running<()>,
    _subscriptions: [Subscription; 3],
}

impl Talk {
    fn new(whom: Whom, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let machine = Arc::clone(Nook::read(cx).machine());
        let (tell, told) = async_channel::bounded(1);
        let changed = move || {
            // If one is waiting already, it stands for this one too.
            let _ = tell.try_send(());
        };
        let talk = Arc::new(model::Talk::open(machine, whom.clone(), NoTexts, changed));
        let hears = cx.spawn_in(window, async move |talk, cx| {
            while told.recv().await.is_ok() {
                let heard = talk.update_in(cx, |talk, window, cx| {
                    talk.terminal.update(cx, Terminal::refresh);
                    talk.look(window, cx);
                });
                if heard.is_err() {
                    return;
                }
            }
        });
        let terminal = cx.new(|cx| Terminal::new(Arc::clone(&talk), cx));
        let chat = cx.new(|cx| Chat::new(whom.clone(), Arc::clone(&talk), window, cx));
        if Nook::read(cx).shows_chat() {
            talk.show(View::Chat);
        }
        let subscriptions = [
            cx.observe_in(&Nook::of(cx), window, |talk, _, window, cx| {
                talk.look(window, cx);
            }),
            cx.subscribe_in(
                &terminal,
                window,
                |talk, _, event, window, cx| match event {
                    TerminalEvent::NoWay => talk.warn_of_no_way(window, cx),
                    TerminalEvent::Leaves => window.focus(&talk.focus, cx),
                },
            ),
            cx.subscribe_in(&chat, window, |talk, _, event, window, cx| match event {
                ChatEvent::Terminal => talk.show(View::Terminal, window, cx),
            }),
        ];
        let talk = Self {
            whom,
            stand: talk.stand(),
            model: talk,
            terminal,
            chat,
            focus: cx.focus_handle(),
            changes: cx.new(|cx| Lines::new(Rc::new(Text::prose("")), cx)),
            so_far: None,
            changes_failure: None,
            _hears: hears,
            _subscriptions: subscriptions,
        };
        talk.ask_changes(window, cx);
        talk
    }

    fn task<'a>(&self, cx: &'a App) -> Option<&'a Task> {
        match &self.whom {
            Whom::Task(key) => Nook::read(cx).snapshot().task(key),
            Whom::Lead(_) => None,
        }
    }

    #[cfg(test)]
    pub(super) fn can_type(&self) -> bool {
        self.stand.can_type
    }

    /// What is said about the agent of a task, or about a lead.
    fn of_whom<T>(&self, agent: T, lead: T) -> T {
        match self.whom {
            Whom::Task(_) => agent,
            Whom::Lead(_) => lead,
        }
    }

    /// Where it stands now.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had_keys = self.place_to_type(cx).is_focused(window);
        let before = std::mem::replace(&mut self.stand, self.model.stand());
        if let Some(chat) = self.stand.chat.clone() {
            self.chat.update(cx, |it, cx| it.look(chat, cx));
        }
        if before.phase != Phase::Ended && self.stand.phase == Phase::Ended {
            if had_keys {
                hush(window, cx);
            }
            give_keys(&cx.weak_entity(), self.focus.clone(), window, cx);
        } else if had_keys && before.view != self.stand.view {
            give_keys(&cx.weak_entity(), self.place_to_type(cx), window, cx);
        }
        cx.notify();
    }

    fn place_to_type(&self, cx: &App) -> FocusHandle {
        match self.stand.view {
            View::Terminal => self.terminal.focus_handle(cx),
            View::Chat => self.chat.focus_handle(cx),
        }
    }

    /// As the person wants it, also the next time.
    fn show(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        Nook::of(cx).update(cx, |nook, _| nook.show_chat(view == View::Chat));
        self.model.show(view);
        self.look(window, cx);
        if self.stand.phase != Phase::Ended {
            window.focus(&self.place_to_type(cx), cx);
        }
    }

    fn warn_of_no_way(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stand.phase != Phase::Ended {
            let why = self.of_whom(
                say!("There is no way to the agent now, so it did not get this."),
                say!("There is no way to the lead now, so it did not get this."),
            );
            warn(why, window, cx);
        }
    }

    /// Goes on as long as the window is open and the conversation is.
    fn ask_changes(&self, window: &Window, cx: &mut Context<Self>) {
        let Whom::Task(key) = self.whom.clone() else {
            return;
        };
        if self.stand.phase == Phase::Ended {
            return;
        }
        let known = self.so_far.map(|(_, computation)| computation);
        ask(
            move |machine| machine.changes_so_far(&key, known),
            |talk: &mut Self, answer, window, cx| {
                match answer {
                    Ok((computation, changes)) => talk.take_changes(computation, changes, cx),
                    // Before the agent has started, and after its end, there is no answer.
                    Err(_) if talk.stand.phase != Phase::Open => {}
                    Err(failure) => talk.changes_failure = Some(said(&failure).into()),
                }
                cx.notify();
                cx.spawn_in(window, async move |talk, cx| {
                    cx.background_executor().timer(PAUSE).await;
                    let _ = talk.update_in(cx, |talk, window, cx| talk.ask_changes(window, cx));
                })
                .detach();
            },
            window,
            cx,
        );
    }

    fn take_changes(
        &mut self,
        computation: u64,
        changes: Option<ChangesSoFar>,
        cx: &mut Context<Self>,
    ) {
        self.changes_failure = None;
        let Some(changes) = changes else {
            return;
        };
        self.so_far = Some((changes.total, computation));
        let diff = Rc::new(changes::so_far(&changes));
        let count = diff.count();
        self.changes
            .update(cx, |lines, cx| lines.update(diff, 0..count, cx));
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Whom::Task(key) = self.whom.clone() else {
            return;
        };
        if self.stand.phase != Phase::Open {
            return;
        }
        let (task, model) = (key.task, Arc::clone(&self.model));
        order(
            move |_| model.finish(),
            move |view: &WeakEntity<Self>, answer, window, cx| match answer {
                Err(failure) => {
                    let what = say!("The conversation about task {id} goes on.", id = task);
                    Told::failed(what, &failure).tell(window, cx);
                }
                // The window of the conversation shows it.
                Ok(()) if view.upgrade().is_some() => {}
                Ok(()) => {
                    let what = say!(
                        "The conversation about task {id} ends. Then the gates run.",
                        id = task
                    );
                    Told::done(what).tell(window, cx);
                }
            },
            window,
            cx,
        );
    }

    /// Begins anew with a program that has ended.
    fn start_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.model.start_again();
        self.look(window, cx);
        window.focus(&self.place_to_type(cx), cx);
    }

    fn is_decided(&self, cx: &App) -> bool {
        let Whom::Task(key) = &self.whom else {
            return false;
        };
        self.task(cx)
            .is_some_and(|task| Nook::read(cx).is_decided(key, task))
    }

    fn files_changed(&self) -> Option<String> {
        Some(match self.so_far?.0 {
            0 => say!("Nothing changed yet").to_owned(),
            files => say!(
                one "{count} file changed",
                many "{count} files changed",
                count = files
            ),
        })
    }

    /// `None` if the person gave its key to nothing.
    fn how_to_type(&self, cx: &App) -> Option<String> {
        let keys = in_use(cx).keys().on(match self.whom {
            Whom::Task(_) => ui_settings::Window::Talk,
            Whom::Lead(_) => ui_settings::Window::Lead,
        });
        let key = { keys.of(KeyAction::Open).first() }.or(keys.of(KeyAction::Talk).first());
        key.map(|key| say!("{key} to type", key))
    }

    fn card(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        match self.stand.view {
            View::Terminal => self.terminal_card(window, cx),
            View::Chat => self.chat_card(cx),
        }
    }

    fn chat_card(&self, cx: &App) -> Div {
        let title = self.stand.says.unwrap_or(say!("Chat"));
        pane(title, None, cx)
            .child(div().flex_1().min_h_0().child(self.chat.clone()))
            .children(self.why(cx))
    }

    fn why(&self, cx: &App) -> Option<Div> {
        let why = self.stand.why.clone()?;
        let why = words(why, 13.5, cx.theme().body);
        Some(div().px(px(16.)).pb(px(14.)).child(why))
    }

    fn terminal_card(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let is_typing = self.terminal.focus_handle(cx).is_focused(window);
        let title = self.stand.says.unwrap_or_else(|| {
            self.of_whom(
                say!("The terminal of the agent"),
                say!("The terminal of the lead"),
            )
        });
        let hint = match self.stand.phase {
            Phase::Ended => None,
            _ if is_typing => Some(say!("ctrl+g stops typing").to_owned()),
            _ => self.how_to_type(cx),
        };
        let edge = if is_typing {
            theme.frame
        } else {
            gpui::transparent_black()
        };
        pane(
            title,
            hint.map(|hint| mono(hint, 11., theme.dim).into_any_element()),
            cx,
        )
        .border_1()
        .border_color(edge)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .px(px(16.))
                .pb(px(12.))
                .child(self.terminal.clone()),
        )
        .children(self.why(cx))
    }

    fn changes_card(&self, cx: &App) -> Div {
        let theme = cx.theme().clone();
        let name = if self.stand.phase == Phase::Ended {
            say!("Changes")
        } else {
            say!("Changes so far")
        };
        let files = self.so_far.map(|(files, _)| files);
        let count =
            files.map(|files| say!(one "{count} file", many "{count} files", count = files));
        let count = count.map(|count| mono(count, 11., theme.muted).into_any_element());
        let says = |text: SharedString, color| {
            div()
                .px(px(18.))
                .py(px(8.))
                .child(words(text, 13.5, color))
                .into_any_element()
        };
        let content = match (&self.changes_failure, files) {
            (Some(why), _) => says(why.clone(), theme.red),
            (None, None) => says(say!("Reading the changes…").into(), theme.dim),
            (None, Some(0)) => says(say!("Nothing changed yet.").into(), theme.dim),
            (None, Some(_)) => self.changes.clone().into_any_element(),
        };
        pane(name, count, cx)
            .child(div().flex_1().min_h_0().child(content))
            .child(div().flex_none().px(px(18.)).py(px(8.)).child(words(
                say!("Files that Git ignores are not shown."),
                11.5,
                theme.dim,
            )))
    }

    fn with_task(
        &self,
        key: &TaskKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(task) = self.task(cx).cloned() else {
            let gone = words(
                say!("The task is not there anymore."),
                15.,
                cx.theme().muted,
            );
            return vec![div().p(px(40.)).child(gone).into_any_element()];
        };
        let (phase, is_decided) = (self.stand.phase, self.is_decided(cx));
        let more = self.files_changed().unwrap_or_default();
        let status = model::status(&task, phase, is_decided, more, Nook::read(cx).now());
        let is_open = phase == Phase::Open;
        let decide = is_open.then(|| {
            let (key, task) = (key.clone(), task.clone());
            toggle(
                "decided",
                say!("It is decided"),
                is_decided,
                move |is_decided, _, cx| {
                    Nook::of(cx).update(cx, |nook, cx| nook.decide(&key, &task, is_decided, cx));
                },
            )
        });
        let end = is_open.then(|| {
            let end = button("end", say!("End talk, run gates")).main(is_decided);
            end.on_click(cx.listener(|talk, _, window, cx| talk.finish(window, cx)))
        });
        let to = key.clone();
        let back = button("back", say!("Back to the details"))
            .quiet()
            .on_click(move |_, window, cx| {
                let key = to.clone();
                close(window, cx);
                shell::with(window, cx, move |shell, window, cx| {
                    if shell.front::<TaskWindow>().is_none() {
                        task::open(key, window, cx);
                    }
                });
            });
        let [track, status] = task::where_it_stands(&task, status, cx);
        vec![
            track.px(px(24.)).into_any_element(),
            status.px(px(24.)).into_any_element(),
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .gap(px(18.))
                .px(px(24.))
                .child(self.card(window, cx).flex_basis(gpui::relative(0.56)))
                .child(self.changes_card(cx).flex_basis(gpui::relative(0.44)))
                .into_any_element(),
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(18.))
                .h(px(64.))
                .px(px(24.))
                .child(back)
                .child(div().flex_1())
                .children(decide)
                .children(end)
                .into_any_element(),
        ]
    }

    fn scroll_by(&self, rows: isize, cx: &mut Context<Self>) {
        if self.stand.view == View::Chat {
            self.chat.read(cx).scroll_by(rows);
            cx.notify();
        } else {
            self.terminal
                .update(cx, |terminal, cx| terminal.scroll_by(rows, cx));
        }
    }

    fn can_clear(&self) -> Option<LeadKey> {
        match &self.whom {
            Whom::Lead(of) => self.stand.can_clear.then(|| of.clone()),
            Whom::Task(_) => None,
        }
    }

    fn with_lead(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let clear = self.can_clear().map(|of| {
            button("clear", say!("Clear the conversation"))
                .quiet()
                .on_click(cx.listener(move |talk, _, window, cx| {
                    Clear::ask(of.clone(), talk, window, cx);
                }))
        });
        let can_start = self.stand.can_start_again;
        let behind = self.stand.behind.clone().map(|says| {
            let says = words(says, 13., cx.theme().body);
            div().flex_none().px(px(24.)).pb(px(12.)).child(says)
        });
        let again = can_start.then(|| {
            button("again", say!("Start it again"))
                .main(true)
                .on_click(cx.listener(|talk, _, window, cx| talk.start_again(window, cx)))
        });
        let card = self.card(window, cx).flex_1();
        let card = div().flex().flex_1().min_h_0().px(px(24.)).child(card);
        let buttons = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(18.))
            .h(px(64.))
            .px(px(24.))
            .children(clear)
            .child(div().flex_1())
            .children(again);
        let all = behind.into_iter().chain([card, buttons]);
        all.map(IntoElement::into_any_element).collect()
    }
}

fn pane(title: impl Into<SharedString>, right: Option<AnyElement>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .min_h_0()
        .rounded(px(10.))
        .overflow_hidden()
        .bg(if theme.is_dark {
            theme.card_hover
        } else {
            theme.card
        })
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(10.))
                .h(px(40.))
                .px(px(16.))
                .child(mono(title, 11.5, theme.body).flex_1().truncate())
                .children(right),
        )
}

impl Focusable for Talk {
    /// The person can write at once.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.place_to_type(cx)
    }
}

impl Render for Talk {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (title, about) = match &self.whom {
            Whom::Task(key) => {
                let nook = Nook::read(cx);
                let task = self.task(cx);
                let about = task.map(|task| {
                    let age = Card::of(task, nook.now()).age;
                    format!("{} · {age}", say!("Task {id}", id = key.task))
                });
                (
                    task.map_or_else(String::new, |task| one_line(&task.title())),
                    about,
                )
            }
            Whom::Lead(_) => (say!("Lead of {name}", name = self.stand.name), None),
        };
        let content = match self.whom.clone() {
            Whom::Task(key) => self.with_task(&key, window, cx),
            Whom::Lead(_) => self.with_lead(window, cx),
        };
        let views = self.stand.has_chat.then(|| {
            let talk = cx.weak_entity();
            let at = usize::from(self.stand.view == View::Chat);
            switch(
                "view",
                [say!("Terminal"), say!("Chat")],
                at,
                move |at, window, cx| {
                    let view = if at == 0 { View::Terminal } else { View::Chat };
                    // Without the conversation, there is nothing to show.
                    let _ = talk.update(cx, |talk, cx| talk.show(view, window, cx));
                },
            )
        });
        let (width, height) = window_size(window);
        sheet(cx)
            .id("talk")
            .key_context(match &self.whom {
                Whom::Task(_) => "Talk",
                Whom::Lead(_) => "Lead",
            })
            .track_focus(&self.focus)
            .w(width)
            .h(height)
            .on_action(cx.listener(|talk, _: &keys::Confirm, window, cx| {
                if talk.stand.phase == Phase::Ended {
                    // Nobody types anymore, so its key can be that of something else.
                    return cx.propagate();
                }
                window.focus(&talk.place_to_type(cx), cx);
                cx.notify();
            }))
            .on_action(cx.listener(|talk, _: &keys::Decided, _, cx| {
                let task = talk.task(cx).cloned();
                if let (Whom::Task(key), Some(task)) = (&talk.whom, task)
                    && talk.stand.phase == Phase::Open
                {
                    let is_decided = !talk.is_decided(cx);
                    Nook::of(cx).update(cx, |nook, cx| nook.decide(key, &task, is_decided, cx));
                }
            }))
            .on_action(cx.listener(|talk, _: &keys::Finish, window, cx| talk.finish(window, cx)))
            .on_action(cx.listener(|talk, _: &keys::Clear, window, cx| {
                if let Some(of) = talk.can_clear() {
                    Clear::ask(of, talk, window, cx);
                }
            }))
            .on_action(cx.listener(|talk, _: &keys::Up, _, cx| talk.scroll_by(1, cx)))
            .on_action(cx.listener(|talk, _: &keys::Down, _, cx| talk.scroll_by(-1, cx)))
            .on_action(cx.listener(|talk, _: &keys::PageUp, _, cx| talk.scroll_by(15, cx)))
            .on_action(cx.listener(|talk, _: &keys::PageDown, _, cx| talk.scroll_by(-15, cx)))
            .on_action(cx.listener(|talk, _: &keys::First, _, cx| talk.scroll_by(isize::MAX, cx)))
            .on_action(cx.listener(|talk, _: &keys::Last, _, cx| talk.scroll_by(isize::MIN, cx)))
            .on_action(cx.listener(|talk, act: &keys::Act, window, cx| {
                // While the agent is there, the result is not one yet, and the key is that of
                // something else.
                let ends_it = matches!(act.0, Do::Stop | Do::Drop | Do::ClosePullRequest);
                match &talk.whom {
                    Whom::Task(key) if ends_it || talk.stand.phase == Phase::Ended => {
                        decide::start(key, act.0, None, window, cx);
                    }
                    _ => cx.propagate(),
                }
            }))
            .on_action(cx.listener(|talk, _: &keys::ReadIssue, window, cx| {
                if let Whom::Task(key) = &talk.whom {
                    issues::read_of_task(key, window, cx);
                }
            }))
            .on_action(cx.listener(|talk, _: &keys::OpenOnGitHub, window, cx| {
                if let Whom::Task(key) = &talk.whom {
                    decide::open_on_github(key, window, cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(14.))
                    .h(px(48.))
                    .pl(px(20.))
                    .pr(px(12.))
                    .child(words(title, 16., theme.ink).truncate())
                    .children(about.map(|about| mono(about, 11.5, theme.muted).flex_none()))
                    .child(div().flex_1())
                    .children(views)
                    .child(cross(cx)),
            )
            .children(content)
    }
}

/// Asks before the conversation with a lead is gone.
struct Clear {
    of: LeadKey,
    name: String,
    /// The conversation itself, which is behind.
    talk: WeakEntity<Talk>,
    focus: FocusHandle,
    sending: Sending,
}

impl Sends for Clear {
    fn sending(&mut self) -> &mut Sending {
        &mut self.sending
    }
}

impl Clear {
    fn ask(of: LeadKey, talk: &Talk, window: &mut Window, cx: &mut Context<Talk>) {
        let (name, talk) = (talk.stand.name.clone(), cx.weak_entity());
        let view = cx.new(|cx| Self {
            of,
            name,
            talk,
            focus: cx.focus_handle(),
            sending: Sending::default(),
        });
        shell::open(view, window, cx);
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.of.clone();
        let (name, talk) = (self.name.clone(), self.talk.clone());
        let cleared = say!("The conversation with the lead of {name} is cleared.", name);
        self.send(
            say!(
                "The conversation with the lead of {name} is not cleared.",
                name
            ),
            move |machine| machine.clear_lead(&key),
            |()| Told::done(cleared),
            move |dialog, (), window, cx| {
                close_then(dialog, window, cx, move |was_in_front, _, window, cx| {
                    // Otherwise the person went back to it, and it says itself that it has ended.
                    if was_in_front {
                        close_view(&talk, window, cx);
                    }
                });
            },
            window,
            cx,
        );
    }
}

impl Focusable for Clear {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Clear {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sending.draw(cx);
        let theme = cx.theme().clone();
        let title = say!(
            "Clear the conversation with the lead of {name}?",
            name = self.name
        );
        let mut dialog = Dialog::new(title)
            .child(medium(say!("The next one begins anew."), 14., theme.ink))
            .child(words(
                say!("The tasks that the lead started stay."),
                14.,
                theme.muted,
            ));
        dialog.problem.clone_from(&self.sending.problem);
        let clear = button("clear", say!("Clear"))
            .harsh(true)
            .disabled(self.sending.is_sent());
        let clear = clear.on_click(cx.listener(|view, _, window, cx| view.clear(window, cx)));
        dialog.buttons = vec![cancel(), clear];
        div()
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(cx.listener(|view, _: &keys::Confirm, window, cx| {
                if view.sending.takes_enter(cx) {
                    view.clear(window, cx);
                }
            }))
            .child(dialog.build(cx))
    }
}
