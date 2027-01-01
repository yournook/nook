//! The window: the sidebar, the board, and what is open over them.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use gpui::{
    AnyView, App, AppContext as _, Context, Entity, FocusHandle, Focusable, Global, KeyContext,
    KeyUpEvent, Pixels, Point, Render, ScrollHandle, SharedString, Subscription, Task, WeakEntity,
    Window, div, prelude::*, px,
};
use nook_app_model::nook_protocol::board::{Board, Group};
use nook_app_model::nook_protocol::project::ProjectName;
use nook_app_model::nook_protocol::project::group::GroupId;
use nook_app_model::{ProjectKey, ProjectView, Scope, Snapshot, Spot, TaskKey};

use crate::keys;
use crate::nook::Nook;
use crate::screens::talk::LeadOf;
use crate::screens::{self, decide, side};
use crate::ui::field::{Field, FieldEvent};
use crate::ui::terminal;
use crate::ui::theme::{ActiveTheme as _, Theme};
use crate::ui::words::line;

/// A key that is held comes again earlier than this. Later, its end was not heard of, as when another
/// app came to the front.
const COMES_AGAIN: Duration = Duration::from_secs(2);
/// Long enough to read a sentence.
const SAYS_FOR: Duration = Duration::from_secs(8);

/// How often what depends on the time is looked at.
const TICK: Duration = Duration::from_secs(1);

const STAYS: &str = "This stays open, because you wrote something here. Press esc to close it.";

struct Layer {
    view: AnyView,
    focus: FocusHandle,
    /// Whether the person wrote something in it that would be lost.
    has_text: Option<HasText>,
    /// Where the keys went before.
    before: Option<FocusHandle>,
    /// Lists that open beside a button have no veil.
    is_light: bool,
}

type HasText = Box<dyn Fn(&App) -> bool>;

struct Said {
    text: SharedString,
    is_bad: bool,
    _gone: Task<()>,
}

pub struct Shell {
    focus: FocusHandle,
    scope: Scope,
    /// Not before the projects are known.
    has_arrived: bool,
    chosen: Option<TaskKey>,
    /// Where the chosen task was last, for when it leaves the board.
    place: Option<(Group, usize)>,
    folded: BTreeSet<GroupId>,
    pub(crate) columns: [ScrollHandle; 4],
    /// In a narrow window, the columns do not all have room.
    pub(crate) across: ScrollHandle,
    pub(crate) side_scroll: ScrollHandle,
    pub(crate) find: Option<Entity<Field>>,
    /// Where the button `More` is.
    pub(crate) more: Point<Pixels>,
    layers: Vec<Layer>,
    said: Option<Said>,
    /// When it came last, as long as it is held.
    enter: Option<Instant>,
    /// Only while somebody can see the window.
    ticks: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

struct TheShell(WeakEntity<Shell>);

impl Global for TheShell {}

/// Shows `view` over everything else, with the keys in it. This and the functions below can be
/// called from every view, because they wait until it is not being changed any more.
pub fn open<V: Render + Focusable>(view: Entity<V>, window: &mut Window, cx: &mut App) {
    put(view, false, None, window, cx);
}

/// As [`open`], for what the person writes in: a click beside it does not close it while it
/// `has_text`.
pub fn open_to_write<V: Render + Focusable>(
    view: Entity<V>,
    has_text: fn(&V, &App) -> bool,
    window: &mut Window,
    cx: &mut App,
) {
    let of = view.downgrade();
    let has_text = move |cx: &App| of.upgrade().is_some_and(|view| has_text(view.read(cx), cx));
    put(view, false, Some(Box::new(has_text)), window, cx);
}

/// Without a veil, for a menu.
pub fn open_menu<V: Render + Focusable>(view: Entity<V>, window: &mut Window, cx: &mut App) {
    put(view, true, None, window, cx);
}

fn put<V: Render + Focusable>(
    view: Entity<V>,
    is_light: bool,
    has_text: Option<HasText>,
    window: &mut Window,
    cx: &mut App,
) {
    with(window, cx, move |shell, window, cx| {
        let focus = view.focus_handle(cx);
        let before = window.focused(cx);
        window.focus(&focus, cx);
        shell.layers.push(Layer {
            view: view.into(),
            focus,
            has_text,
            before,
            is_light,
        });
        cx.notify();
    });
}

/// Closes what is in front.
pub fn close(window: &mut Window, cx: &mut App) {
    with(window, cx, Shell::close_top);
}

/// Closes this one, also if another one is in front of it by now.
pub fn close_view<V: 'static>(view: &WeakEntity<V>, window: &mut Window, cx: &mut App) {
    let view = view.entity_id();
    with(window, cx, move |shell, window, cx| {
        let mut layers = shell.layers.iter();
        if let Some(at) = layers.position(|layer| layer.view.entity_id() == view) {
            shell.close_at(at, window, cx);
        }
    });
}

