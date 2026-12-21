//! The list of projects: which side has the keys, what its keys and the mouse do,
//! and where a task began to need the user.

use nook_core::project::ProjectName;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::{Position, Rect};

use crate::app::{App, Bottom, Group, LeaveKey};
use crate::input::LETTER_HINT;
use crate::project_form::Change;

/// How wide the list is, with its rule at the right edge.
pub(crate) const LIST_WIDTH: u16 = 22;

/// The width from which the list stands beside the board. Below it, the list is
/// over the board while it has the keys.
pub(crate) const DOCK_WIDTH: u16 = 118;

/// What the list of projects remembers apart from the projects.
#[derive(Debug)]
pub(crate) struct ProjectList {
    /// Whether the user hid the list that stands beside the board.
    hidden: bool,
    /// Whether the screen was wide enough to have the list beside the board the
    /// last time it was drawn.
    pub(crate) is_wide: bool,
    /// The first project that is shown.
    pub(crate) scroll: usize,
}

impl Default for ProjectList {
    fn default() -> Self {
        Self {
            hidden: false,
            is_wide: true,
            scroll: 0,
        }
    }
}

/// Where things were drawn the last time, for the mouse.
#[derive(Debug, Default)]
pub(crate) struct ProjectHits {
    /// The list, if it is drawn.
    pub(crate) area: Option<Rect>,
    /// The two rows of each project.
    pub(crate) rows: Vec<(Rect, ProjectName)>,
    /// What opens the list when a click is on it: the name of the project and what
    /// is said about the others, in the first row.
    pub(crate) opens: Vec<Rect>,
    /// `+ add a project`, which a click takes for `n`.
    pub(crate) add: Option<Rect>,
}

/// What is going on in the projects other than the shown one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Elsewhere {
    /// How many tasks need the user.
    pub(crate) waiting: usize,
    /// Whether a task began to need the user in one of them since its board was
    /// last open.
    pub(crate) is_marked: bool,
}

impl App {
    /// Whether the keys go to the list of projects. With no project, they always do.
    pub(crate) fn list_has_keys(&self) -> bool {
        self.choosing.is_some() || self.spaces.is_empty()
    }

    /// Whether the list stands beside the board.
    pub(crate) fn is_docked(&self) -> bool {
        self.projects.is_wide && (!self.projects.hidden || self.spaces.is_empty())
    }

    /// Whether the list is drawn: beside the board, or over it while it has the
    /// keys.
    pub(crate) fn shows_the_list(&self) -> bool {
        self.is_docked() || (!self.projects.is_wide && self.list_has_keys())
    }

    /// The tasks that need the user in the projects other than the shown one.
    pub(crate) fn elsewhere(&self) -> Elsewhere {
        let shown = self.spaces.position();
        let others = self
            .spaces
            .iter()
            .enumerate()
            .filter(|&(place, _)| place != shown);
        let mut elsewhere = Elsewhere {
            waiting: 0,
            is_marked: false,
        };
        for (_, space) in others {
            elsewhere.waiting += space.counts().of_group(Group::NeedsYou);
            elsewhere.is_marked |= space.is_marked;
        }
        elsewhere
    }

    /// Whether the board of `project` is open: it is shown, and the keys are on the
    /// board or on the list that was left from this project. A task that begins to
    /// need the user there is seen at once.
    pub(crate) fn is_open(&self, project: &ProjectName) -> bool {
        let is_shown = self.spaces.shown().project == *project;
        is_shown
            && self
                .choosing
                .as_ref()
                .is_none_or(|before| before == project)
    }

    /// The project whose board is open, if that is another one than the last time.
    /// While the list has the keys, it is the one that was left for the list, so that
    /// moving past a project does not count.
    pub(crate) fn newly_open(&mut self) -> Option<ProjectName> {
        if self.spaces.is_empty() {
            return None;
        }
        let open = self.choosing.as_ref();
        let open = open.unwrap_or(&self.spaces.shown().project);
        if self.told_open.as_ref() == Some(open) {
            return None;
        }
        self.told_open = Some(open.clone());
        self.told_open.clone()
    }

    /// Gives the keys to the list, which is opened if it was hidden.
    pub(crate) fn give_the_list_the_keys(&mut self) {
        if self.list_has_keys() {
            return;
        }
        self.projects.hidden = false;
        self.choosing = Some(self.spaces.shown().project.clone());
        // No field can be open while the list has the keys.
        if matches!(self.bottom, Bottom::Find(_) | Bottom::Command(_)) {
            self.bottom = Bottom::Keys;
        }
    }

    /// Gives the keys to the board of the shown project, which is then open.
    pub(crate) fn give_the_board_the_keys(&mut self) {
        self.choosing = None;
        self.spaces.shown_mut().is_marked = false;
    }

    /// `b` on the board hides the list that stands beside it, or shows it. Where
    /// the list can only be over the board, it gives the keys to it.
    pub(crate) fn switch_the_list(&mut self) {
        if self.projects.is_wide {
            self.projects.hidden = !self.projects.hidden;
        } else {
            self.give_the_list_the_keys();
        }
    }

    /// The project with the number `digit`, a character from `1` to `9`, is shown
    /// and its board gets the keys. Says so if there is none.
    pub(crate) fn go_to_project(&mut self, digit: char) {
        let at = digit.to_digit(10).and_then(|number| number.checked_sub(1));
        let space = at.and_then(|at| self.spaces.nth(usize::try_from(at).ok()?));
        match space.map(|space| space.project.clone()) {
            Some(project) => {
                self.show(&project);
                self.give_the_board_the_keys();
            }
            None => self.bottom = Bottom::Wrong(format!("There is no project {digit}.")),
        }
    }

    /// Shows the project `steps` places on. It stops at the ends.
    fn show_nearby(&mut self, steps: isize) {
        let from = self.spaces.position();
        self.show_at(from.saturating_add_signed(steps));
    }

