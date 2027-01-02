//! The window: the sidebar, the board, and what is open over them.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyView, App, AppContext as _, Context, Div, Entity, EntityId, FocusHandle, Focusable, Global,
    KeyContext, KeyUpEvent, Keystroke, ModifiersChangedEvent, MouseDownEvent, Pixels, Point,
    Render, ScrollHandle, SharedString, Subscription, Task, WeakEntity, Window, canvas, div,
    prelude::*, px,
};
use nook_app_model::nook_client::ui_settings::{self, KeyAction, Sequence};
use nook_app_model::nook_protocol::board::{Board, Group};
use nook_app_model::nook_protocol::lead::LeadOf;
use nook_app_model::nook_protocol::project::ProjectName;
use nook_app_model::nook_protocol::project::group::GroupId;
use nook_app_model::{LeadKey, ProjectKey, ProjectView, Scope, Snapshot, Spot, TaskKey};
use nook_words::say;

use crate::appearance;
use crate::keys;
use crate::nook::Nook;
use crate::open_at::OpenAt;
use crate::screens::menu::Menu;
use crate::screens::new_version::NewVersion;
use crate::screens::task::TaskWindow;
use crate::screens::{self, decide};
use crate::settings::in_use;
use crate::ui::button::button;
use crate::ui::field::{self, Field, FieldEvent};
use crate::ui::terminal;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{mono, told, words};
use crate::updates::Updates;
use places::Places;
use second_key::{FirstKey, Follows};
use typed::Typed;

/// A key that is held comes again earlier than this. Later, its end was not heard of, as when another
/// app came to the front.
const COMES_AGAIN: Duration = Duration::from_secs(2);
/// Long enough to read a sentence.
const SAYS_FOR: Duration = Duration::from_secs(8);

/// How often what depends on the time is looked at.
const TICK: Duration = Duration::from_secs(1);

/// Marks what the person sees in front, for the keys.
const FRONT: &str = "Front";

/// What closes a dialog that waits for an answer: esc, or a click.
const CLOSING: u64 = 1;

fn stays() -> &'static str {
    say!("This stays open, because you wrote something here. Press esc to close it.")
}

struct Layer {
    view: AnyView,
    focus: FocusHandle,
    /// Where the keys go while it is in front.
    keys: FocusHandle,
    /// Whether the person wrote something in it that would be lost.
    has_text: Option<HasText>,
    /// Lists that open beside a button have no veil.
    is_light: bool,
}

type Does = dyn Fn(&mut Window, &mut App);
type HasText = Box<dyn Fn(&App) -> bool>;

struct Said {
    text: SharedString,
    is_bad: bool,
    offers: Option<Offer>,
    _gone: Task<()>,
}

/// What a person can do about it, for the button beside it.
#[derive(Clone)]
struct Offer {
    name: SharedString,
    does: Rc<Does>,
}

struct Down {
    key: Keystroke,
    at: Instant,
    /// It came again without the person.
    is_held: bool,
}

pub struct Shell {
    focus: FocusHandle,
    /// Where the keys go while the board is in front.
    keys: FocusHandle,
    scope: Scope,
    /// Not before the projects are known.
    has_arrived: bool,
    chosen: Option<TaskKey>,
    /// Where the person was before the app started again, until that is there.
    comes_from: Option<OpenAt>,
    /// Where the chosen task was last, for when it leaves the board.
    place: Option<(Group, usize)>,
    folded: BTreeSet<GroupId>,
    pub(crate) columns: [ScrollHandle; 4],
    /// In a narrow window, the columns do not all have room.
    pub(crate) across: ScrollHandle,
    pub(crate) side_scroll: ScrollHandle,
    pub(crate) find: Entity<Field>,
    /// How much room the head has for it.
    pub(crate) find_room: Pixels,
    /// Whether the head has room for `Closed tasks`, which otherwise is in the menu.
    pub(crate) shows_closed: bool,
    /// Where the button `More` is.
    pub(crate) more: Point<Pixels>,
    layers: Vec<Layer>,
    said: Option<Said>,
    /// The last key, as long as it is held.
    down: Option<Down>,
    first_key: Option<FirstKey>,
    /// The last [`Typed::touches`], and what was said, when the person wanted to leave.
    wants_to_leave: Option<(u64, SharedString)>,
    typed: Typed,
    pub(crate) places: Places,
    pub(crate) hides_sidebar: bool,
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
        if let Some(keys) = window.focused(cx) {
            *shell.keys() = keys;
        }
        let focus = view.focus_handle(cx);
        window.focus(&focus, cx);
        shell.layers.push(Layer {
            view: view.into(),
            keys: focus.clone(),
            focus,
            has_text,
            is_light,
        });
        cx.notify();
    });
}