/// One line at the bottom, for a while.
pub fn say(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let text = text.into();
    with(window, cx, move |shell, _, cx| shell.say(text, false, cx));
}

/// What did not work.
pub fn warn(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let text = text.into();
    with(window, cx, move |shell, _, cx| shell.say(text, true, cx));
}

pub fn with(
    window: &mut Window,
    cx: &mut App,
    change: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) + 'static,
) {
    let shell = cx.global::<TheShell>().0.clone();
    window.defer(cx, move |window, cx| {
        // The window can be closed by now.
        let _ = shell.update(cx, |shell, cx| change(shell, window, cx));
    });
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Theme::of(window.appearance()));
        cx.set_global(TheShell(cx.weak_entity()));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let nook = Nook::of(cx);
        let subscriptions = vec![
            cx.observe(&nook, |shell, nook, cx| shell.settle(&nook, cx)),
            cx.observe_window_appearance(window, |_, window, cx| {
                cx.set_global(Theme::of(window.appearance()));
                cx.refresh_windows();
            }),
            cx.observe_window_visibility(window, |shell, visibility, window, cx| {
                if visibility.is_visible() {
                    shell.follow_time(window, cx);
                }
            }),
            Self::let_enter_go(cx),
        ];
        let mut shell = Self {
            focus,
            scope: Scope::All,
            has_arrived: false,
            chosen: None,
            place: None,
            folded: BTreeSet::new(),
            columns: Default::default(),
            across: ScrollHandle::new(),
            side_scroll: ScrollHandle::new(),
            find: None,
            more: Point::default(),
            layers: Vec::new(),
            said: None,
            enter: None,
            ticks: None,
            _subscriptions: subscriptions,
        };
        shell.settle(&nook, cx);
        shell.follow_time(window, cx);
        shell
    }

    /// Draws again each time that a text about the time is another one, until the window is hidden.
    fn follow_time(&mut self, window: &Window, cx: &mut Context<Self>) {
        cx.notify();
        self.ticks = Some(cx.spawn_in(window, async move |shell, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let goes_on = shell.update_in(cx, |_, window, cx| {
                    if !window.is_visible() {
                        return false;
                    }
                    if Nook::of(cx).update(cx, Nook::tick) {
                        cx.notify();
                    }
                    true
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    /// Enter goes on to the next thing, and at last it decides. Held, it would do all of that with
    /// nothing read, so it has to be pressed for each.
    fn let_enter_go(cx: &mut Context<Self>) -> Subscription {
        let shell = cx.weak_entity();
        cx.intercept_keystrokes(move |event, _, cx| {
            let is_enter = event.keystroke.key == "enter" && !event.keystroke.modifiers.modified();
            let is_typed = event
                .context_stack
                .iter()
                .any(|it| it.contains(terminal::CONTEXT));
            if !is_enter || is_typed {
                return;
            }
            let now = cx.background_executor().now();
            let last = shell.update(cx, |shell, _| shell.enter.replace(now));
            let is_held = |last| now.saturating_duration_since(last) < COMES_AGAIN;
            if last.is_ok_and(|last| last.is_some_and(is_held)) {
                cx.stop_propagation();
            }
        })
    }

    #[must_use]
    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    #[must_use]
    pub fn chosen(&self) -> Option<&TaskKey> {
        self.chosen.as_ref()
    }

    /// Keeps the chosen task, or the one that came into its place.
    fn settle(&mut self, nook: &Entity<Nook>, cx: &mut Context<Self>) {
        let snapshot = nook.read(cx).snapshot().clone();
        let is_there = match &self.scope {
            Scope::Project(name) => snapshot.project(name).is_some(),
            Scope::Group(id) => snapshot.groups.iter().any(|group| group.id == *id),
            Scope::All => self.has_arrived,
        };
        if !is_there && let Some(project) = snapshot.projects.first() {
            self.scope = Scope::Project(project.key.project.clone());
            self.has_arrived = true;
        }
        let board = self.board(&snapshot);
        let spot = self.chosen.as_ref().and_then(|key| spot_of(&snapshot, key));
        if let Some(place) = spot.and_then(|spot| board.position(spot)) {
            self.place = Some(place);
        } else {
            let near = self.place.and_then(|place| board.near(place));
            let near = near.map(|(group, at)| board.column(group)[at]);
            let next = near.or_else(|| board.first());
            self.place = next.and_then(|spot| board.position(spot)).or(self.place);
            self.chosen = next.and_then(|spot| snapshot.key(spot));
        }
        cx.notify();
    }

    /// The columns as they are shown: what needs the person everywhere is one column.
    pub(crate) fn board(&self, snapshot: &Snapshot) -> Board<Spot> {
        snapshot.board(&self.scope)
    }

    pub(crate) fn go_to(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            self.chosen = None;
            self.place = None;
            self.find = None;
            for column in &self.columns {
                column.set_offset(gpui::Point::default());
            }
            let snapshot = Nook::read(cx).snapshot().clone();
            let first = self.board(&snapshot).first();
            self.place = first.and_then(|spot| self.board(&snapshot).position(spot));
            self.chosen = first.and_then(|spot| snapshot.key(spot));
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Shows the project of the task, and the task in it.
    pub fn show(&mut self, key: &TaskKey, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = Nook::read(cx).snapshot().clone();
        let is_here = spot_of(&snapshot, key)
            .is_some_and(|spot| self.board(&snapshot).position(spot).is_some());
        if !is_here {
            self.go_to(Scope::Project(key.project.clone()), window, cx);
        }
        self.choose(key.clone(), cx);
    }

    pub(crate) fn choose(&mut self, key: TaskKey, cx: &mut Context<Self>) {
        let snapshot = Nook::read(cx).snapshot().clone();
        let place = spot_of(&snapshot, &key).and_then(|spot| self.board(&snapshot).position(spot));
        if let Some((group, at)) = place {
            self.columns[group.column()].scroll_to_item(at);
            self.across.scroll_to_item(group.column());
            self.place = place;
        }
        self.chosen = Some(key);
        cx.notify();
    }

    pub(crate) fn is_folded(&self, group: &GroupId) -> bool {
        self.folded.contains(group)
    }

    pub(crate) fn fold(&mut self, group: &GroupId, cx: &mut Context<Self>) {
        if !self.folded.remove(group) {
            self.folded.insert(group.clone());
        }
        cx.notify();
    }

    /// The project that a new task or the lead is for.
    #[must_use]
    pub fn project<'a>(&self, snapshot: &'a Snapshot) -> Option<&'a ProjectView> {
        let of_group = |id: &GroupId| {
            let mut projects = snapshot.projects.iter();
            projects.find(|project| project.group.as_ref() == Some(id))
        };
        let of_chosen = self
            .chosen
            .as_ref()
            .and_then(|key| snapshot.project(&key.project));
        match &self.scope {
            Scope::Project(name) => snapshot.project(name),
            Scope::Group(id) => of_chosen.or_else(|| of_group(id)),
            Scope::All => of_chosen.or_else(|| snapshot.projects.first()),
        }
    }

    /// Whose lead can be talked to here.
    #[must_use]
    pub fn leads(&self, snapshot: &Snapshot) -> Option<LeadOf> {
        match &self.scope {
            Scope::Project(name) => snapshot
                .project(name)
                .map(|project| LeadOf::Project(project.key.clone())),
            Scope::Group(_) | Scope::All => None,
        }
    }

    /// Whether the one in front is of this kind.
    #[must_use]
    pub fn shows<V: 'static>(&self) -> bool {
        self.layers
            .last()
            .is_some_and(|layer| layer.view.clone().downcast::<V>().is_ok())
    }

    fn close_top(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.layers.len().checked_sub(1) {
            self.close_at(at, window, cx);
        }
    }

    fn close_at(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let layer = self.layers.remove(at);
        if let Some(above) = self.layers.get_mut(at) {
            above.before = layer.before;
        } else {
            let under = self.layers.last().map_or(&self.focus, |layer| &layer.focus);
            window.focus(layer.before.as_ref().unwrap_or(under), cx);
        }
        cx.notify();
    }

    /// For a click beside what is in front.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let top = self.layers.last().and_then(|layer| layer.has_text.as_ref());
        if top.is_some_and(|has_text| has_text(cx)) {
            self.say(STAYS.into(), false, cx);
        } else {
            self.close_top(window, cx);
        }
    }

    fn say(&mut self, text: SharedString, is_bad: bool, cx: &mut Context<Self>) {
        let gone = cx.spawn(async move |shell, cx| {
            cx.background_executor().timer(SAYS_FOR).await;
            let _ = shell.update(cx, |shell, cx| {
                shell.said = None;
                cx.notify();
            });
        });
        self.said = Some(Said {
            text,
            is_bad,
            _gone: gone,
        });
        cx.notify();
    }

    fn step(&mut self, (across, down): (isize, isize), cx: &mut Context<Self>) {
        let snapshot = Nook::read(cx).snapshot().clone();
        let board = self.board(&snapshot);
        let Some((group, at)) = self.place else {
            return;
        };
        let to = if across == 0 {
            let last = board.column(group).len().saturating_sub(1);
            Some((group, at.saturating_add_signed(down).min(last)))
        } else {
            // The next column that has a card.
            let mut column = group.column();
            loop {
                let Some(next) = column.checked_add_signed(across).filter(|next| *next < 4) else {
                    break None;
                };
                column = next;
                let group = Group::COLUMNS[column];
                if let Some(last) = board.column(group).len().checked_sub(1) {
                    break Some((group, at.min(last)));
                }
            }
        };
        let key = to.and_then(|(group, at)| board.column(group).get(at).copied());
        if let Some(key) = key.and_then(|spot| snapshot.key(spot)) {
            self.choose(key, cx);
        }
    }

    /// Goes through what needs the person in the order of the board, from the chosen one.
    fn next_waiting(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = next_waiting(self.chosen.as_ref(), by, cx) {
            self.show(&key, window, cx);
        }
    }

    fn next_project(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = Nook::read(cx).snapshot().clone();
        let all = side::scopes(&snapshot, |group| self.is_folded(group));
        let at = all
            .iter()
            .position(|scope| *scope == self.scope)
            .unwrap_or(0);
        let Some(length) = isize::try_from(all.len()).ok().filter(|length| *length > 0) else {
            return;
        };
        let next = at.cast_signed().saturating_add(by).rem_euclid(length);
        self.go_to(all[next.cast_unsigned()].clone(), window, cx);
    }

    fn act(&mut self, act: keys::Act, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.chosen.clone() {
            decide::start(&key, act.0, None, window, cx);
        }
    }

    pub(crate) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = match &self.find {
            Some(field) => field.clone(),
            None => cx.new(|cx| Field::new("Find a card by its title", cx)),
        };
        cx.subscribe_in(
            &field,
            window,
            |shell, field, event, window, cx| match event {
                FieldEvent::Changed => {
                    let words = field.read(cx).text().to_lowercase();
                    shell.choose_found(&words, cx);
                }
                FieldEvent::Submitted => {
                    window.focus(&shell.focus, cx);
                    shell.find = None;
                    cx.notify();
                }
            },
        )
        .detach();
        window.focus(&field.focus_handle(cx), cx);
        self.find = Some(field);
        cx.notify();
    }

    fn choose_found(&mut self, words: &str, cx: &mut Context<Self>) {
        let snapshot = Nook::read(cx).snapshot().clone();
        let all = self.board(&snapshot).in_list_order();
        let found = all.into_iter().find(|spot| {
            let task = snapshot.at(*spot);
            task.is_some_and(|(_, task)| task.title().to_lowercase().contains(words))
        });
        if let Some(key) = found.and_then(|spot| snapshot.key(spot)) {
            self.choose(key, cx);
        }
        cx.notify();
    }

    fn back(&mut self, _: &keys::Close, window: &mut Window, cx: &mut Context<Self>) {
        if self.layers.is_empty() {
            self.find = None;
            window.focus(&self.focus, cx);
            cx.notify();
        } else {
            self.close_top(window, cx);
        }
    }

    fn project_key(&self, cx: &App) -> Option<ProjectKey> {
        self.project(Nook::read(cx).snapshot())
            .map(|project| project.key.clone())
    }
}

