//! A conversation in the terminal of an agent: with that of a task, beside what it changed so far,
//! or with the lead of a project or a group. The terminal of the person has the same window.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable, Hsla, Render,
    SharedString, Subscription, Task as Running, WeakEntity, Window, div, prelude::*, px,
};
use nook_app_model::action::Do;
use nook_app_model::ask::Answer;
use nook_app_model::card::{Card, Mark, Tone};
use nook_app_model::clean::one_line;
use nook_app_model::nook_client::ui_settings::{self, KeyAction};
use nook_app_model::nook_protocol::changes::ChangesSoFar;
use nook_app_model::nook_protocol::project::ProjectName;
use nook_app_model::nook_protocol::task::Task;
use nook_app_model::session::{Session, Shown};
use nook_app_model::status::Status;
use nook_app_model::{LeadKey, TaskKey, TerminalKey};
use nook_words::say;

use super::decide::{self, cancel};
use super::issues;
use super::sending::{Sending, Sends};
use super::task::sources::Text;
use super::task::{self, TaskWindow, window_size};
use crate::keys;
use crate::nook::{Nook, ask, order, said};
use crate::settings::in_use;
use crate::shell::{self, close, close_then, close_view, give_keys, hush, say, warn};
use crate::told::Told;
use crate::ui::button::button;
use crate::ui::lines::{Lines, Source as _};
use crate::ui::sheet::{Dialog, cross, sheet};
use crate::ui::terminal::{Terminal, TerminalEvent};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::toggle::toggle;
use crate::ui::words::{medium, mono, words};

mod changes;
mod of_person;
#[cfg(test)]
mod tests;

pub use of_person::open_of_task as open_terminal_of_task;

/// Before a lost way is tried again.
const AGAIN_AFTER: Duration = Duration::from_secs(2);
/// After an answer, before the changes are asked for again.
const PAUSE: Duration = Duration::from_millis(500);
/// Output that is waiting. More holds up the program, and not the app.
const WAITING: usize = 32;

#[derive(Clone, Debug)]
enum Whom {
    Task(TaskKey),
    Lead(LeadKey),
    Terminal(TerminalKey),
}

pub fn open(key: TaskKey, window: &mut Window, cx: &mut App) {
    begin(Whom::Task(key), window, cx);
}

pub fn open_lead(of: LeadKey, window: &mut Window, cx: &mut App) {
    begin(Whom::Lead(of), window, cx);
}

/// Where there is none yet, the shell of the person starts.
pub fn open_terminal(of: TerminalKey, window: &mut Window, cx: &mut App) {
    begin(Whom::Terminal(of), window, cx);
}