/// Closes what is in front.
pub fn close(window: &mut Window, cx: &mut App) {
    with(window, cx, Shell::close_top);
}

/// Closes this one after an answer, also if another one is in front of it by now.
pub fn close_view<V: 'static>(view: &WeakEntity<V>, window: &mut Window, cx: &mut App) {
    close_then(view, window, cx, |_, _, _, _| {});
}

/// As [`close_view`]. `then` learns whether it was in front. If not, the person has closed it or
/// went on to something else, and nothing may come in their way.
pub fn close_then<V: 'static>(
    view: &WeakEntity<V>,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(bool, &mut Shell, &mut Window, &mut Context<Shell>) + 'static,
) {
    let view = view.entity_id();
    with(window, cx, move |shell, window, cx| {
        let at = shell.place_of(view);
        let was_in_front = at.is_some_and(|at| at + 1 == shell.layers.len());
        if let Some(at) = at {
            shell.close_at(at, window, cx);
        }
        if was_in_front {
            shell.hush(cx);
        }
        then(was_in_front, shell, window, cx);
    });
}

/// What the person types just now was for something that is over, so it goes nowhere.
pub fn hush(window: &mut Window, cx: &mut App) {
    with(window, cx, |shell, _, cx| shell.hush(cx));
}

/// How often the person did something so far, for [`Shell::went_on`].
#[must_use]
pub fn touches(cx: &App) -> u64 {
    let shell = cx.global::<TheShell>().0.upgrade();
    shell.map_or(0, |shell| shell.read(cx).typed.touches())
}

/// Lets the keys go to this part of the `view`, for everything that the person did not do just now:
/// if something else is in front, they go there once it is closed.
pub fn give_keys<V: 'static>(
    view: &WeakEntity<V>,
    part: FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let view = view.entity_id();
    with(window, cx, move |shell, window, cx| {
        let Some(at) = shell.place_of(view) else {
            return;
        };
        if at + 1 == shell.layers.len() {
            window.focus(&part, cx);
        }
        shell.layers[at].keys = part;
    });
}