    /// Shows the project at `place`, or the last one if there are fewer.
    fn show_at(&mut self, place: usize) {
        let place = place.min(self.spaces.len().saturating_sub(1));
        if let Some(space) = self.spaces.nth(place) {
            let project = space.project.clone();
            self.show(&project);
        }
    }

    /// Goes back to the project from before the list got the keys, and gives the
    /// keys to its board. If that project is gone, the shown one stays.
    fn go_back(&mut self) {
        if let Some(before) = self.choosing.clone() {
            self.show(&before);
        }
        self.give_the_board_the_keys();
    }

    /// Shows the next project, going round, that has a task that needs the user, and
    /// chooses its first one, or its last one if `forward` is false. Returns whether
    /// there is such a project.
    pub(crate) fn go_to_a_project_that_needs_you(&mut self, forward: bool) -> bool {
        let count = self.spaces.len();
        let here = self.spaces.position();
        let found = (1..count)
            .map(|step| {
                if forward {
                    (here + step) % count
                } else {
                    (here + count - step) % count
                }
            })
            .find_map(|place| {
                let space = self.spaces.nth(place)?;
                let board = space.board();
                let waiting = board.column(Group::NeedsYou);
                let task = if forward {
                    waiting.first()
                } else {
                    waiting.last()
                };
                Some((space.project.clone(), *task?))
            });
        let Some((project, task)) = found else {
            return false;
        };
        self.show(&project);
        self.give_the_board_the_keys();
        self.spaces.shown_mut().select(task);
        true
    }