fn begin(whom: Whom, window: &mut Window, cx: &mut App) {
    shell::with(window, cx, move |_, window, cx| {
        let view = cx.new(|cx| Talk::new(whom, window, cx));
        shell::open(view, window, cx);
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// The program is not there yet. What is typed goes to it as soon as it is.
    Starting,
    Open,
    /// The person ended it, and the daemon has not answered yet.
    Finishing,
    Ended,
}

pub(crate) struct Talk {
    whom: Whom,
    /// For a lead and a terminal. It stays when the project or the group is gone.
    name: String,
    /// The projects that the program of a lead was told of when it started, once that is known.
    started_with: Option<Vec<ProjectName>>,
    phase: Phase,
    pub(super) terminal: Entity<Terminal>,
    /// For the keys while they do not go to the program.
    focus: FocusHandle,
    session: Option<Session>,
    is_connecting: bool,
    /// The way to the program is lost, although it goes on.
    is_lost: bool,
    /// Why it did not begin.
    failure: Option<SharedString>,
    /// Why nobody can go on with it: the project or the group of the lead is gone.
    gone: Option<SharedString>,
    early: Vec<u8>,
    changes: Entity<Lines>,
    /// How many files have changed, and the number of what was read last.
    so_far: Option<(u64, u64)>,
    changes_failure: Option<SharedString>,
    hears: Option<Running<()>>,
    asks_again: Option<Running<()>>,
    _subscriptions: [Subscription; 2],
}

impl Talk {
    fn new(whom: Whom, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let terminal = cx.new(Terminal::new);
        let subscriptions = [
            cx.observe_in(&Nook::of(cx), window, |talk, _, window, cx| {
                talk.follow(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(
                &terminal,
                window,
                |talk, _, event, window, cx| match event {
                    TerminalEvent::Typed(bytes) => talk.type_in(bytes, window, cx),
                    TerminalEvent::Resized(size) => match &talk.session {
                        Some(session) => session.resize(*size),
                        None => talk.connect(window, cx),
                    },
                    TerminalEvent::Leaves => window.focus(&talk.focus, cx),
                },
            ),
        ];
        let name = match &whom {
            Whom::Lead(key) => name_of_lead(key, cx),
            Whom::Terminal(key) => of_person::name_of(key, cx),
            Whom::Task(_) => String::new(),
        };
        let talk = Self {
            whom,
            name,
            started_with: None,
            phase: Phase::Starting,
            terminal,
            focus: cx.focus_handle(),
            session: None,
            is_connecting: false,
            is_lost: false,
            failure: None,
            gone: None,
            early: Vec::new(),
            changes: cx.new(|cx| Lines::new(Rc::new(Text::prose("")), cx)),
            so_far: None,
            changes_failure: None,
            hears: None,
            asks_again: None,
            _subscriptions: subscriptions,
        };
        talk.ask_changes(window, cx);
        talk
    }

    fn task<'a>(&self, cx: &'a App) -> Option<&'a Task> {
        match &self.whom {
            Whom::Task(key) => Nook::read(cx).snapshot().task(key),
            Whom::Lead(_) | Whom::Terminal(_) => None,
        }
    }

    /// What is said about the agent of a task, about a lead, or about a terminal.
    fn of_whom<T>(&self, agent: T, lead: T, terminal: T) -> T {
        match self.whom {
            Whom::Task(_) => agent,
            Whom::Lead(_) => lead,
            Whom::Terminal(_) => terminal,
        }
    }

    /// It ends with its project, its group, or its task.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = Nook::read(cx).snapshot();
        let gone = match &self.whom {
            Whom::Task(_) => return,
            Whom::Lead(key) => {
                if let Some(name) = snapshot.name_of_lead(&key.of) {
                    self.name = name;
                }
                snapshot.lead_is_gone(&key.of, &self.name)
            }
            Whom::Terminal(key) => {
                if let Some(project) = snapshot.project(&key.of.project) {
                    self.name = one_line(&project.label);
                }
                snapshot.terminal_is_gone(&key.of, &self.name)
            }
        };
        self.gone = gone.map(SharedString::from);
        if self.gone.is_some() && self.phase != Phase::Ended {
            self.end(window, cx);
        }
    }

    /// As soon as the terminal has a size.
    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(size) = self.terminal.read(cx).room() else {
            return;
        };
        if self.is_connecting || self.session.is_some() || self.phase == Phase::Ended {
            return;
        }
        self.is_connecting = true;
        let (whom, starts) = (self.whom.clone(), self.phase == Phase::Starting);
        let (tell, told) = async_channel::bounded(WAITING);
        let show = move |shown| {
            // Nobody listens once the window is closed.
            let _ = tell.send_blocking(shown);
        };
        ask(
            move |machine| match &whom {
                Whom::Task(key) => Ok((None, machine.attach(key, size, show)?)),
                Whom::Lead(key) => {
                    let started_with = if starts {
                        Some(machine.start_lead(key)?)
                    } else {
                        None
                    };
                    Ok((started_with, machine.attach_lead(key, size, show)?))
                }
                Whom::Terminal(key) => {
                    if starts {
                        machine.open_terminal(key)?;
                    }
                    Ok((None, machine.attach_terminal(key, size, show)?))
                }
            },
            move |talk: &mut Self, answer: Answer<(Option<_>, Session)>, window, cx| {
                talk.is_connecting = false;
                match answer {
                    // Its project or its group went away in the meantime.
                    Ok(_) if talk.gone.is_some() => {}
                    Ok((started_with, session)) => {
                        talk.started_with = started_with.or(talk.started_with.take());
                        talk.listen(session, size, told, window, cx);
                    }
                    Err(failure) if talk.phase == Phase::Starting => {
                        talk.failure = Some(said(&failure).into());
                        talk.end(window, cx);
                    }
                    Err(failure) => talk.lose(&said(&failure), window, cx),
                }
                cx.notify();
            },
            window,
            cx,
        );
    }

    fn listen(
        &mut self,
        session: Session,
        size: nook_app_model::nook_protocol::terminal::TerminalSize,
        told: async_channel::Receiver<Shown>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(room) = self.terminal.read(cx).room().filter(|room| *room != size) {
            session.resize(room);
        }
        self.session = Some(session);
        self.hears = Some(cx.spawn_in(window, async move |talk, cx| {
            while let Ok(first) = told.recv().await {
                // Everything that is there already is one frame.
                let all = std::iter::once(first).chain(std::iter::from_fn(|| told.try_recv().ok()));
                let all: Vec<_> = all.take(WAITING).collect();
                let heard = talk.update_in(cx, |talk, window, cx| {
                    for shown in all {
                        talk.hear(shown, window, cx);
                    }
                });
                if heard.is_err() {
                    return;
                }
            }
        }));
    }

    fn hear(&mut self, shown: Shown, window: &mut Window, cx: &mut Context<Self>) {
        match shown {
            Shown::Output(bytes) => {
                self.terminal
                    .update(cx, |terminal, cx| terminal.print(&bytes, cx));
            }
            Shown::Resized(size) => {
                let is_back = std::mem::take(&mut self.is_lost);
                self.terminal.update(cx, |terminal, cx| {
                    if is_back {
                        terminal.clear(cx);
                    }
                    terminal.set_size(size, cx);
                });
                if is_back {
                    let says = self.of_whom(
                        say!("The agent is back."),
                        say!("The lead is back."),
                        say!("The terminal is back."),
                    );
                    say(says, window, cx);
                }
                if self.phase == Phase::Starting {
                    self.phase = Phase::Open;
                }
                let early = std::mem::take(&mut self.early);
                if let Some(session) = self.session.as_ref().filter(|_| !early.is_empty()) {
                    session.type_in(&early);
                }
            }
            Shown::CaughtUp => {}
            Shown::Ended => self.end(window, cx),
            Shown::Refused(why) => {
                if self.phase == Phase::Starting {
                    self.failure = Some(why.into());
                }
                self.end(window, cx);
            }
            Shown::Lost(why) => self.lose(&why, window, cx),
        }
        cx.notify();
    }

    pub(super) fn end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.phase, self.session, self.is_lost) = (Phase::Ended, None, false);
        if let Whom::Terminal(key) = &self.whom {
            return self.leave_closed(&key.of.clone(), window, cx);
        }
        if self.terminal.focus_handle(cx).is_focused(window) {
            hush(window, cx);
        }
        give_keys(&cx.weak_entity(), self.focus.clone(), window, cx);
        cx.notify();
    }

    fn lose(&mut self, why: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.phase == Phase::Ended {
            // A lead also goes away with its group.
            return;
        }
        self.session = None;
        if !std::mem::replace(&mut self.is_lost, true) {
            let says = self.of_whom(
                say!("No way to the agent: {why}", why),
                say!("No way to the lead: {why}", why),
                say!("No way to the terminal: {why}", why),
            );
            warn(says, window, cx);
        }
        self.asks_again = Some(cx.spawn_in(window, async move |talk, cx| {
            cx.background_executor().timer(AGAIN_AFTER).await;
            let _ = talk.update_in(cx, Self::try_again);
        }));
    }

    /// Only once the board has its daemon back.
    fn try_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.phase == Phase::Ended {
            return;
        }
        let is_online = Nook::read(cx).snapshot().link.is_online();
        let is_task = matches!(self.whom, Whom::Task(_));
        if is_online && is_task && !self.task(cx).is_some_and(Task::has_open_talk) {
            return self.end(window, cx);
        }
        if is_online {
            return self.connect(window, cx);
        }
        self.asks_again = Some(cx.spawn_in(window, async move |talk, cx| {
            cx.background_executor().timer(AGAIN_AFTER).await;
            let _ = talk.update_in(cx, Self::try_again);
        }));
    }

    fn type_in(&mut self, bytes: &[u8], window: &mut Window, cx: &mut Context<Self>) {
        match &self.session {
            _ if self.phase == Phase::Starting => self.early.extend(bytes),
            Some(session) => session.type_in(bytes),
            None if self.phase == Phase::Ended => {}
            None => {
                let why = self.of_whom(
                    say!("There is no way to the agent now, so it did not get this."),
                    say!("There is no way to the lead now, so it did not get this."),
                    say!("There is no way to the terminal now, so it did not get this."),
                );
                warn(why, window, cx);
            }
        }
    }

    /// Goes on as long as the window is open and the conversation is.
    fn ask_changes(&self, window: &Window, cx: &mut Context<Self>) {
        let Whom::Task(key) = self.whom.clone() else {
            return;
        };
        if self.phase == Phase::Ended {
            return;
        }
        let known = self.so_far.map(|(_, computation)| computation);
        ask(
            move |machine| machine.changes_so_far(&key, known),
            |talk: &mut Self, answer, window, cx| {
                match answer {
                    Ok((computation, changes)) => talk.take_changes(computation, changes, cx),
                    // Before the agent has started, and after its end, there is no answer.
                    Err(_) if talk.phase != Phase::Open => {}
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
        if self.phase != Phase::Open {
            return;
        }
        self.phase = Phase::Finishing;
        let task = key.task;
        order(
            move |machine| machine.finish_conversation(&key),
            move |talk: &WeakEntity<Self>, answer, window, cx| {
                let Err(failure) = answer else {
                    // The window of the conversation shows it.
                    if talk.upgrade().is_none() {
                        Told::done(say!(
                            "The conversation about task {id} ends. Then the gates run.",
                            id = task
                        ))
                        .tell(window, cx);
                    }
                    return;
                };
                let has_ended = talk.update(cx, |talk, cx| {
                    let has_ended = talk.phase != Phase::Finishing;
                    if !has_ended {
                        talk.phase = Phase::Open;
                        cx.notify();
                    }
                    has_ended
                });
                if !has_ended.unwrap_or(false) {
                    let what = say!("The conversation about task {id} goes on.", id = task);
                    Told::failed(what, &failure).tell(window, cx);
                }
            },
            window,
            cx,
        );
        cx.notify();
    }

    /// Begins anew with a program that has ended.
    fn start_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.phase, self.failure) = (Phase::Starting, None);
        self.terminal.update(cx, Terminal::clear);
        window.focus(&self.terminal.focus_handle(cx), cx);
        self.connect(window, cx);
        cx.notify();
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

    /// Where the conversation stands. Once it is over, that of the task.
    fn status(&self, task: &Task, cx: &App) -> Status {
        let ends = matches!(self.phase, Phase::Finishing | Phase::Ended) && task.is_talking();
        if !ends && self.phase != Phase::Open {
            return Status::of(task, None, 0, Nook::read(cx).now());
        }
        let (mark, tone, name, more) = if ends {
            let more = say!("Its changes are committed, and then the gates run").to_owned();
            (Mark::Turns, Tone::Talks, say!("The session ends"), more)
        } else if self.is_decided(cx) {
            (
                Mark::Good,
                Tone::Done,
                say!("Decided"),
                self.files_changed().unwrap_or_default(),
            )
        } else {
            (
                Mark::Asks,
                Tone::Waits,
                say!("Undecided"),
                self.files_changed().unwrap_or_default(),
            )
        };
        Status {
            mark,
            tone,
            name: name.to_owned(),
            more,
            next: say!("Next: the gates").to_owned(),
        }
    }

    /// `None` if the person gave its key to nothing.
    fn how_to_type(&self, cx: &App) -> Option<String> {
        let keys = in_use(cx).keys().on(match self.whom {
            Whom::Task(_) => ui_settings::Window::Talk,
            Whom::Lead(_) => ui_settings::Window::Lead,
            Whom::Terminal(_) => ui_settings::Window::Terminal,
        });
        let key = { keys.of(KeyAction::Open).first() }.or(keys.of(KeyAction::Talk).first());
        key.map(|key| say!("{key} to type", key))
    }

    fn terminal_card(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let is_typing = self.terminal.focus_handle(cx).is_focused(window);
        let title = match self.phase {
            _ if self.is_lost => self.of_whom(
                say!("No way to the agent, trying again"),
                say!("No way to the lead, trying again"),
                say!("No way to the terminal, trying again"),
            ),
            Phase::Starting => self.of_whom(
                say!("The agent has not started"),
                say!("The lead has not started"),
                say!("The terminal is not open yet"),
            ),
            Phase::Open | Phase::Finishing => self.of_whom(
                say!("The terminal of the agent"),
                say!("The terminal of the lead"),
                say!("Your terminal"),
            ),
            Phase::Ended => say!("The conversation has ended"),
        };
        let hint = match self.phase {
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
        .children(
            self.why_it_ended(cx)
                .map(|(why, color)| div().px(px(16.)).pb(px(14.)).child(words(why, 13.5, color))),
        )
    }

    fn why_it_ended(&self, cx: &App) -> Option<(SharedString, Hsla)> {
        let theme = cx.theme();
        let gone = self.gone.clone().map(|why| (why, theme.body));
        gone.or_else(|| Some((self.failure.clone()?, theme.red)))
    }

    /// What the program of the lead does not know yet.
    fn lead_is_behind(&self, cx: &App) -> Option<String> {
        let Whom::Lead(key) = &self.whom else {
            return None;
        };
        let started_with = { self.started_with.as_ref() }.filter(|_| self.phase != Phase::Ended)?;
        let snapshot = Nook::read(cx).snapshot();
        snapshot.lead_is_behind(&key.of, started_with)
    }

    fn changes_card(&self, cx: &App) -> Div {
        let theme = cx.theme().clone();
        let name = if self.phase == Phase::Ended {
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
        let status = self.status(&task, cx);
        let is_open = self.phase == Phase::Open;
        let is_decided = self.is_decided(cx);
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
                .child(
                    self.terminal_card(window, cx)
                        .flex_basis(gpui::relative(0.56)),
                )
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
        self.terminal
            .update(cx, |terminal, cx| terminal.scroll_by(rows, cx));
    }

    fn can_clear(&self) -> Option<LeadKey> {
        match &self.whom {
            Whom::Lead(of) => {
                let has_begun = !self.is_connecting && self.phase != Phase::Starting;
                (has_begun && self.gone.is_none()).then(|| of.clone())
            }
            Whom::Task(_) | Whom::Terminal(_) => None,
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
        let can_start = self.phase == Phase::Ended && self.gone.is_none();
        let behind = self.lead_is_behind(cx).map(|says| {
            let says = words(says, 13., cx.theme().body);
            div().flex_none().px(px(24.)).pb(px(12.)).child(says)
        });
        let again = can_start.then(|| {
            button("again", say!("Start it again"))
                .main(true)
                .on_click(cx.listener(|talk, _, window, cx| talk.start_again(window, cx)))
        });
        let card = self.terminal_card(window, cx).flex_1();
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

fn name_of_lead(key: &LeadKey, cx: &App) -> String {
    let name = Nook::read(cx).snapshot().name_of_lead(&key.of);
    name.unwrap_or_else(|| key.of.as_str().to_owned())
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
    /// The keys go to the program at once.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.terminal.focus_handle(cx)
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
            Whom::Lead(_) => (say!("Lead of {name}", name = self.name), None),
            Whom::Terminal(key) => (key.of.title(&self.name), None),
        };
        let content = match self.whom.clone() {
            Whom::Task(key) => self.with_task(&key, window, cx),
            Whom::Lead(_) => self.with_lead(window, cx),
            Whom::Terminal(key) => self.with_terminal(&key.of, window, cx),
        };
        let (width, height) = window_size(window);
        sheet(cx)
            .id("talk")
            .key_context(match &self.whom {
                Whom::Task(_) => "Talk",
                Whom::Lead(_) => "Lead",
                Whom::Terminal(_) => "Shell",
            })
            .track_focus(&self.focus)
            .w(width)
            .h(height)
            .on_action(cx.listener(|talk, _: &keys::Confirm, window, cx| {
                if talk.phase == Phase::Ended {
                    // Nobody types anymore, so its key can be that of something else.
                    return cx.propagate();
                }
                window.focus(&talk.terminal.focus_handle(cx), cx);
                cx.notify();
            }))
            .on_action(cx.listener(|talk, _: &keys::Decided, _, cx| {
                let task = talk.task(cx).cloned();
                if let (Whom::Task(key), Some(task)) = (&talk.whom, task)
                    && talk.phase == Phase::Open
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
            .on_action(cx.listener(|talk, _: &keys::CloseTerminal, window, cx| {
                talk.close_terminal(window, cx);
            }))
            .on_action(
                cx.listener(|talk, _: &keys::OpenTerminalOfTask, window, cx| {
                    if let Whom::Task(key) = &talk.whom {
                        open_terminal_of_task(key, window, cx);
                    }
                }),
            )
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
                    Whom::Task(key) if ends_it || talk.phase == Phase::Ended => {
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
        let (name, talk) = (talk.name.clone(), cx.weak_entity());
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