/// Opens the window of the task, over the board of its project.
pub fn open_task(key: TaskKey, window: &mut Window, cx: &mut App) {
    with(window, cx, move |shell, window, cx| {
        shell.show(&key, window, cx);
        screens::task::open(key, window, cx);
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

/// What did not work, with a button for what a person can do about it.
pub fn warn_and_offer(
    text: impl Into<SharedString>,
    name: impl Into<SharedString>,
    does: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let text = text.into();
    let offer = Offer {
        name: name.into(),
        does: Rc::new(does),
    };
    with(window, cx, move |shell, _, cx| {
        shell.say(text, true, cx);
        if let Some(said) = &mut shell.said {
            said.offers = Some(offer);
        }
    });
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
    /// `None` without a window.
    #[must_use]
    pub fn current(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<TheShell>()?.0.upgrade()
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        appearance::follow(window.appearance(), cx);
        window.on_window_should_close(cx, crate::window::leave);
        cx.set_global(TheShell(cx.weak_entity()));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let nook = Nook::of(cx);
        let find = cx.new(|cx| Field::new(|| say!("Find a task"), cx));
        let subscriptions = vec![
            cx.subscribe_in(&find, window, |shell, _, event, window, cx| match event {
                FieldEvent::Changed => shell.choose_found(cx),
                FieldEvent::Submitted => shell.go_to_found(window, cx),
            }),
            cx.observe(&nook, |shell, nook, cx| shell.settle(&nook, cx)),
            cx.observe(&Updates::of(cx), |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, window, cx| {
                appearance::follow(window.appearance(), cx);
            }),
            cx.observe_window_visibility(window, |shell, visibility, window, cx| {
                if visibility.is_visible() {
                    shell.follow_time(window, cx);
                }
            }),
            cx.observe_window_activation(window, |shell, window, cx| {
                // That a key goes up is not heard of in another app.
                if !window.is_window_active() {
                    shell.hide_numbers(cx);
                }
            }),
            Self::heed_keys(cx),
            Self::heed_second_keys(cx),
            cx.observe_pending_input(window, |_, _, cx| cx.notify()),
            Self::keep_keys_in_front(cx),
            Self::let_keys_go(cx),
        ];
        let mut shell = Self {
            keys: focus.clone(),
            focus,
            scope: Scope::All,
            has_arrived: false,
            chosen: None,
            comes_from: cx.has_global::<OpenAt>().then(|| cx.remove_global()),
            place: None,
            folded: BTreeSet::new(),
            columns: Default::default(),
            across: ScrollHandle::new(),
            side_scroll: ScrollHandle::new(),
            find,
            find_room: px(0.),
            shows_closed: false,
            more: Point::default(),
            layers: Vec::new(),
            said: None,
            down: None,
            first_key: None,
            wants_to_leave: None,
            typed: Typed::default(),
            places: Places::new(cx.focus_handle()),
            hides_sidebar: false,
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

    /// Has to be the first one that hears of a key.
    fn heed_keys(cx: &mut Context<Self>) -> Subscription {
        let shell = cx.weak_entity();
        cx.intercept_keystrokes(move |event, _, cx| {
            let now = cx.background_executor().now();
            let goes_nowhere =
                shell.update(cx, |shell, _| shell.typed.press(&event.keystroke, now));
            if goes_nowhere.unwrap_or(false) {
                cx.stop_propagation();
            }
        })
    }

    pub(crate) fn hush(&mut self, cx: &App) {
        self.typed.hush(cx.background_executor().now());
    }

    /// Whether the person did something since these `touches` other than closing a dialog, if there
    /// was one.
    pub(crate) fn went_on(&self, touches: u64, had_dialog: bool) -> bool {
        let own = if had_dialog { CLOSING } else { 0 };
        self.typed.touches() > touches + own
    }

    /// What a key does is about what the person sees in front. This holds wherever the keys would go,
    /// so that none of them decides about a task that is hidden.
    fn keep_keys_in_front(cx: &mut Context<Self>) -> Subscription {
        let shell = cx.weak_entity();
        let mut is_again = false;
        cx.intercept_keystrokes(move |event, window, cx| {
            let was_again = std::mem::take(&mut is_again);
            if event.context_stack.iter().any(|it| it.contains(FRONT)) {
                return;
            }
            cx.stop_propagation();
            let _ = shell.update(cx, |shell, cx| shell.focus_front(window, cx));
            // Once, so that it ends also if nothing in front takes keys.
            if !was_again {
                is_again = true;
                let key = event.keystroke.clone();
                window.defer(cx, move |window, cx| {
                    window.dispatch_keystroke(key, cx);
                });
            }
        })
    }

    fn focus_front(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let board = if self.is_choosing_place() {
            &self.places.keys
        } else {
            &self.focus
        };
        let front = self.layers.last().map_or(board, |layer| &layer.focus);
        window.focus(front, cx);
    }

    fn keys(&mut self) -> &mut FocusHandle {
        let front = self.layers.last_mut();
        front.map_or(&mut self.keys, |layer| &mut layer.keys)
    }

    /// Lets the keys go to this part of the board, once that is in front.
    fn focus_on_board(&mut self, part: FocusHandle, window: &mut Window, cx: &mut Context<Self>) {
        if self.layers.is_empty() {
            window.focus(&part, cx);
        }
        self.keys = part;
        self.places.leave();
        cx.notify();
    }

    fn place_of(&self, view: EntityId) -> Option<usize> {
        let mut layers = self.layers.iter();
        layers.position(|layer| layer.view.entity_id() == view)
    }

    /// Enter goes on to the next thing, and at last it decides. Held, it would do all of that with
    /// nothing read, so it has to be pressed for each. So has space in the settings.
    fn let_keys_go(cx: &mut Context<Self>) -> Subscription {
        let shell = cx.weak_entity();
        cx.intercept_keystrokes(move |event, _, cx| {
            let is_in = |name| event.context_stack.iter().any(|it| it.contains(name));
            // That of a key that did not go to what is in front comes once more.
            if is_in(terminal::CONTEXT) || !is_in(FRONT) {
                return;
            }
            let (key, now) = (event.keystroke.clone(), cx.background_executor().now());
            let goes_on = match key.key.as_str() {
                "enter" => !(key.modifiers.shift || key.modifiers.alt || key.modifiers.control),
                "space" => is_in("Settings") && !is_in(field::CONTEXT),
                _ => false,
            };
            let is_held = shell.update(cx, |shell, _| {
                let is_held = { shell.down.as_ref() }.is_some_and(|it| {
                    it.key == key && now.saturating_duration_since(it.at) < COMES_AGAIN
                });
                let at = now;
                shell.down = Some(Down { key, at, is_held });
                is_held
            });
            if goes_on && is_held.unwrap_or(false) {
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
        self.come_back(&snapshot);
        let is_there = self.is_there(&self.scope, &snapshot);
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

    /// To the board where the person was, and as soon as its tasks are there to the chosen one.
    fn come_back(&mut self, snapshot: &Snapshot) {
        let Some(from) = self.comes_from.take() else {
            return;
        };
        if snapshot.projects.is_empty() {
            self.comes_from = Some(from);
            return;
        }
        if !self.has_arrived {
            let scope = from.scope();
            if scope == Scope::All || self.is_there(&scope, snapshot) {
                (self.scope, self.has_arrived) = (scope, true);
            }
        }
        let Some(key) = from.task() else {
            return;
        };
        match snapshot.project(&key.project) {
            Some(project) if project.tasks().next().is_none() => self.comes_from = Some(from),
            _ => self.chosen = Some(key.clone()),
        }
    }

    fn is_there(&self, scope: &Scope, snapshot: &Snapshot) -> bool {
        match scope {
            Scope::Project(name) => snapshot.project(name).is_some(),
            Scope::Group(id) => snapshot.groups.iter().any(|group| group.id == *id),
            Scope::All => self.has_arrived,
        }
    }

    /// The columns as they are shown: what needs the person everywhere is one column.
    pub(crate) fn board(&self, snapshot: &Snapshot) -> Board<Spot> {
        snapshot.board(&self.scope)
    }

    pub(crate) fn go_to(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        self.show_board(scope, cx);
        self.focus_on_board(self.focus.clone(), window, cx);
    }

    /// The keys stay where they are.
    fn show_board(&mut self, scope: Scope, cx: &mut Context<Self>) {
        self.comes_from = None;
        if self.scope != scope {
            self.scope = scope;
            self.chosen = None;
            self.place = None;
            self.empty_find(cx);
            for column in &self.columns {
                column.set_offset(gpui::Point::default());
            }
            let snapshot = Nook::read(cx).snapshot().clone();
            let first = self.board(&snapshot).first();
            self.place = first.and_then(|spot| self.board(&snapshot).position(spot));
            self.chosen = first.and_then(|spot| snapshot.key(spot));
        }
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
        self.comes_from = None;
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

    /// Whose lead `i p` and whose terminal `! p` is about: that of the board, or that of the chosen task.
    fn project_to_talk_to<'a>(&self, snapshot: &'a Snapshot) -> Option<&'a ProjectView> {
        let of_chosen = || snapshot.project(&self.chosen.as_ref()?.project);
        match &self.scope {
            Scope::Project(name) => snapshot.project(name),
            Scope::Group(_) | Scope::All => of_chosen(),
        }
    }

    fn talk_to_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = Nook::read(cx).snapshot().clone();
        let of = self.project_to_talk_to(&snapshot);
        match of.map(|project| LeadOf::Project(project.key.project.clone())) {
            Some(of) => Self::talk_to_lead(of, &snapshot, window, cx),
            None => self.say(say!("No project is chosen here.").into(), true, cx),
        }
    }

    fn talk_to_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = Nook::read(cx).snapshot().clone();
        let project = self.project_to_talk_to(&snapshot);
        let group = match &self.scope {
            Scope::Group(id) => Some(id),
            Scope::Project(_) | Scope::All => project.and_then(|it| it.group.as_ref()),
        };
        match group {
            Some(id) => Self::talk_to_lead(LeadOf::Group(id.clone()), &snapshot, window, cx),
            None if project.is_some() => {
                self.say(say!("This project is in no group.").into(), true, cx);
            }
            None => self.say(say!("No project is chosen here.").into(), true, cx),
        }
    }

    fn open_terminal_of_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = Nook::read(cx).snapshot().clone();
        match self.project_to_talk_to(&snapshot) {
            Some(project) => screens::talk::open_terminal(project.key.terminal(), window, cx),
            None => self.say(say!("No project is chosen here.").into(), true, cx),
        }
    }

    fn talk_to_lead(of: LeadOf, snapshot: &Snapshot, window: &mut Window, cx: &mut App) {
        let machine = snapshot.machine.clone();
        screens::talk::open_lead(LeadKey { machine, of }, window, cx);
    }

    /// Whose lead can be talked to here.
    #[must_use]
    pub fn leads(&self, snapshot: &Snapshot) -> Option<LeadKey> {
        let of = match &self.scope {
            Scope::Project(name) => LeadOf::Project(snapshot.project(name)?.key.project.clone()),
            Scope::Group(id) => {
                let group = snapshot.groups.iter().find(|group| group.id == *id)?;
                LeadOf::Group(group.id.clone())
            }
            Scope::All => return None,
        };
        let machine = snapshot.machine.clone();
        Some(LeadKey { machine, of })
    }

    /// What is in front, if it is of this kind.
    #[must_use]
    pub fn front<V: 'static>(&self) -> Option<Entity<V>> {
        self.layers.last()?.view.clone().downcast::<V>().ok()
    }

    #[must_use]
    pub fn is_board_in_front(&self) -> bool {
        self.layers.is_empty()
    }

    pub(crate) fn close_top(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.layers.len().checked_sub(1) {
            self.close_at(at, window, cx);
        }
    }

    fn close_at(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.layers.remove(at);
        if at == self.layers.len() {
            let keys = self.keys().clone();
            window.focus(&keys, cx);
        }
        cx.notify();
    }

    /// Whether the person wrote something in what is open that would be lost.
    pub(crate) fn has_text(&self, cx: &App) -> bool {
        self.layers.iter().any(|layer| {
            let task = layer.view.clone().downcast::<TaskWindow>();
            layer.has_text.as_ref().is_some_and(|it| it(cx))
                || task.is_ok_and(|task| task.read(cx).is_writing_note(cx))
        })
    }

    /// Whether the app can start again under the eyes of the person: nothing is open but the dialog
    /// about that, and they do nothing right now.
    #[must_use]
    pub fn is_at_rest(cx: &App) -> bool {
        if Nook::read(cx).is_sending() {
            return false;
        }
        let Some(shell) = Self::current(cx) else {
            return true;
        };
        let shell = shell.read(cx);
        let is_clear = match shell.layers.len() {
            0 => true,
            1 => shell.front::<NewVersion>().is_some(),
            _ => false,
        };
        is_clear
            && !shell.is_choosing_place()
            && shell.searched(cx).is_none()
            && shell.typed.rests(cx.background_executor().now())
    }

    /// Before the window goes away: what the person only read ends, such as a conversation, and what
    /// they wrote in is there again with the window.
    pub(crate) fn leave_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_text = |layer: &Layer| layer.has_text.as_ref().is_some_and(|it| it(cx));
        self.layers.retain(has_text);
        let keys = self.keys().clone();
        window.focus(&keys, cx);
        cx.notify();
    }

    /// For a click beside what is in front.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let top = self.layers.last().and_then(|layer| layer.has_text.as_ref());
        if top.is_some_and(|has_text| has_text(cx)) {
            self.say(stays().into(), false, cx);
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
            offers: None,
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

    fn act(&mut self, act: keys::Act, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.chosen.clone() {
            decide::start(&key, act.0, None, window, cx);
        }
    }

    /// What the person looks for, in small letters.
    pub(crate) fn searched(&self, cx: &App) -> Option<String> {
        let words = self.find.read(cx).text().trim().to_lowercase();
        (!words.is_empty()).then_some(words)
    }

    pub(crate) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_on_board(self.find.focus_handle(cx), window, cx);
    }

    /// The card is chosen already.
    fn go_to_found(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_found(cx);
        self.focus_on_board(self.focus.clone(), window, cx);
    }

    fn choose_found(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(key) = self.found(cx).into_iter().next() {
            self.choose(key, cx);
        }
    }

    /// In the order of the board. None without a search.
    fn found(&self, cx: &App) -> Vec<TaskKey> {
        let Some(words) = self.searched(cx) else {
            return Vec::new();
        };
        let snapshot = Nook::read(cx).snapshot();
        let all = self.board(snapshot).in_list_order().into_iter();
        let found = all.filter(|spot| {
            let task = snapshot.at(*spot);
            task.is_some_and(|(_, task)| task.title().to_lowercase().contains(&words))
        });
        found.filter_map(|spot| snapshot.key(spot)).collect()
    }

    /// From the chosen task on, and from the last one to the first.
    fn next_found(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.searched(cx).is_none() {
            // Its key can be that of something else then.
            return cx.propagate();
        }
        let found = self.found(cx);
        if let Some(key) = next_of(&found, self.chosen.as_ref(), by) {
            self.choose(key, cx);
        }
    }

    /// The first press only asks, as long as nothing else is pressed.
    fn leave_nook(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let touches = self.typed.touches();
        if self.down.as_ref().is_some_and(|it| it.is_held) {
            // That was nothing else than the press before.
            if let Some((before, _)) = &mut self.wants_to_leave {
                *before = touches;
            }
            return;
        }
        let keys = self.leave_keys(cx);
        // Two keys can be one after the other.
        let pressed = { keys.iter() }.map(|it| if it.then.is_some() { 2 } else { 1 });
        let most = pressed.max().unwrap_or(1);
        let is_asked = { self.wants_to_leave.as_ref() }.is_some_and(|(before, asks)| {
            let is_shown = self.said.as_ref().is_some_and(|said| said.text == *asks);
            is_shown && touches <= before + most
        });
        if is_asked {
            self.wants_to_leave = None;
            return window.dispatch_action(Box::new(keys::CloseWindow), cx);
        }
        let asks = say!(
            "Press {key} again to leave nook. The tasks keep running.",
            key = keys.first().map_or_else(String::new, ToString::to_string)
        );
        let asks = SharedString::from(asks);
        self.wants_to_leave = Some((touches, asks.clone()));
        self.say(asks, false, cx);
    }

    fn leave_keys(&self, cx: &App) -> Vec<Sequence> {
        let place = if self.is_choosing_place() {
            ui_settings::Window::Projects
        } else {
            ui_settings::Window::Board
        };
        let keys = in_use(cx).keys().on(place);
        keys.of(KeyAction::Leave).to_vec()
    }

    pub(crate) fn switch_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hides_sidebar = !self.hides_sidebar;
        if self.hides_sidebar && self.is_choosing_place() {
            self.go_to(self.scope.clone(), window, cx);
        }
        cx.notify();
    }

    pub(crate) fn empty_find(&mut self, cx: &mut Context<Self>) {
        self.find.update(cx, |find, cx| find.set_text("", cx));
        cx.notify();
    }

    pub(crate) fn open_card(&mut self, key: TaskKey, window: &mut Window, cx: &mut Context<Self>) {
        self.choose(key.clone(), cx);
        // With the keys in the search, a letter would go there after the task.
        self.focus_on_board(self.focus.clone(), window, cx);
        screens::task::open(key, window, cx);
    }

    fn back(&mut self, _: &keys::Close, window: &mut Window, cx: &mut Context<Self>) {
        if !self.layers.is_empty() {
            self.close_top(window, cx);
        } else if self.is_choosing_place() {
            self.leave_places(window, cx);
        } else if !self.find.read(cx).text().is_empty() {
            self.empty_find(cx);
        } else {
            self.focus_on_board(self.focus.clone(), window, cx);
        }
    }

    pub(crate) fn new_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = self.project_key(cx) {
            screens::new_task::open(project, window, cx);
        }
    }

    fn project_key(&self, cx: &App) -> Option<ProjectKey> {
        self.project(Nook::read(cx).snapshot())
            .map(|project| project.key.clone())
    }
}

/// What needs the person after `task`, in the order in which [`next_waiting`] goes through it.
#[must_use]
pub fn waiting_after(task: &TaskKey, cx: &App) -> Vec<TaskKey> {
    let mut waiting = Nook::read(cx).snapshot().waiting();
    if let Some(at) = waiting.iter().position(|key| key == task) {
        waiting.rotate_left(at);
        waiting.remove(0);
    }
    waiting
}

/// From `from` on, or the first one.
#[must_use]
pub fn next_waiting(from: Option<&TaskKey>, by: isize, cx: &App) -> Option<TaskKey> {
    next_of(&Nook::read(cx).snapshot().waiting(), from, by)
}

/// After the last one comes the first.
fn next_of(all: &[TaskKey], from: Option<&TaskKey>, by: isize) -> Option<TaskKey> {
    let length = isize::try_from(all.len())
        .ok()
        .filter(|length| *length > 0)?;
    let at = from.and_then(|from| all.iter().position(|key| key == from));
    let next = match at {
        Some(at) => at.cast_signed().saturating_add(by).rem_euclid(length),
        None if by < 0 => length - 1,
        None => 0,
    };
    all.get(next.cast_unsigned()).cloned()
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
        Scope::All => say!("Needs you").to_owned(),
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

fn context(name: &'static str, is_in_front: bool) -> KeyContext {
    let mut context = KeyContext::default();
    context.add(name);
    if is_in_front {
        context.add(FRONT);
    }
    context
}

/// Counts every click. The root itself does not hear of those on a layer, which covers it.
fn clicks(cx: &Context<Shell>) -> impl IntoElement {
    let shell = cx.weak_entity();
    let listen = move |_, (), window: &mut Window, _: &mut App| {
        window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
            if phase.capture() {
                let now = cx.background_executor().now();
                let _ = shell.update(cx, |shell, _| shell.typed.click(now));
                second_key::forget(window, cx);
            }
        });
    };
    canvas(|_, _, _| {}, listen).absolute().size_0()
}