/// From `from` on, or the first one.
#[must_use]
pub fn next_waiting(from: Option<&TaskKey>, by: isize, cx: &App) -> Option<TaskKey> {
    let waiting = Nook::read(cx).snapshot().waiting();
    let length = isize::try_from(waiting.len())
        .ok()
        .filter(|length| *length > 0)?;
    let at = from.and_then(|from| waiting.iter().position(|key| key == from));
    let next = match at {
        Some(at) => at.cast_signed().saturating_add(by).rem_euclid(length),
        None if by < 0 => length - 1,
        None => 0,
    };
    waiting.get(next.cast_unsigned()).cloned()
}

#[must_use]
pub fn spot_of(snapshot: &Snapshot, key: &TaskKey) -> Option<Spot> {
    let of = |project: &ProjectView| project.key == key.of_project();
    let project = snapshot.projects.iter().position(of)?;
    Some(Spot {
        project,
        task: key.task,
    })
}

/// The name of a place, as the sidebar has it.
#[must_use]
pub fn name_of(scope: &Scope, snapshot: &Snapshot) -> String {
    let project = |name: &ProjectName| {
        snapshot
            .project(name)
            .map_or_else(|| name.to_string(), |project| project.label.clone())
    };
    match scope {
        Scope::All => "Needs you".to_owned(),
        Scope::Project(name) => project(name),
        Scope::Group(id) => {
            let group = snapshot.groups.iter().find(|group| group.id == *id);
            group.map_or_else(|| id.to_string(), |group| group.name.to_string())
        }
    }
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn context(name: &str) -> KeyContext {
    let mut context = KeyContext::default();
    context.add(name.to_owned());
    context
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let board = div()
            .key_context(context("Board"))
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .on_action(cx.listener(|it, _: &keys::Left, _, cx| it.step((-1, 0), cx)))
            .on_action(cx.listener(|it, _: &keys::Right, _, cx| it.step((1, 0), cx)))
            .on_action(cx.listener(|it, _: &keys::Up, _, cx| it.step((0, -1), cx)))
            .on_action(cx.listener(|it, _: &keys::Down, _, cx| it.step((0, 1), cx)))
            .on_action(cx.listener(|it, _: &keys::PageUp, _, cx| it.step((0, -5), cx)))
            .on_action(cx.listener(|it, _: &keys::PageDown, _, cx| it.step((0, 5), cx)))
            .on_action(cx.listener(|it, _: &keys::First, _, cx| it.step((0, isize::MIN), cx)))
            .on_action(cx.listener(|it, _: &keys::Last, _, cx| it.step((0, isize::MAX), cx)))
            .on_action(cx.listener(|it, _: &keys::NextProject, window, cx| {
                it.next_project(1, window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::PreviousProject, window, cx| {
                it.next_project(-1, window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::OpenTask, window, cx| {
                if let Some(key) = it.chosen.clone() {
                    screens::task::open(key, window, cx);
                }
            }))
            .on_action(cx.listener(|it, act: &keys::Act, window, cx| it.act(*act, window, cx)))
            .on_action(cx.listener(|it, _: &keys::ShowMenu, window, cx| {
                let more = cx.new(|cx| screens::menu::Menu::new(it.chosen.clone(), it.more, cx));
                open_menu(more, window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::ReadIssue, window, cx| {
                if let Some(key) = it.chosen.clone() {
                    screens::issues::read_of_task(&key, window, cx);
                }
            }))
            .on_action(cx.listener(|it, _: &keys::OpenOnGitHub, window, cx| {
                if let Some(key) = it.chosen.clone() {
                    decide::open_on_github(&key, window, cx);
                }
            }))
            .child(self.sidebar(window, cx))
            .child(
                div().flex_1().min_w_0().p(px(10.)).pl_0().child(
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .rounded(px(14.))
                        .overflow_hidden()
                        .bg(theme.panel)
                        .child(self.head(window, cx))
                        .child(self.columns(window, cx)),
                ),
            );
        div()
            .id("nook")
            .key_context(context("nook"))
            .relative()
            .size_full()
            .bg(theme.rail)
            .text_color(theme.body)
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(|it, _: &keys::NextWaiting, window, cx| {
                it.next_waiting(1, window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::PreviousWaiting, window, cx| {
                it.next_waiting(-1, window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::NewTask, window, cx| {
                if let Some(project) = it.project_key(cx) {
                    screens::new_task::open(project, window, cx);
                }
            }))
            .on_action(cx.listener(|it, _: &keys::ShowIssues, window, cx| {
                if let Some(project) = it.project_key(cx) {
                    screens::issues::open(project, window, cx);
                }
            }))
            .on_action(cx.listener(|it, _: &keys::ShowLead, window, cx| {
                if let Some(of) = it.leads(Nook::read(cx).snapshot()) {
                    screens::talk::open_lead(of, window, cx);
                }
            }))
            .on_action(cx.listener(|it, _: &keys::ShowClosed, window, cx| {
                screens::closed::open(it.scope.clone(), window, cx);
            }))
            .on_action(|_: &keys::ShowUsage, window, cx| screens::usage::open(window, cx))
            .on_action(|_: &keys::ShowDevices, window, cx| screens::devices::open(window, cx))
            .on_action(|_: &keys::ShowHelp, window, cx| screens::help::open(window, cx))
            .on_action(cx.listener(|it, _: &keys::Find, window, cx| it.open_find(window, cx)))
            .on_action(|_: &keys::CloseWindow, window, _| window.remove_window())
            .on_action(|_: &keys::Minimize, window, _| window.minimize_window())
            .on_action(|_: &keys::ToggleFullScreen, window, _| window.toggle_fullscreen())
            .capture_key_up(cx.listener(|shell, event: &KeyUpEvent, _, _| {
                if event.keystroke.key == "enter" {
                    shell.enter = None;
                }
            }))
            .child(board)
            .children(self.layers.iter().enumerate().map(|(at, layer)| {
                let is_top = at + 1 == self.layers.len();
                div()
                    .id(("layer", at))
                    .key_context(context("Layer"))
                    .absolute()
                    .inset_0()
                    .occlude()
                    .when(!layer.is_light, |it| it.bg(theme.veil))
                    .p(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(is_top, |it| {
                        it.on_click(|_, window, cx| with(window, cx, Self::leave))
                    })
                    .child(layer.view.clone())
            }))
            .children(self.said.as_ref().map(|said| {
                let color = if said.is_bad { theme.red } else { theme.green };
                div()
                    .absolute()
                    .bottom(px(22.))
                    .left_0()
                    .right_0()
                    .px(px(40.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .max_w(px(900.))
                            .min_w_0()
                            .px(px(16.))
                            .py(px(9.))
                            .rounded(px(10.))
                            .bg(if theme.is_dark {
                                theme.chosen
                            } else {
                                theme.panel
                            })
                            .shadow(crate::ui::sheet::lift(theme.is_dark))
                            .child(line(said.text.clone(), 13., color)),
                    )
            }))
    }
}

#[cfg(test)]
mod tests;