    /// Does what `key` does while the list has the keys. This is the only match
    /// that handles them: a key that is not here does nothing, so that none can act
    /// on a task.
    pub(crate) fn projects_key(&mut self, key: KeyEvent) {
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return;
        }
        match key.code {
            KeyCode::Char('q') => self.bottom = Bottom::Leave(LeaveKey::Q),
            KeyCode::Char('j') | KeyCode::Down => self.show_nearby(1),
            KeyCode::Char('k') | KeyCode::Up => self.show_nearby(-1),
            KeyCode::Char('g') | KeyCode::Home => self.show_at(0),
            KeyCode::Char('G') | KeyCode::End => self.show_at(usize::MAX),
            KeyCode::Char(digit @ '1'..='9') => self.go_to_project(digit),
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => self.give_the_board_the_keys(),
            KeyCode::Esc | KeyCode::Char('w' | 'h') | KeyCode::Left => self.go_back(),
            KeyCode::Char('b') => {
                // The list that stands beside the board goes away. Where it is over
                // the board, it is closed, which `w` does too.
                self.projects.hidden |= self.projects.is_wide && !self.spaces.is_empty();
                self.give_the_board_the_keys();
            }
            KeyCode::Char('u') => self.shows_usage = true,
            KeyCode::Char(' ') => self.menu = Some(0),
            KeyCode::Char('?') => self.open_help(),
            KeyCode::Char('n') => self.open_project_form(Change::Add),
            KeyCode::Char('e') if !self.spaces.is_empty() => {
                let project = self.spaces.shown().project.clone();
                self.open_project_form(Change::Rename(project));
            }
            KeyCode::Char('D') if !self.spaces.is_empty() => {
                let project = self.spaces.shown().project.clone();
                self.open_project_form(Change::Remove(project));
            }
            KeyCode::Char(char) if !char.is_ascii() => {
                self.bottom = Bottom::Wrong(LETTER_HINT.to_owned());
            }
            _ => {}
        }
    }

    /// Does what a click or the wheel does with the list. Returns whether that was
    /// all, or the board has to take it too.
    pub(crate) fn projects_mouse(&mut self, kind: MouseEventKind, position: Position) -> bool {
        let hits = &self.hits.projects;
        let in_list = hits.area.is_some_and(|area| area.contains(position));
        match kind {
            MouseEventKind::Down(MouseButton::Left) if in_list => {
                let row = hits.rows.iter().find(|(row, _)| row.contains(position));
                let adds = hits.add.is_some_and(|area| area.contains(position));
                if let Some(project) = row.map(|(_, project)| project.clone()) {
                    self.show(&project);
                    self.give_the_board_the_keys();
                } else if adds {
                    self.open_project_form(Change::Add);
                }
                true
            }
            MouseEventKind::Down(MouseButton::Left) if self.list_has_keys() => {
                self.give_the_board_the_keys();
                !self.is_docked()
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let opens = hits.opens.iter().any(|area| area.contains(position));
                if opens {
                    self.give_the_list_the_keys();
                }
                opens
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown if in_list => {
                self.give_the_list_the_keys();
                self.show_nearby(if kind == MouseEventKind::ScrollUp {
                    -1
                } else {
                    1
                });
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use nook_core::event::{Event, RecordedEvent, StateChanged};
    use nook_core::project::ProjectName;
    use nook_core::protocol::{Response, Snapshot};
    use nook_core::pull_request::PullRequestCheckOutcome;
    use nook_core::subscription::TaskOverview;
    use nook_core::task::{TaskId, TaskState};
    use ratatui::crossterm::event::{
        Event as Input, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::style::Modifier;

    use crate::action::Action;
    use crate::app::{App, Bottom, Group, Update};
    use crate::asker::Ask;
    use crate::fixtures::{
        four_projects, github, many_projects, no_project, press_keys, projects_app, render, task,
        text, with_check, with_status,
    };
    use crate::theme::Scheme;

    use TaskState::{Failed, NeedsReview, Passed, Running};

    const API: u64 = 1;
    const WEB: u64 = 2;

    fn id(number: u64) -> TaskId {
        TaskId::new(number).unwrap()
    }

    fn name(name: &str) -> ProjectName {
        name.parse().unwrap()
    }

    fn tasks(states: &[(u64, TaskState)]) -> Vec<TaskOverview> {
        let make = |&(number, state)| task(number, state, "why", 60);
        states.iter().map(make).collect()
    }

    /// `api` and `web`, with `api` shown, on a screen with room for the list beside
    /// the board.
    fn two(scheme: Scheme) -> App {
        let api = tasks(&[(1, NeedsReview), (2, Running), (3, Passed)]);
        let web = tasks(&[(1, Running), (2, Passed)]);
        let mut app = projects_app(scheme, &[("api", "api", api), ("web", "web", web)]);
        render(&mut app, 132, 40);
        app
    }

    fn shown(app: &App) -> &str {
        app.spaces.shown().project.as_str()
    }

    fn is_marked(app: &App, project: &str) -> bool {
        let space = app.spaces.by_project(&name(project)).unwrap();
        space.is_marked
    }

    fn press(app: &mut App, code: KeyCode) {
        app.event(Input::Key(code.into()));
    }

    fn type_keys(app: &mut App, keys: &str) {
        for char in keys.chars() {
            press(app, KeyCode::Char(char));
        }
    }

    fn click(app: &mut App, column: u16, row: u16) {
        let kind = MouseEventKind::Down(MouseButton::Left);
        mouse(app, kind, column, row);
    }

    fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) {
        let modifiers = KeyModifiers::NONE;
        let event = MouseEvent {
            kind,
            column,
            row,
            modifiers,
        };
        app.event(Input::Mouse(event));
    }

    /// A task of `number`'s project goes to `to`.
    fn becomes(app: &mut App, number: u64, task: u64, to: TaskState) {
        let event = Event::StateChanged(StateChanged {
            from: Running,
            to,
            reason: "changed".to_owned(),
            decision: None,
            retry: None,
            interrupted: false,
            back_from: None,
            more_time: Vec::new(),
        });
        let recorded = RecordedEvent {
            seq: 2,
            task: id(task),
            recorded_at: UNIX_EPOCH,
            event,
        };
        let message = Response::Event(Box::new(recorded));
        app.daemon(number, Update::Message(message));
    }

    /// The row of the screen that has `needle`.
    fn row_with(app: &mut App, size: (u16, u16), needle: &str) -> String {
        let screen = text(&render(app, size.0, size.1));
        let found = screen.lines().find(|line| line.contains(needle));
        found.unwrap_or_default().to_owned()
    }

    #[test]
    fn a_task_that_begins_to_need_the_user_marks_its_project_and_opening_the_board_removes_it() {
        let mut app = two(Scheme::Plain);

        becomes(&mut app, WEB, 1, NeedsReview);

        assert!(is_marked(&app, "web"));
        assert!(row_with(&mut app, (132, 40), "web").contains('●'));
        type_keys(&mut app, "2");
        assert_eq!(shown(&app), "web");
        assert!(!is_marked(&app, "web"));
        assert!(!row_with(&mut app, (132, 40), "web").contains('●'));
    }

    #[test]
    fn the_project_that_is_open_is_never_marked() {
        let mut app = two(Scheme::Plain);

        becomes(&mut app, API, 2, NeedsReview);
        assert!(!is_marked(&app, "api"), "the board of api is open");

        // The list has the keys, and the user has not moved: api is open still.
        type_keys(&mut app, "w");
        becomes(&mut app, API, 3, Failed);
        assert!(!is_marked(&app, "api"));

        // Another project is shown, so api is not open, though it is the one from
        // before.
        type_keys(&mut app, "j");
        becomes(&mut app, API, 1, Passed);
        becomes(&mut app, API, 1, NeedsReview);
        assert!(is_marked(&app, "api"));
        assert!(!is_marked(&app, "web"));
        // A project that is shown beside the list while it has the keys is not open
        // either, and web is the one that is shown now.
        becomes(&mut app, WEB, 1, NeedsReview);
        assert!(is_marked(&app, "web"));
    }

    #[test]
    fn moving_over_a_marked_project_with_j_and_k_keeps_the_mark_and_the_ways_to_open_remove_it() {
        for way in ["enter", "l", "esc back", "digit", "click", "tab", "right"] {
            // `tab` needs a project that has a task for the user, and the other
            // ways must find one that does not matter.
            let api = tasks(&[(1, Running)]);
            let web = tasks(&[(1, Running), (2, Passed)]);
            let mut app = projects_app(Scheme::Plain, &[("api", "api", api), ("web", "web", web)]);
            render(&mut app, 132, 40);
            type_keys(&mut app, "w");
            becomes(&mut app, WEB, 1, NeedsReview);
            assert!(is_marked(&app, "web"), "{way}");

            type_keys(&mut app, "jkj");
            assert!(is_marked(&app, "web"), "{way}: j and k keep it");
            match way {
                "enter" => press(&mut app, KeyCode::Enter),
                "l" => type_keys(&mut app, "l"),
                "right" => press(&mut app, KeyCode::Right),
                "digit" => type_keys(&mut app, "2"),
                "esc back" => {
                    // The project from before is not shown, so it is not open.
                    becomes(&mut app, API, 1, NeedsReview);
                    assert!(is_marked(&app, "api"));
                    press(&mut app, KeyCode::Esc);
                    assert_eq!(shown(&app), "api");
                    assert!(!is_marked(&app, "api"));
                    continue;
                }
                "click" => {
                    render(&mut app, 132, 40);
                    let rows = &app.hits.projects.rows;
                    let row = rows.iter().find(|(_, project)| *project == name("web"));
                    let area = row.unwrap().0;
                    click(&mut app, area.x + 5, area.y);
                }
                _ => {
                    // From the board of the project that has none.
                    type_keys(&mut app, "k");
                    press(&mut app, KeyCode::Enter);
                    assert_eq!(shown(&app), "api");
                    press(&mut app, KeyCode::Tab);
                }
            }
            assert_eq!(shown(&app), "web", "{way}");
            assert!(!is_marked(&app, "web"), "{way}");
            assert!(!app.list_has_keys(), "{way}");
        }
    }

    #[test]
    fn tasks_that_waited_when_the_ui_started_do_not_mark_their_projects() {
        let api = tasks(&[(1, NeedsReview)]);
        let web = tasks(&[(1, Failed), (2, NeedsReview)]);
        let app = projects_app(Scheme::Plain, &[("api", "api", api), ("web", "web", web)]);

        assert!(!is_marked(&app, "api"));
        assert!(!is_marked(&app, "web"));
    }

    #[test]
    fn a_pull_request_that_begins_to_need_the_user_counts_and_marks_its_project() {
        let api = tasks(&[(1, Running)]);
        let web = vec![with_status(2, github(), 60)];
        let projects = [("api", "api", api), ("web", "web", web)];
        let mut app = projects_app(Scheme::Plain, &projects);
        let says = |app: &mut App, status| {
            let recorded = RecordedEvent {
                seq: 2,
                task: id(2),
                recorded_at: UNIX_EPOCH,
                event: Event::PullRequestObserved(Box::new(status)),
            };
            let message = Response::Event(Box::new(recorded));
            app.daemon(WEB, Update::Message(message));
            let space = app.spaces.by_project(&name("web")).unwrap();
            let counts = space.counts();
            (
                counts.of_group(Group::NeedsYou),
                counts.of_group(Group::Ready),
                space.is_marked,
            )
        };

        let runs = with_check(github(), "test", PullRequestCheckOutcome::Running);
        assert_eq!(says(&mut app, runs), (0, 1, false));
        let failed = with_check(github(), "test", PullRequestCheckOutcome::Failed);
        assert_eq!(says(&mut app, failed), (1, 0, true));
    }

    #[test]
    fn a_snapshot_after_a_lost_connection_marks_only_for_a_task_that_is_new_to_need_the_user() {
        let mut app = two(Scheme::Plain);
        becomes(&mut app, WEB, 1, NeedsReview);
        app.spaces.by_project_mut(&name("web")).unwrap().is_marked = false;
        app.daemon(
            WEB,
            Update::Lost("the daemon closed the connection".to_owned()),
        );

        // The same task waits, and a task of api is not the business of web.
        let again = tasks(&[(1, NeedsReview), (2, Passed)]);
        app.daemon(
            WEB,
            Update::Message(Response::Snapshot(Snapshot {
                seq: 9,
                tasks: again,
            })),
        );
        assert!(!is_marked(&app, "web"), "what waited before is not new");

        app.daemon(WEB, Update::Lost("again".to_owned()));
        let more = tasks(&[(1, NeedsReview), (2, Failed)]);
        app.daemon(
            WEB,
            Update::Message(Response::Snapshot(Snapshot {
                seq: 10,
                tasks: more,
            })),
        );
        assert!(
            is_marked(&app, "web"),
            "task 2 began to need the user meanwhile"
        );
    }

    #[test]
    fn a_task_that_goes_from_one_state_that_needs_the_user_to_another_does_not_mark() {
        let mut app = two(Scheme::Plain);
        becomes(&mut app, WEB, 1, NeedsReview);
        app.spaces.by_project_mut(&name("web")).unwrap().is_marked = false;

        becomes(&mut app, WEB, 1, Failed);

        assert!(!is_marked(&app, "web"));
    }

    #[test]
    fn at_80_columns_the_head_says_how_many_need_the_user_elsewhere_with_a_dot_for_a_mark() {
        let mut app = four_projects(Scheme::Plain);

        let head = row_with(&mut app, (80, 24), "nook");
        assert!(head.contains("●+2 elsewhere"), "{head}");
        assert!(head.contains("6 need you"), "{head}");
        let (need, elsewhere) = (head.find("need you"), head.find("+2"));
        assert!(need < elsewhere, "{head}");

        type_keys(&mut app, "2");
        let head = row_with(&mut app, (80, 24), "nook");
        assert!(head.contains("2 need you"), "{head}");
        assert!(
            head.contains("+6 elsewhere") && !head.contains('●'),
            "{head}"
        );

        // The list is not hidden, so it says it.
        let mut wide = four_projects(Scheme::Plain);
        let head = row_with(&mut wide, (132, 40), "nook");
        assert!(!head.contains("elsewhere"), "{head}");
        type_keys(&mut wide, "b");
        let head = row_with(&mut wide, (132, 40), "nook");
        assert!(head.contains("●+2 elsewhere"), "{head}");
    }

    #[test]
    fn a_project_without_a_task_for_the_user_says_0_need_you_while_others_wait() {
        let api = tasks(&[(1, Running)]);
        let web = tasks(&[(1, NeedsReview)]);
        let mut app = projects_app(Scheme::Plain, &[("api", "api", api), ("web", "web", web)]);

        let head = row_with(&mut app, (80, 24), "nook");
        assert!(head.contains("0 need you  +1 elsewhere"), "{head}");

        type_keys(&mut app, "2");
        type_keys(&mut app, "1");
        becomes(&mut app, WEB, 1, Passed);
        let head = row_with(&mut app, (80, 24), "nook");
        assert!(head.contains("nothing needs you"), "{head}");
        assert!(!head.contains("elsewhere"), "{head}");
    }

    /// The keys that a person can press, which are none of the keys of the list.
    fn keys_of_a_task() -> Vec<KeyEvent> {
        let mut keys: Vec<KeyEvent> = (' '..='~').map(|char| KeyCode::Char(char).into()).collect();
        keys.extend(
            ('a'..='z').map(|char| KeyEvent::new(KeyCode::Char(char), KeyModifiers::CONTROL)),
        );
        keys.extend(('a'..='z').map(|char| KeyEvent::new(KeyCode::Char(char), KeyModifiers::ALT)));
        let (tab, shift) = (KeyCode::Tab, KeyModifiers::SHIFT);
        keys.extend([
            KeyEvent::new(tab, shift),
            KeyCode::Tab.into(),
            KeyCode::BackTab.into(),
            KeyCode::Backspace.into(),
            KeyCode::Delete.into(),
            KeyCode::Insert.into(),
            KeyCode::PageUp.into(),
            KeyCode::PageDown.into(),
            KeyCode::F(1).into(),
            KeyCode::Char('ｊ').into(),
            KeyCode::Char('あ').into(),
        ]);
        keys
    }

    /// Whether everything that the app wants done is about a project, never about
    /// a task.
    fn asks_nothing_for_a_task(app: &App) -> bool {
        app.asks
            .iter()
            .all(|ask| matches!(ask, Ask::Repositories { .. }))
    }

    #[test]
    fn while_the_list_has_the_keys_no_key_acts_on_a_task_or_opens_anything_that_asks() {
        // Every key of a task, and all the others, one by one: some of them hand the
        // keys back, so each is pressed on a screen of its own.
        let task_keys: Vec<char> = Action::ALL.iter().map(|action| action.key()).collect();
        assert!(task_keys.contains(&'a') && task_keys.contains(&'D'));
        for size in [(132, 40), (80, 24)] {
            for key in keys_of_a_task() {
                let mut app = two(Scheme::Plain);
                render(&mut app, size.0, size.1);
                type_keys(&mut app, "w");
                let chosen: Vec<_> = app.spaces.iter().map(|space| space.selected).collect();

                app.event(Input::Key(key));

                let what = format!("{key:?} at {size:?}");
                assert!(asks_nothing_for_a_task(&app), "{what}");
                assert!(app.to_session.is_empty(), "{what}");
                assert!(app.form.is_none(), "{what}: a dialog for a task opened");
                // The keys that manage projects open a dialog about one.
                let manages = matches!(key.code, KeyCode::Char('n' | 'e' | 'D'))
                    && key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
                assert_eq!(app.project_form.is_some(), manages, "{what}");
                assert!(app.details.is_none() && app.talk.is_none(), "{what}");
                assert!(app.closed.is_none(), "{what}");
                assert!(
                    !matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_)),
                    "{what}: a field opened"
                );
                assert_eq!(app.search, None, "{what}");
                assert!(!app.leave, "{what}");
                let after: Vec<_> = app.spaces.iter().map(|space| space.selected).collect();
                assert_eq!(after, chosen, "{what}: a card was chosen");
            }
        }
    }

    #[test]
    fn a_board_is_newly_open_once_and_not_while_the_list_moves_past_it() {
        let mut app = four_projects(Scheme::Plain);
        let mut open = |keys: &str| {
            press_keys(&mut app, keys);
            app.newly_open().map(|project| project.to_string())
        };
        assert_eq!(open("").as_deref(), Some("app"));
        assert_eq!(open(""), None);

        assert_eq!(open("wj"), None);
        assert_eq!(open("j\n").as_deref(), Some("website"));
        assert_eq!(open("1").as_deref(), Some("app"));

        assert_eq!(no_project(Scheme::Plain).newly_open(), None);
    }

    #[test]
    fn without_a_project_the_list_has_the_keys_and_no_key_asks_or_crashes() {
        for size in [(80, 24), (118, 34), (160, 40), (30, 6), (2, 2)] {
            for key in keys_of_a_task()
                .into_iter()
                .chain([KeyCode::Enter, KeyCode::Esc, KeyCode::Left, KeyCode::Down].map(Into::into))
            {
                let mut app = no_project(Scheme::Dark);
                let screen = text(&render(&mut app, size.0, size.1));
                if size.0 >= 80 {
                    assert!(screen.contains("No projects yet."), "{screen}");
                }
                assert!(app.list_has_keys());

                app.event(Input::Key(key));
                render(&mut app, size.0, size.1);

                assert!(asks_nothing_for_a_task(&app), "{key:?}");
                assert!(app.to_session.is_empty(), "{key:?}");
                assert!(app.form.is_none() && app.details.is_none(), "{key:?}");
                assert!(app.list_has_keys(), "{key:?}");
                // With no project, only `n` has something to do.
                let adds = key == KeyEvent::from(KeyCode::Char('n'));
                assert_eq!(app.project_form.is_some(), adds, "{key:?}");
            }
        }
    }

    #[test]
    fn a_digit_shows_that_project_or_says_that_there_is_none() {
        let mut app = two(Scheme::Plain);

        type_keys(&mut app, "2");
        assert_eq!(shown(&app), "web");
        type_keys(&mut app, "1");
        assert_eq!(shown(&app), "api");

        type_keys(&mut app, "3");
        assert_eq!(shown(&app), "api");
        assert_eq!(
            app.bottom,
            Bottom::Wrong("There is no project 3.".to_owned())
        );
        type_keys(&mut app, "9");
        assert_eq!(
            app.bottom,
            Bottom::Wrong("There is no project 9.".to_owned())
        );
        type_keys(&mut app, "0");
        assert!(!app.list_has_keys());

        // In the list it is the same, and the keys stay there.
        type_keys(&mut app, "w");
        type_keys(&mut app, "5");
        assert!(app.list_has_keys());
        assert_eq!(
            app.bottom,
            Bottom::Wrong("There is no project 5.".to_owned())
        );
        type_keys(&mut app, "2");
        assert_eq!((shown(&app), app.list_has_keys()), ("web", false));
    }

    #[test]
    fn a_switch_to_another_project_and_back_chooses_the_same_card() {
        let mut app = two(Scheme::Plain);
        app.spaces.shown_mut().select(id(3));
        type_keys(&mut app, "2");
        app.spaces.shown_mut().select(id(1));

        type_keys(&mut app, "1");
        assert_eq!(app.spaces.shown().selected, Some(id(3)));
        type_keys(&mut app, "wjk");
        assert_eq!(shown(&app), "api");
        assert_eq!(app.spaces.shown().selected, Some(id(3)));
        press(&mut app, KeyCode::Enter);
        type_keys(&mut app, "2");
        assert_eq!(app.spaces.shown().selected, Some(id(1)));
    }

    #[test]
    fn in_the_list_j_and_k_show_the_next_and_the_previous_project_and_stop_at_the_ends() {
        let mut app = many_projects(Scheme::Plain, 4, 0);
        render(&mut app, 132, 40);
        type_keys(&mut app, "w");

        type_keys(&mut app, "k");
        assert_eq!(shown(&app), "project-1", "no going round");
        type_keys(&mut app, "jj");
        assert_eq!(shown(&app), "project-3");
        press(&mut app, KeyCode::Down);
        type_keys(&mut app, "j");
        assert_eq!(shown(&app), "project-4", "no going round");
        press(&mut app, KeyCode::Up);
        assert_eq!(shown(&app), "project-3");
        type_keys(&mut app, "g");
        assert_eq!(shown(&app), "project-1");
        type_keys(&mut app, "G");
        assert_eq!(shown(&app), "project-4");
        press(&mut app, KeyCode::Home);
        assert_eq!(shown(&app), "project-1");
        press(&mut app, KeyCode::End);
        assert_eq!(shown(&app), "project-4");
        assert!(app.list_has_keys(), "the keys stay with the list");
    }

    #[test]
    fn esc_w_h_and_left_go_back_to_the_project_from_before_and_enter_stays() {
        for back in [
            KeyCode::Esc,
            KeyCode::Char('w'),
            KeyCode::Char('h'),
            KeyCode::Left,
        ] {
            let mut app = two(Scheme::Plain);
            type_keys(&mut app, "wj");
            assert_eq!(shown(&app), "web");

            press(&mut app, back);

            assert_eq!(
                (shown(&app), app.list_has_keys()),
                ("api", false),
                "{back:?}"
            );
        }
        for stay in [KeyCode::Enter, KeyCode::Char('l'), KeyCode::Right] {
            let mut app = two(Scheme::Plain);
            type_keys(&mut app, "wj");

            press(&mut app, stay);

            assert_eq!(
                (shown(&app), app.list_has_keys()),
                ("web", false),
                "{stay:?}"
            );
        }
    }

    #[test]
    fn if_the_project_from_before_is_gone_going_back_stays_on_the_shown_one() {
        let mut app = two(Scheme::Plain);
        type_keys(&mut app, "wj");
        app.choosing = Some(name("gone"));

        press(&mut app, KeyCode::Esc);

        assert_eq!((shown(&app), app.list_has_keys()), ("web", false));
    }

    #[test]
    fn q_and_ctrl_c_in_the_list_ask_whether_to_leave_and_space_opens_what_works_there() {
        let mut app = two(Scheme::Plain);
        type_keys(&mut app, "w");

        type_keys(&mut app, "q");
        assert!(!app.leave && matches!(app.bottom, Bottom::Leave(_)));
        type_keys(&mut app, "q");
        assert!(app.leave);

        let mut app = two(Scheme::Plain);
        type_keys(&mut app, "w");
        app.event(Input::Key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        )));
        assert!(!app.leave && matches!(app.bottom, Bottom::Leave(_)));

        let mut app = two(Scheme::Plain);
        type_keys(&mut app, "w ");
        let screen = text(&render(&mut app, 132, 40));
        assert!(screen.contains("go to the board"), "{screen}");
        assert!(screen.contains("choose a project"), "{screen}");
        assert!(!screen.contains("approve"), "{screen}");
        assert!(!screen.contains("new task"), "{screen}");
        // The entries that can be chosen work.
        for entry in app.sections() {
            for entry in entry.entries.iter().filter(|entry| entry.key.is_some()) {
                let mut app = two(Scheme::Plain);
                type_keys(&mut app, "w");
                let key = entry.key.unwrap();
                app.event(Input::Key(key));
                let keys_of_the_board = !app.list_has_keys()
                    || matches!(app.bottom, Bottom::Leave(_))
                    || app.project_form.is_some()
                    || app.help.is_some()
                    || app.shows_usage;
                assert!(keys_of_the_board, "{}", entry.label);
            }
        }
    }

    #[test]
    fn w_gives_the_keys_to_the_list_and_so_does_h_from_the_first_column_that_has_a_task() {
        let mut app = two(Scheme::Plain);
        type_keys(&mut app, "w");
        assert!(app.list_has_keys() && app.choosing == Some(name("api")));

        // api has a task for the user, and the cards are in columns of the board.
        let mut app = two(Scheme::Plain);
        app.spaces.shown_mut().select(id(1));
        type_keys(&mut app, "l");
        assert_eq!(
            app.spaces.shown().selected,
            Some(id(3)),
            "the column at the right"
        );
        type_keys(&mut app, "h");
        assert!(!app.list_has_keys());
        assert_eq!(app.spaces.shown().selected, Some(id(1)));
        press(&mut app, KeyCode::Left);
        assert!(!app.list_has_keys(), "the column of task 2 is before it");
        press(&mut app, KeyCode::Left);
        assert!(app.list_has_keys(), "no column with a task is at the left");
    }

    #[test]
    fn in_80_columns_h_and_left_give_the_keys_to_the_list_too_and_b_does_what_w_does() {
        for key in [
            KeyCode::Char('h'),
            KeyCode::Left,
            KeyCode::Char('w'),
            KeyCode::Char('b'),
        ] {
            let mut app = two(Scheme::Plain);
            render(&mut app, 80, 24);
            assert!(!app.shows_the_list());

            press(&mut app, key);

            assert!(app.list_has_keys(), "{key:?}");
            let screen = text(&render(&mut app, 80, 24));
            assert!(screen.contains("Projects"), "{key:?}: {screen}");
            press(&mut app, KeyCode::Enter);
            let screen = text(&render(&mut app, 80, 24));
            assert!(!screen.contains("Projects"), "{key:?}: {screen}");
        }
    }

    #[test]
    fn b_hides_the_list_beside_the_board_and_shows_it_again_and_in_the_list_it_gives_the_keys_back()
    {
        let mut app = two(Scheme::Plain);
        assert!(text(&render(&mut app, 132, 40)).contains("Projects"));

        type_keys(&mut app, "b");
        let screen = text(&render(&mut app, 132, 40));
        assert!(!screen.contains("Projects"), "{screen}");
        assert!(!app.list_has_keys());
        type_keys(&mut app, "b");
        assert!(text(&render(&mut app, 132, 40)).contains("Projects"));

        type_keys(&mut app, "wb");
        assert!(!app.list_has_keys(), "hiding gives the keys back");
        assert!(!text(&render(&mut app, 132, 40)).contains("Projects"));
        type_keys(&mut app, "w");
        assert!(app.list_has_keys());
        assert!(
            text(&render(&mut app, 132, 40)).contains("Projects"),
            "w opens it"
        );
        assert!(app.is_docked());
    }

    #[test]
    fn w_b_and_digits_do_nothing_in_the_details_the_closed_tasks_and_a_dialog() {
        for opened in ["\n", "v", "n"] {
            let mut app = two(Scheme::Plain);
            type_keys(&mut app, if opened == "\n" { "" } else { opened });
            if opened == "\n" {
                press(&mut app, KeyCode::Enter);
            }
            let before = (
                shown(&app).to_owned(),
                app.list_has_keys(),
                app.projects.hidden,
            );
            let was = (
                app.details.is_some(),
                app.closed.is_some(),
                app.form.is_some(),
            );
            if opened == "n" {
                // A dialog types them.
                continue;
            }

            type_keys(&mut app, "wb12");

            let now = (
                shown(&app).to_owned(),
                app.list_has_keys(),
                app.projects.hidden,
            );
            assert_eq!(now, before, "{opened:?}");
            let still = (
                app.details.is_some(),
                app.closed.is_some(),
                app.form.is_some(),
            );
            assert_eq!(still, was, "{opened:?}");
        }
    }

    #[test]
    fn tab_goes_to_the_next_project_that_has_a_task_for_the_user_and_shift_tab_to_the_one_before() {
        let a = tasks(&[(1, Running)]);
        let b = tasks(&[(1, NeedsReview), (2, NeedsReview)]);
        let c = tasks(&[(5, Failed)]);
        let all = [("a", "a", a), ("b", "b", b), ("c", "c", c)];
        let mut app = projects_app(Scheme::Plain, &all);
        render(&mut app, 132, 40);

        press(&mut app, KeyCode::Tab);
        assert_eq!(shown(&app), "b");
        assert_eq!(app.spaces.shown().selected, Some(id(2)), "its first");
        press(&mut app, KeyCode::Tab);
        assert_eq!(
            (shown(&app), app.spaces.shown().selected),
            ("b", Some(id(1)))
        );
        press(&mut app, KeyCode::Tab);
        assert_eq!(
            (shown(&app), app.spaces.shown().selected),
            ("b", Some(id(2)))
        );

        type_keys(&mut app, "1");
        press(&mut app, KeyCode::BackTab);
        assert_eq!(shown(&app), "c", "going round");
        press(&mut app, KeyCode::BackTab);
        assert_eq!(shown(&app), "c", "its own task is the only one");

        type_keys(&mut app, "1");
        app.event(Input::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT)));
        assert_eq!(
            (shown(&app), app.spaces.shown().selected),
            ("c", Some(id(5)))
        );
        type_keys(&mut app, "1");
        press(&mut app, KeyCode::Tab);
        assert_eq!(
            shown(&app),
            "b",
            "going round forwards: a has none, b is next"
        );
    }

    #[test]
    fn tab_in_the_details_opens_the_details_of_the_task_in_the_next_project() {
        let a = tasks(&[(1, Running)]);
        let b = tasks(&[(7, NeedsReview)]);
        let mut app = projects_app(Scheme::Plain, &[("a", "a", a), ("b", "b", b)]);
        render(&mut app, 132, 40);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.details.as_ref().map(|it| it.task), Some(id(1)));

        press(&mut app, KeyCode::Tab);

        assert_eq!(shown(&app), "b");
        assert_eq!(app.details.as_ref().map(|it| it.task), Some(id(7)));
        assert!(!app.list_has_keys());
    }

    #[test]
    fn tab_says_that_no_task_needs_the_user_if_none_does_in_any_project() {
        let a = tasks(&[(1, Running)]);
        let b = tasks(&[(1, Passed)]);
        let mut app = projects_app(Scheme::Plain, &[("a", "a", a), ("b", "b", b)]);

        press(&mut app, KeyCode::Tab);

        assert_eq!(shown(&app), "a");
        assert_eq!(app.bottom, Bottom::done("No task needs you."));
    }

    #[test]
    fn a_click_on_a_project_shows_it_and_gives_the_keys_to_the_board() {
        let mut app = two(Scheme::Plain);
        type_keys(&mut app, "w");
        render(&mut app, 132, 40);
        let rows = &app.hits.projects.rows;
        let web = rows
            .iter()
            .find(|(_, project)| *project == name("web"))
            .unwrap()
            .0;

        click(&mut app, web.x + 6, web.y + 1);

        assert_eq!((shown(&app), app.list_has_keys()), ("web", false));
        assert!(!is_marked(&app, "web"));
    }

    #[test]
    fn a_click_on_the_board_gives_it_the_keys_and_does_what_it_does_now() {
        let mut app = two(Scheme::Plain);
        type_keys(&mut app, "w");
        render(&mut app, 132, 40);
        let (area, _) = app
            .hits
            .cards
            .iter()
            .find(|(_, card)| *card == id(2))
            .copied()
            .unwrap();

        click(&mut app, area.x + 3, area.y + 1);

        assert!(!app.list_has_keys());
        assert_eq!(app.spaces.shown().selected, Some(id(2)));
    }

    #[test]
    fn a_click_beside_the_list_over_the_board_closes_it_like_enter() {
        let mut app = two(Scheme::Plain);
        render(&mut app, 80, 24);
        type_keys(&mut app, "w");
        type_keys(&mut app, "j");
        render(&mut app, 80, 24);
        let selected = app.spaces.shown().selected;

        click(&mut app, 60, 10);

        assert_eq!((shown(&app), app.list_has_keys()), ("web", false));
        assert_eq!(
            app.spaces.shown().selected,
            selected,
            "the board did not take it"
        );
        assert!(app.details.is_none());
    }

    #[test]
    fn the_wheel_over_the_list_moves_in_it() {
        let mut app = many_projects(Scheme::Plain, 5, 1);
        render(&mut app, 132, 40);

        mouse(&mut app, MouseEventKind::ScrollDown, 5, 10);
        assert_eq!((shown(&app), app.list_has_keys()), ("project-3", true));
        mouse(&mut app, MouseEventKind::ScrollUp, 5, 10);
        mouse(&mut app, MouseEventKind::ScrollUp, 5, 10);
        assert_eq!(shown(&app), "project-1");
        mouse(&mut app, MouseEventKind::ScrollUp, 5, 10);
        assert_eq!(shown(&app), "project-1", "it stops at the end");
    }

    #[test]
    fn a_click_on_the_name_in_the_head_and_on_the_others_opens_the_list() {
        let mut app = four_projects(Scheme::Plain);
        render(&mut app, 80, 24);
        let at = text(&render(&mut app, 80, 24))
            .lines()
            .next()
            .unwrap()
            .find("app")
            .unwrap();

        click(&mut app, u16::try_from(at).unwrap(), 0);
        assert!(app.list_has_keys());

        let mut app = four_projects(Scheme::Plain);
        let head = text(&render(&mut app, 80, 24))
            .lines()
            .next()
            .unwrap()
            .to_owned();
        let at = head.find("+2 elsewhere").unwrap();
        click(&mut app, u16::try_from(at + 2).unwrap(), 0);
        assert!(app.list_has_keys());
    }

    #[test]
    fn without_color_the_count_and_the_mark_stand_out_and_the_side_with_the_keys_is_clear() {
        let mut app = four_projects(Scheme::Plain);
        let board_has_them = render(&mut app, 132, 40);
        let list_has_them = {
            type_keys(&mut app, "w");
            render(&mut app, 132, 40)
        };
        let find = |buffer: &ratatui::buffer::Buffer, symbol: &str| {
            let cells = buffer.content.iter().enumerate();
            let found = cells.filter(|(_, cell)| cell.symbol() == symbol);
            found
                .map(|(at, cell)| (at, cell.modifier))
                .collect::<Vec<_>>()
        };

        // `?` of the first project is on a background that is reversed.
        let question = &board_has_them[(4, 5)];
        assert_eq!(question.symbol(), "?");
        assert!(
            question
                .modifier
                .contains(Modifier::REVERSED | Modifier::BOLD)
        );
        // `●` is a character of its own, and it is bold.
        let dots = find(&board_has_them, "●");
        assert_eq!(dots.len(), 1, "{dots:?}");
        assert!(dots[0].1.contains(Modifier::BOLD));

        // The rule is dim beside the board that has the keys, and bold beside the list
        // that has them. The board is dim, and a card is not thick.
        assert!(board_has_them[(21, 10)].modifier.contains(Modifier::DIM));
        assert!(list_has_them[(21, 10)].modifier.contains(Modifier::BOLD));
        assert!(!list_has_them[(21, 10)].modifier.contains(Modifier::DIM));
        assert!(!board_has_them[(60, 10)].modifier.contains(Modifier::DIM));
        assert!(list_has_them[(60, 10)].modifier.contains(Modifier::DIM));
        let thick = |buffer: &ratatui::buffer::Buffer| {
            buffer
                .content
                .iter()
                .filter(|cell| cell.symbol() == "┏")
                .count()
        };
        assert_eq!((thick(&board_has_them), thick(&list_has_them)), (1, 0));
        // The mark of the shown project differs by character too: `▌` bold or dim.
        assert!(board_has_them[(0, 4)].modifier.contains(Modifier::DIM));
        assert!(list_has_them[(0, 4)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn a_project_that_is_connecting_or_has_lost_its_connection_does_not_say_it_has_no_open_tasks() {
        let mut app = four_projects(Scheme::Plain);
        app.spaces.by_number_mut(4).unwrap().link = crate::app::Link::Connecting;
        let docs = row_with(&mut app, (132, 40), "docs");
        assert!(docs.contains("docs"));
        let screen = text(&render(&mut app, 132, 40));
        assert!(screen.contains("connecting…"), "{screen}");
        assert!(!screen.contains("no open tasks"), "{screen}");

        app.daemon(4, Update::Lost("gone".to_owned()));
        let screen = text(&render(&mut app, 132, 40));
        assert!(screen.contains("connection lost"), "{screen}");

        // With counts, they stay.
        app.daemon(3, Update::Lost("gone".to_owned()));
        let screen = text(&render(&mut app, 132, 40));
        let website = screen
            .lines()
            .find(|line| line.contains("website"))
            .unwrap();
        assert!(website.contains('!'), "{website}");
        assert!(screen.contains("✓1"), "{screen}");
    }
}