/// At the bottom, after the first of two keys.
fn what_follows(first: &str, follows: &[Follows], cx: &App) -> Div {
    let theme = cx.theme();
    let follows = follows.iter().map(|it| {
        { div().flex().items_center().gap(px(7.)) }
            .child(mono(it.key.clone(), 12.5, theme.ink))
            .child(words(it.does.clone(), 13., theme.muted))
    });
    at_the_bottom(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(18.))
            .gap_y(px(4.))
            .child(mono(format!("{first} …"), 12.5, theme.blue))
            .children(follows),
        cx,
    )
}

fn at_the_bottom(content: impl IntoElement, cx: &App) -> Div {
    let theme = cx.theme();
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
                .child(content),
        )
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let follows = self.what_follows(window, cx);
        let board = div()
            .key_context(context("Board", self.layers.is_empty()))
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .on_action(cx.listener(|it, _: &keys::Left, _, cx| it.step((-1, 0), cx)))
            .on_action(cx.listener(|it, _: &keys::Right, _, cx| it.step((1, 0), cx)))
            .on_action(cx.listener(|it, _: &keys::Up, _, cx| it.step((0, -1), cx)))
            .on_action(cx.listener(|it, _: &keys::Down, _, cx| it.step((0, 1), cx)))
            .on_action(cx.listener(|it, _: &keys::PageUp, _, cx| it.step((0, -3), cx)))
            .on_action(cx.listener(|it, _: &keys::PageDown, _, cx| it.step((0, 3), cx)))
            .on_action(cx.listener(|it, _: &keys::First, _, cx| it.step((0, isize::MIN), cx)))
            .on_action(cx.listener(|it, _: &keys::Last, _, cx| it.step((0, isize::MAX), cx)))
            .on_action(cx.listener(|it, _: &keys::NextProject, window, cx| {
                it.next_place(1, window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::PreviousProject, window, cx| {
                it.next_place(-1, window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::SwitchPlaces, window, cx| {
                it.switch_places(window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::SwitchSidebar, window, cx| {
                it.switch_sidebar(window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::Leave, window, cx| it.leave_nook(window, cx)))
            .on_action(cx.listener(|it, _: &keys::NextFound, _, cx| it.next_found(1, cx)))
            .on_action(cx.listener(|it, _: &keys::PreviousFound, _, cx| it.next_found(-1, cx)))
            .on_action(cx.listener(|it, _: &keys::TalkToProject, window, cx| {
                it.talk_to_project(window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::TalkToGroup, window, cx| {
                it.talk_to_group(window, cx);
            }))
            .on_action(cx.listener(
                |it, _: &keys::OpenTerminalOfTask, window, cx| match &it.chosen {
                    Some(key) => screens::talk::open_terminal_of_task(key, window, cx),
                    None => it.say(say!("No task is chosen here.").into(), true, cx),
                },
            ))
            .on_action(
                cx.listener(|it, _: &keys::OpenTerminalOfProject, window, cx| {
                    it.open_terminal_of_project(window, cx);
                }),
            )
            .on_action(cx.listener(|it, number: &keys::Number, window, cx| {
                it.go_to_number(number.0, window, cx);
            }))
            .on_action(cx.listener(|it, _: &keys::OpenTask, window, cx| {
                if let Some(key) = it.chosen.clone() {
                    it.open_card(key, window, cx);
                }
            }))
            .on_action(
                cx.listener(|it, _: &keys::GoToFound, window, cx| it.go_to_found(window, cx)),
            )
            .on_action(cx.listener(|it, act: &keys::Act, window, cx| it.act(*act, window, cx)))
            .on_action(cx.listener(|it, _: &keys::ShowMenu, window, cx| {
                let (chosen, has_closed) = (it.chosen.clone(), !it.shows_closed);
                let more = cx.new(|cx| Menu::new(chosen, has_closed, it.more, cx));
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
            .children((!self.hides_sidebar).then(|| self.sidebar(window, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .p(px(10.))
                    .when(!self.hides_sidebar, Styled::pl_0)
                    .child(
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
            .key_context("nook")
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
            .on_action(cx.listener(|it, _: &keys::NewTask, window, cx| it.new_task(window, cx)))
            .on_action(cx.listener(|it, _: &keys::ShowIssues, window, cx| {
                if let Some(project) = it.project_key(cx) {
                    screens::issues::open(project, window, cx);
                }
            }))
            .on_action(cx.listener(|it, _: &keys::UpdateBase, window, cx| {
                if let Some(project) = it.project_key(cx) {
                    screens::project::update_base(&project, window, cx);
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
            .on_action(|_: &keys::LookForVersion, window, cx| {
                screens::new_version::open(window, cx);
            })
            .on_action(|_: &keys::ShowSettings, window, cx| screens::settings::open(window, cx))
            .on_action(|_: &keys::ShowHelp, window, cx| screens::help::open(window, cx))
            .on_action(cx.listener(|it, _: &keys::Find, window, cx| it.open_find(window, cx)))
            .on_action(|_: &keys::CloseWindow, window, cx| crate::window::close(window, cx))
            .on_action(|_: &keys::Minimize, window, _| window.minimize_window())
            .on_action(|_: &keys::ToggleFullScreen, window, _| window.toggle_fullscreen())
            .capture_key_up(cx.listener(|shell, event: &KeyUpEvent, _, _| {
                shell.down.take_if(|it| it.key.key == event.keystroke.key);
            }))
            // macOS does not say that a key went up while `cmd` was down.
            .on_modifiers_changed(cx.listener(|shell, event: &ModifiersChangedEvent, _, cx| {
                if !event.modifiers.platform {
                    shell.down = None;
                }
                shell.heed_modifiers(event.modifiers, cx);
            }))
            .child(board)
            .child(clicks(cx))
            .children(self.layers.iter().enumerate().map(|(at, layer)| {
                let is_top = at + 1 == self.layers.len();
                div()
                    .id(("layer", at))
                    .key_context(context("Layer", is_top))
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
            .children(
                follows
                    .as_ref()
                    .map(|(first, follows)| what_follows(first, follows, cx)),
            )
            .children(
                self.said
                    .as_ref()
                    .filter(|_| follows.is_none())
                    .map(|said| {
                        let color = if said.is_bad { theme.red } else { theme.green };
                        let text = told(&said.text, 13., color).truncate();
                        let offer = said.offers.clone().map(|offer| {
                            button("offer", offer.name)
                                .height(px(28.))
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.said = None;
                                    (offer.does)(window, cx);
                                }))
                        });
                        let text = div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .child(text)
                            .children(offer);
                        at_the_bottom(text, cx)
                    }),
            )
    }
}

pub(crate) mod places;
mod second_key;
mod typed;

#[cfg(test)]
pub(crate) mod tests;
