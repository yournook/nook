use nook_protocol::board::Group;
use nook_protocol::open_terminal::open;
use nook_protocol::task::Task;
use nook_words::say;

use crate::action::Action;
use crate::app::{App, Layout};
use crate::canvas::THIN;
use crate::console::{Console, Phase, Whom};
use crate::details::{Details, Pane};
use crate::form::merge_hold;
use crate::keys::{Press, has, label, pair};
use crate::no_resume;
use crate::parts::control;
use crate::prompt_form;
use crate::settings_window::title;
use crate::space::Space;
use crate::talk::{Part, end, place_among};
use crate::terminal::Keyboard;
use crate::text::{fit, sentence};
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};
use crate::update_base::name;
use nook_client::ui_settings::{KeyAction, Keys};

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

/// With its share of the frame.
const COLUMN_WIDTH: u16 = 38;

/// Unless the key of the entry is too long for that.
const NAME_AT: u16 = 11;

const NEAR_PROJECTS: [KeyAction; 2] = [KeyAction::NextProject, KeyAction::PreviousProject];
const STEPS: [KeyAction; 2] = [KeyAction::Down, KeyAction::Up];
const ENDS: [KeyAction; 2] = [KeyAction::First, KeyAction::Last];
const HALVES: [KeyAction; 2] = [KeyAction::HalfDown, KeyAction::HalfUp];

pub(crate) struct Entry {
    pub(crate) label: String,
    pub(crate) name: String,
    pub(crate) key: Option<Press>,
}

pub(crate) struct Section {
    title: String,
    pub(crate) entries: Vec<Entry>,
}

fn does(label: &str, key: impl Into<KeyEvent>, name: impl Into<String>) -> Entry {
    Entry {
        label: label.to_owned(),
        name: name.into(),
        key: Some(Press::Key(key.into())),
    }
}

/// Without a key it can still be chosen.
fn acts(keys: &Keys, action: KeyAction, name: impl Into<String>) -> Entry {
    Entry {
        label: label(keys, action),
        name: name.into(),
        key: Some(Press::Do(action)),
    }
}

/// `None` if nook does not know the base branch.
fn updates_base(keys: &Keys, space: &Space) -> Option<Entry> {
    let base = space.live.base()?;
    Some(acts(keys, KeyAction::UpdateBase, name(Some(base))))
}

fn explains(keys: &Keys) -> Entry {
    acts(keys, KeyAction::Help, say!("What it all means"))
}

fn shows_usage(keys: &Keys) -> Entry {
    acts(keys, KeyAction::Usage, say!("Usage of your plan"))
}

fn updates(keys: &Keys) -> Entry {
    acts(keys, KeyAction::UpdateNook, say!("Update nook"))
}

fn has_settings(keys: &Keys) -> Entry {
    acts(keys, KeyAction::Settings, title())
}

fn leaves() -> Entry {
    does("ctrl+c x2", control('c'), say!("Leave nook"))
}

/// The same where nook has a key of its own for it.
fn leaves_twice(keys: &Keys) -> Entry {
    let key = label(keys, KeyAction::Leave);
    let label = match key.len() {
        0 => return leaves(),
        1 => format!("{key} {key}"),
        _ => format!("{key} x2"),
    };
    Entry {
        label,
        ..acts(keys, KeyAction::Leave, say!("Leave nook"))
    }
}

fn moves(label: &str, name: &str) -> Entry {
    Entry {
        label: label.to_owned(),
        name: name.to_owned(),
        key: None,
    }
}

/// If one of the two actions has no key, each has an entry that can be chosen.
fn moves_with(keys: &Keys, [first, second]: [KeyAction; 2], name: &str) -> Vec<Entry> {
    let both = [first, second];
    if both.iter().all(|&action| !keys.of(action).is_empty()) {
        return vec![moves(&pair(keys, first, second), name)];
    }
    both.map(|action| acts(keys, action, sentence(action.label())))
        .into()
}

fn scrolls(keys: &Keys, name: &str) -> Vec<Entry> {
    let mut all = moves_with(keys, STEPS, name);
    all.extend(moves_with(keys, ENDS, say!("To its start, its end")));
    all.extend(moves_with(keys, HALVES, say!("By half of its height")));
    all
}

fn sections_of_console(console: &Console, keys: &Keys) -> Vec<Section> {
    let goes_on = match console.phase {
        _ if console.is_ending => None,
        Phase::Starting | Phase::Attaching | Phase::Typing => None,
        Phase::Beside => Some(match console.whom {
            Whom::Lead(_) => say!("Type to the lead"),
            Whom::Shell(_) => say!("Type again"),
        }),
        Phase::Ended => Some(say!("Start the lead again")),
    };
    let (again, ends, title) = match console.whom {
        Whom::Lead(_) => (
            KeyAction::Talk,
            (KeyAction::Clear, say!("Clear the conversation")),
            say!("The lead"),
        ),
        Whom::Shell(_) => (
            KeyAction::Terminal,
            (KeyAction::CloseTerminal, say!("Close the terminal")),
            say!("Terminal"),
        ),
    };
    let mut entries = Vec::from_iter(goes_on.map(|name| acts(keys, again, name)));
    if console.can_be_ended() {
        entries.push(acts(keys, ends.0, ends.1));
    }
    let mut ways = Vec::new();
    let leaves_it = match (&console.phase, &console.whom) {
        (Phase::Ended, _) => say!("Back"),
        (_, Whom::Lead(_)) => say!("Back, the lead goes on"),
        (_, Whom::Shell(_)) => say!("Back, it stays open"),
    };
    ways.push(acts(keys, KeyAction::Back, leaves_it));
    if console.phase == Phase::Beside {
        ways.push(does("ctrl+g", control('g'), say!("Send ctrl+g, and type")));
    }
    ways.extend([explains(keys), leaves()]);
    let section = |title: &str, entries| Section {
        title: title.to_owned(),
        entries,
    };
    vec![
        section(title, entries),
        section(say!("Move"), scrolls(keys, say!("Scroll the terminal"))),
        section(say!("Go"), ways),
    ]
}

/// Each of its keys is one that people look for.
fn finds(keys: &Keys, name: &str) -> Entry {
    let all: Vec<_> = { keys.of(KeyAction::Find).iter() }
        .map(ToString::to_string)
        .collect();
    Entry {
        label: all.join(" "),
        ..acts(keys, KeyAction::Find, name)
    }
}

/// For a task or a project, whether its terminal is open already or not.
fn opens_terminal(keys: &Keys) -> Entry {
    acts(keys, KeyAction::Terminal, open())
}

impl App {
    /// `None` if there are none, or if they were not read.
    pub(crate) fn reasons(&self) -> Option<usize> {
        let count = match &self.details {
            Some(details) => details.to_approve(),
            None => self.glance()?.details.signals.len(),
        };
        (count > 0).then_some(count)
    }

    fn sections_of_the_list(&self) -> Vec<Section> {
        let keys = &self.keys();
        let mut all = Vec::new();
        let mut entries = Vec::new();
        if !self.spaces.is_empty() {
            entries.extend([
                acts(keys, KeyAction::Open, say!("Go to the board")),
                does("esc", KeyCode::Esc, say!("Back to the project from before")),
            ]);
            entries.push(acts(keys, KeyAction::Talk, say!("Talk to its lead")));
            if self.is_docked() {
                entries.push(acts(keys, KeyAction::SwitchList, say!("Hide the list")));
            }
        }
        entries.push(acts(keys, KeyAction::AddProject, say!("Add a project")));
        if !self.spaces.is_empty() {
            let group = self.spaces.shown_group();
            if group.is_some() {
                entries.extend([
                    acts(keys, KeyAction::EditProject, say!("Rename the group")),
                    acts(
                        keys,
                        KeyAction::RemoveProject,
                        say!("Remove only the group"),
                    ),
                ]);
            } else {
                let stops = match self.spaces.shown().live.stop() {
                    Some(_) => say!("Start it again"),
                    None => say!("Stop it"),
                };
                entries.extend([
                    acts(keys, KeyAction::EditProject, say!("Its name and its group")),
                    acts(keys, KeyAction::StopProject, stops),
                ]);
                entries.push(opens_terminal(keys));
                entries.extend(updates_base(keys, self.spaces.shown()));
                entries.push(acts(
                    keys,
                    KeyAction::RemoveProject,
                    say!("Remove it from nook"),
                ));
            }
            let of_project = self.spaces.group_of(&self.spaces.shown().project);
            if let Some(group) = group.or(of_project) {
                let folds = if self.spaces.is_open(group) {
                    say!("Fold the group")
                } else {
                    say!("Unfold the group")
                };
                entries.push(acts(keys, KeyAction::Fold, folds));
            }
            entries.push(moves("1-9", say!("Choose by its number")));
            if self.keyboard == Keyboard::Exact {
                entries.push(moves("ctrl+1-9", say!("Also from the board")));
            }
            entries.extend(moves_with(keys, STEPS, say!("Choose a project")));
            entries.extend(moves_with(
                keys,
                NEAR_PROJECTS,
                say!("The same, from anywhere"),
            ));
            entries.extend(moves_with(keys, ENDS, say!("First, last project")));
        }
        all.push(Section {
            title: say!("Projects").to_owned(),
            entries,
        });
        all.push(Section {
            title: say!("Go").to_owned(),
            entries: vec![
                shows_usage(keys),
                has_settings(keys),
                updates(keys),
                explains(keys),
                leaves_twice(keys),
            ],
        });
        all
    }

    pub(crate) fn sections(&self) -> Vec<Section> {
        let keys = &self.keys();
        if let Some(console) = &self.console {
            return sections_of_console(console, keys);
        }
        if self.list_has_keys() {
            return self.sections_of_the_list();
        }
        let mut all = Vec::new();
        let overview = self
            .current()
            .and_then(|id| self.spaces.shown().live.task(id));
        if let Some(overview) = overview {
            let mut entries = Vec::new();
            if self.details.is_none() {
                entries.push(acts(keys, KeyAction::Open, say!("Open")));
            }
            entries.extend(self.what_an_open_conversation_has(overview));
            let actions = self.offers(overview);
            let talk_at = entries.len() + place_among(&actions);
            for action in actions {
                let name = match action {
                    Action::Approve => match self.reasons() {
                        Some(count) if count > 1 => say!("Approve all {count} reasons", count),
                        _ => say!("Approve").to_owned(),
                    },
                    Action::Change => say!("Priority, earlier tasks").to_owned(),
                    Action::Fix => say!("Let the agent fix it").to_owned(),
                    Action::Recheck => say!("Run the gates again").to_owned(),
                    Action::Resume => say!("Resume the conversation").to_owned(),
                    Action::Retry => say!("Retry in a new one").to_owned(),
                    Action::Prompt => prompt_form::about(overview).to_owned(),
                    Action::NoResume => no_resume::about().to_owned(),
                    Action::HoldMerge | Action::LetNookMerge => {
                        merge_hold::about(action).to_owned()
                    }
                    Action::Update => say!("Bring in the new changes").to_owned(),
                    Action::PullRequest => match &overview.pull_request {
                        Some(open) => say!("Push to PR #{number}", number = open.number),
                        None => say!("Open a pull request").to_owned(),
                    },
                    Action::Merge | Action::Close => {
                        let open = overview.pull_request.as_ref();
                        let number = open.map_or(0, |open| open.number);
                        if action == Action::Close {
                            say!("Close PR #{number}", number)
                        } else {
                            say!("Merge PR #{number}", number)
                        }
                    }
                    Action::Drop if overview.never_ran() => say!("Cancel").to_owned(),
                    Action::Reject | Action::Stop | Action::Drop => sentence(action.label()),
                };
                entries.push(acts(keys, action.key(), name));
            }
            if self.offers_a_start(overview) && !self.is_on_the_board() {
                let talks = acts(keys, KeyAction::Talk, say!("Talk to the agent"));
                entries.insert(talk_at, talks);
            }
            if self.is_on_the_board() || overview.why_no_terminal().is_none() {
                entries.push(opens_terminal(keys));
            }
            let details = self.details.as_ref().filter(|_| self.talk.is_none());
            // Before the results were read, there is nothing to choose.
            if details.is_none_or(Details::shows_another) {
                entries.push(acts(keys, KeyAction::Asked, say!("What was asked")));
            }
            if let Some((name, _)) = self.page() {
                let name = sentence(&say!("{name} on GitHub", name));
                entries.push(acts(keys, KeyAction::Page, name));
            }
            entries.extend(self.what_is_left_of(overview));
            if !entries.is_empty() {
                all.push(Section {
                    title: say!("Task {id}", id = overview.id),
                    entries,
                });
            }
        }
        for (title, entries) in [(say!("Move"), self.moves_here()), (say!("Go"), self.ways())] {
            if !entries.is_empty() {
                let title = title.to_owned();
                all.push(Section { title, entries });
            }
        }
        all
    }

    /// The key of a talk asks who it is for there.
    fn is_on_the_board(&self) -> bool {
        self.details.is_none() && self.closed.is_none()
    }

    fn what_an_open_conversation_has(&self, overview: &Task) -> Vec<Entry> {
        let keys = &self.keys();
        match &self.talk {
            None if overview.has_open_talk() && !self.is_on_the_board() => {
                vec![acts(keys, KeyAction::Talk, say!("Go on talking"))]
            }
            Some(talk) if talk.is_open() => {
                let decided = if self.is_decided(overview) {
                    say!("It is not decided")
                } else {
                    say!("It is decided")
                };
                vec![
                    acts(keys, KeyAction::Talk, say!("Type to the agent")),
                    acts(keys, KeyAction::Decided, decided),
                    acts(keys, KeyAction::Finish, end()),
                ]
            }
            _ => Vec::new(),
        }
    }

    fn what_is_left_of(&self, task: &Task) -> Vec<Entry> {
        let keys = &self.keys();
        let mut entries = Vec::new();
        if task.note.is_some() {
            let opens = say!("Open an issue from the note");
            entries.push(acts(keys, KeyAction::IssueFromNote, opens));
        }
        entries
    }

    fn moves_here(&self) -> Vec<Entry> {
        let keys = &self.keys();
        if let Some(talk) = &self.talk {
            let part = talk.part(self.layout);
            let scroll = |part| match part {
                Part::Terminal => say!("Scroll the terminal"),
                Part::Changes => say!("Scroll the changes"),
            };
            let other = match (self.layout, part.other()) {
                (Layout::Columns, other) => scroll(other),
                (Layout::List, Part::Terminal) => say!("Show the terminal"),
                (Layout::List, Part::Changes) => say!("Show the changes"),
            };
            let mut entries = scrolls(keys, scroll(part));
            entries.push(acts(keys, KeyAction::OtherPart, other));
            return entries;
        }
        match &self.details {
            Some(details) => moves_of(details, keys),
            None if self.chosen().is_none() => Vec::new(),
            None if self.closed.is_some() => {
                let mut entries = moves_with(keys, STEPS, say!("Task"));
                entries.extend(moves_with(keys, ENDS, say!("First, last task")));
                entries.extend(moves_with(keys, HALVES, say!("By half of the list")));
                entries
            }
            None => {
                let sides = [KeyAction::Left, KeyAction::Right];
                let mut entries = match self.layout {
                    Layout::Columns => moves_with(keys, sides, say!("Column")),
                    Layout::List => Vec::new(),
                };
                entries.extend(moves_with(keys, STEPS, say!("Task")));
                entries.extend(moves_with(keys, ENDS, say!("First, last task")));
                entries.extend(moves_with(keys, HALVES, say!("3 tasks down, up")));
                entries.push(moves("0-9", say!("A task by its number")));
                entries
            }
        }
    }

    fn ways(&self) -> Vec<Entry> {
        let keys = &self.keys();
        if let Some(talk) = &self.talk {
            return ways_of_a_talk(keys, talk.is_open());
        }
        let mut all = Vec::new();
        let searched = if let Some(details) = &self.details {
            let back = match (details.pane, details.came_from()) {
                (Pane::Text, _) => say!("Back to the list").to_owned(),
                (Pane::List, Some(task)) => say!("Back to task {task}", task),
                (Pane::List, None) if self.closed.is_some() => {
                    say!("Back to the closed tasks").to_owned()
                }
                (Pane::List, None) => say!("Back to the board").to_owned(),
            };
            all.push(acts(keys, KeyAction::Back, back));
            details.search.is_some()
        } else {
            if self.closed.is_some() {
                all.push(acts(keys, KeyAction::Back, say!("Back to the board")));
            }
            self.search.is_some()
        };
        if self.is_on_the_board() {
            let talks = say!("Open a conversation");
            all.push(acts(keys, KeyAction::Talk, talks));
            if self.chosen().is_none() {
                all.push(opens_terminal(keys));
            }
            let others = self.answers_without_asking().into_iter();
            all.extend(others.map(|(action, whom)| acts(keys, action, whom)));
        }
        let in_closed = self.closed.is_some() && self.details.is_none();
        if !in_closed && !self.board().column(Group::NeedsYou).is_empty() {
            all.push(acts(
                keys,
                KeyAction::NextNeeding,
                say!("Next that needs you"),
            ));
            all.push(acts(
                keys,
                KeyAction::PreviousNeeding,
                say!("The one before"),
            ));
        }
        if searched {
            all.push(acts(keys, KeyAction::NextMatch, say!("Next match")));
            all.push(acts(keys, KeyAction::PreviousMatch, say!("Previous match")));
            all.push(does("esc", KeyCode::Esc, say!("End the search")));
        }
        // They can have the same key, which is that of the search then.
        let mut of_new = keys.of(KeyAction::New).iter();
        if !searched || !of_new.any(|key| keys.of(KeyAction::NextMatch).contains(key)) {
            all.push(acts(keys, KeyAction::New, say!("New task")));
        }
        let find = if self.details.is_some() {
            say!("Find in the text")
        } else {
            say!("Find a task")
        };
        all.push(finds(keys, find));
        all.push(acts(keys, KeyAction::Command, say!("Type a command")));
        all.push(explains(keys));
        if self.is_on_the_board() {
            all.push(acts(keys, KeyAction::Closed, say!("Closed tasks")));
            if self.space_with_issues().live.issues().is_some() {
                let waiting = say!("Issues waiting for you");
                all.push(acts(keys, KeyAction::WaitingIssues, waiting));
                let reads = say!("Read the issues now");
                all.push(acts(keys, KeyAction::ReadIssues, reads));
            }
            all.extend(updates_base(keys, self.space_to_update()));
            all.push(acts(keys, KeyAction::Projects, say!("Projects")));
            if self.layout == Layout::List || self.chosen().is_none() {
                all.push(acts(keys, KeyAction::Left, say!("Projects too")));
            }
            all.push(acts(
                keys,
                KeyAction::SwitchList,
                say!("Hide or show the list"),
            ));
            all.extend(moves_with(
                keys,
                NEAR_PROJECTS,
                say!("Next, previous project"),
            ));
            if self.keyboard == Keyboard::Exact {
                all.push(moves("ctrl+1-9", say!("A project by its number")));
            }
            all.push(shows_usage(keys));
            all.push(has_settings(keys));
            all.push(updates(keys));
            all.push(leaves_twice(keys));
        } else {
            all.push(leaves());
        }
        all
    }

    fn choices(&self) -> Vec<Press> {
        let sections = self.sections();
        let entries = sections.iter().flat_map(|section| &section.entries);
        entries.filter_map(|entry| entry.key).collect()
    }

    pub(crate) fn open_menu(&mut self) {
        self.menu = self.choices().first().copied();
    }

    /// `None` if the list is closed. The first one, if what was chosen cannot be done anymore.
    pub(crate) fn menu_place(&self) -> Option<usize> {
        let chosen = self.menu?;
        let place = self.choices().iter().position(|key| *key == chosen);
        Some(place.unwrap_or(0))
    }

    /// Returns whether that was all. Any other key closes the list, and does what it always does.
    pub(crate) fn menu_key(&mut self, key: KeyEvent) -> bool {
        let (Some(chosen), Some(at)) = (self.menu, self.menu_place()) else {
            return false;
        };
        self.menu = None;
        let choices = self.choices();
        let last = choices.len().saturating_sub(1);
        let next = match key.code {
            KeyCode::Down if at == last => 0,
            KeyCode::Down => at + 1,
            KeyCode::Up => at.checked_sub(1).unwrap_or(last),
            KeyCode::Enter => {
                // What was chosen on the screen, also if the list is another one now.
                self.choose_entry(chosen);
                return true;
            }
            KeyCode::Esc => return true,
            // The key that opened it.
            _ => return has(&self.keys(), KeyAction::Menu, key),
        };
        self.menu = choices.get(next).copied();
        true
    }

    pub(crate) fn choose_entry(&mut self, press: Press) {
        self.menu = None;
        self.press(press);
    }
}

fn moves_of(details: &Details, keys: &Keys) -> Vec<Entry> {
    let (steps, side, name) = match details.pane {
        Pane::List => (
            say!("Reason, file, log"),
            KeyAction::Right,
            say!("To the text"),
        ),
        Pane::Text => (say!("Scroll"), KeyAction::Left, say!("To the list")),
    };
    let mut all = moves_with(keys, STEPS, steps);
    all.push(acts(keys, side, name));
    // It is known with a key. Without one, nothing else goes on to a task of the list.
    if keys.of(KeyAction::Open).is_empty() {
        all.push(acts(keys, KeyAction::Open, say!("Open it, or go on")));
    }
    all.extend(moves_with(keys, ENDS, say!("First, last")));
    all.extend(moves_with(keys, HALVES, say!("Scroll the text")));
    if details.has_other_stream() {
        let other = if details.shows_stderr() {
            say!("The standard output")
        } else {
            say!("The standard error")
        };
        all.push(acts(keys, KeyAction::OtherOutput, other));
    }
    all
}

fn ways_of_a_talk(keys: &Keys, is_open: bool) -> Vec<Entry> {
    let mut all = vec![acts(keys, KeyAction::Back, say!("Back to the details"))];
    if is_open {
        all.push(does("ctrl+g", control('g'), say!("Send ctrl+g, and type")));
    }
    all.extend([
        acts(keys, KeyAction::New, say!("New task")),
        acts(keys, KeyAction::Command, say!("Type a command")),
        explains(keys),
        leaves(),
    ]);
    all
}

pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) {
    let Some(at) = app.menu_place() else {
        return;
    };
    let theme = ui.theme();
    let sections = app.sections();
    app.menu = app.choices().get(at).copied();
    let narrow = app.layout == Layout::List;
    let columns: Vec<&[Section]> = match sections.as_slice() {
        // The first two stand below each other.
        [_, _, _] if narrow => vec![&sections[..2], &sections[2..]],
        all => all.chunks(1).collect(),
    };
    let count = u16::try_from(columns.len()).unwrap_or(1).max(1);
    let rows_of = |column: &&[Section]| {
        let rows = column.iter().map(|section| section.entries.len() + 1);
        u16::try_from(rows.sum::<usize>()).unwrap_or(u16::MAX)
    };
    let rows = columns.iter().map(rows_of).max().unwrap_or(0);
    let keys = say!("Press a key, or ↑ ↓ and enter");
    let hint = format!("{keys}    esc  {}", say!("Close"));
    let for_hint = crate::parts::columns(&hint) + 4;
    let width = screen.width.min((count * COLUMN_WIDTH).max(for_hint));
    let height = rows.saturating_add(4).min(screen.height.saturating_sub(1));
    let frame = Rect {
        x: screen.x,
        y: screen.bottom().saturating_sub(1 + height),
        width,
        height,
    };
    let mut ui = ui.within(frame);
    ui.fill(frame, Hue::Panel);
    let edge = (&THIN, theme.edge(Hue::Yellow));
    let mut inside = ui.titled(frame, edge, (say!("What you can do here"), Hue::Yellow));
    ui.hits
        .extend([(screen, Does::Close), (frame, Does::Nothing)]);
    let last = inside.take_bottom(1);
    ui.canvas.put(last.x + 2, last.y, &hint, theme.fg(Hue::Dim));
    inside.take_bottom(1);
    let column_width = width.saturating_sub(4) / count;
    let mut ui = ui.within(inside);
    let mut x = frame.x + 2;
    for column in columns {
        let mut y = frame.y + 1;
        for section in column {
            ui.canvas.put(x, y, &section.title, theme.bold(Hue::Blue));
            y += 1;
            for entry in &section.entries {
                let row = Rect {
                    x,
                    y,
                    width: column_width.saturating_sub(1),
                    height: 1,
                };
                let mut name = theme.fg(Hue::Dim);
                if let Some(key) = entry.key {
                    let is_chosen = app.menu == Some(key);
                    ui.row_ground(row, is_chosen);
                    name = theme.marked(Hue::Text, is_chosen || ui.look.is_over(row));
                    if y < inside.bottom() {
                        ui.hits.push((row, Does::Entry(key)));
                    }
                }
                ui.canvas
                    .put(x + 1, y, &entry.label, theme.bold(Hue::Yellow));
                let name_at = NAME_AT.max(crate::parts::columns(&entry.label) + 2);
                let room = usize::from(row.width.saturating_sub(name_at));
                ui.canvas.put(x + name_at, y, &fit(&entry.name, room), name);
                y += 1;
            }
        }
        x += column_width;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use nook_client::ui_settings::KeyAction;
    use nook_protocol::config::OnFail;
    use nook_protocol::task::{Task, TaskId, TaskState};
    use nook_words::{Language, say, with_language};
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, Bottom};
    use crate::fixtures::*;
    use crate::keys::{Press, pressed};
    use crate::parts::control;
    use crate::reader::Source;
    use crate::theme::Scheme;
    use crate::ui::Does;

    /// Another way to do what an entry of the list does.
    const SAME: [(KeyCode, &str); 11] = [
        (KeyCode::Left, "h"),
        (KeyCode::Right, "l"),
        (KeyCode::Up, "k"),
        (KeyCode::Down, "j"),
        (KeyCode::Home, "gg"),
        (KeyCode::Char('g'), "gg"),
        (KeyCode::End, "G"),
        (KeyCode::Char('q'), "q q"),
        (KeyCode::Enter, "l"),
        (KeyCode::Enter, "i"),
        (KeyCode::Enter, "!"),
    ];

    const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

    /// Three tasks in `state`, so that there is something before and after the chosen one.
    fn board(state: TaskState, size: (u16, u16)) -> App {
        let mut tasks: Vec<Task> = (1..=9).map(|id| task(id, state, "why", 1)).collect();
        tasks.push(task(20, TaskState::Queued, "why", 1));
        tasks.push(task(21, TaskState::Failed, "why", 1));
        tasks.push(task(22, TaskState::Passed, "why", 1));
        let mut app = app(Scheme::Plain, tasks);
        render(&mut app, size.0, size.1);
        app.spaces.shown_mut().select(TaskId::new(5).unwrap());
        app.settle_details();
        render(&mut app, size.0, size.1);
        answer_about_the_chosen(&mut app);
        app
    }

    /// Before that, the list of keys leaves out what the daemon could refuse.
    fn answer_about_the_chosen(app: &mut App) {
        let overview = app.spaces.shown().selected_task().unwrap().clone();
        give_results(app, results(&overview));
    }

    /// The log has two streams, and the middle of its text is in view.
    fn details(state: TaskState, size: (u16, u16), keys: &str) -> App {
        let mut app = board(TaskState::Failed, size);
        let overview = app.spaces.shown().selected_task().unwrap().clone();
        let results = checked(results(&overview), "test", 1, OnFail::Fail);
        let read = |_: &Source| {
            let lines = (0..99).map(|line| format!("line {line}\n"));
            [lines.collect::<String>(), "x".to_owned()]
        };
        open(&mut app, results, &read);
        render(&mut app, size.0, size.1);
        put(&mut app, task(5, state, "why", 1));
        app.settle_details();
        press(
            &mut app,
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
        );
        type_keys(&mut app, keys);
        render(&mut app, size.0, size.1);
        app
    }

    pub(crate) type Made = (String, Box<dyn Fn() -> App + Sync>);

    pub(crate) fn screens(size: (u16, u16)) -> Vec<Made> {
        let mut all: Vec<Made> = Vec::new();
        let no_task = move || {
            let mut app = app(Scheme::Plain, vec![]);
            render(&mut app, size.0, size.1);
            app
        };
        all.push(("no task".to_owned(), Box::new(no_task)));
        let synced = move || {
            let mut app = board(TaskState::Failed, size);
            tell_sync(&mut app, Some(sync_of_three()));
            render(&mut app, size.0, size.1);
            app
        };
        all.push(("the issues are read".to_owned(), Box::new(synced)));
        let searched = move || {
            let mut app = board(TaskState::Failed, size);
            type_keys(&mut app, "/why");
            press(&mut app, KeyCode::Enter);
            render(&mut app, size.0, size.1);
            answer_about_the_chosen(&mut app);
            app
        };
        all.push(("a search".to_owned(), Box::new(searched)));
        let found = move || {
            let mut app = details(TaskState::Failed, size, "/line");
            press(&mut app, KeyCode::Enter);
            render(&mut app, size.0, size.1);
            app
        };
        all.push(("a search in a text".to_owned(), Box::new(found)));
        for keys in ["", "o"] {
            let make = move || {
                let mut app = board(TaskState::Failed, size);
                let from_issue = Task {
                    issue: Some(issue(52)),
                    ..task(5, TaskState::Failed, "why", 1)
                };
                put(&mut app, from_issue.clone());
                open(&mut app, results(&from_issue), &|_| {
                    [String::new(), String::new()]
                });
                type_keys(&mut app, keys);
                render(&mut app, size.0, size.1);
                app
            };
            all.push((format!("a task from an issue {keys}"), Box::new(make)));
        }
        for keys in ["q", "", "a", "f"] {
            let make = move || {
                let mut app = board(TaskState::Failed, size);
                let running = task(5, TaskState::Running, "why", 1);
                put(
                    &mut app,
                    Task {
                        interactive: true,
                        ..running
                    },
                );
                talk_to(&mut app, 5, size, b"ready");
                press(&mut app, control('g'));
                type_keys(&mut app, keys);
                app.bottom = Bottom::Keys;
                render(&mut app, size.0, size.1);
                app
            };
            all.push((format!("a conversation {keys}"), Box::new(make)));
        }
        for wanted in ["lead-beside", "lead-ended"] {
            let make = move || {
                let mut all = lead_screens(Scheme::Plain, size).into_iter();
                let (_, mut app) = all.find(|(name, _)| *name == wanted).unwrap();
                print_lead(&mut app, &"more\r\n".repeat(60));
                render(&mut app, size.0, size.1);
                app
            };
            all.push((wanted.to_owned(), Box::new(make)));
        }
        let shell = move || {
            let mut all = shell_screens(Scheme::Plain, size).into_iter();
            let (_, mut app) = all.find(|(name, _)| *name == "terminal-beside").unwrap();
            print_lead(&mut app, &"more\r\n".repeat(60));
            render(&mut app, size.0, size.1);
            app
        };
        all.push(("a shell".to_owned(), Box::new(shell)));
        for state in states() {
            if !state.is_closed() {
                let make = move || board(state, size);
                all.push((format!("board {state}"), Box::new(make)));
            }
            for keys in ["h", "l"] {
                let make = move || details(state, size, keys);
                let name = format!("details {state} {keys}");
                all.push((name, Box::new(make)));
            }
        }
        all
    }

    /// The screen, and what else a key can change.
    fn seen(app: &mut App, size: (u16, u16)) -> String {
        let screen = text(&render(app, size.0, size.1));
        let pane = app.details.as_ref().map(|details| details.pane);
        format!(
            "{screen}\n{:?} {:?} {}",
            app.spaces.shown().selected,
            pane,
            app.leave
        )
    }

    #[test]
    fn every_entry_works_and_no_key_that_works_is_missing() {
        // Each screen is drawn for each key, so the work is shared out.
        let all: Vec<_> = [(120, 34), (80, 24)]
            .into_iter()
            .flat_map(|size| screens(size).into_iter().map(move |made| (size, made)))
            .collect();
        let next = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while let Some((size, (name, make))) =
                        all.get(next.fetch_add(1, Ordering::Relaxed))
                    {
                        let name = format!("{name} {size:?}");
                        let app = make();
                        every_entry_works(&name, *size, &app);
                        no_key_is_missing(&name, *size, &app);
                    }
                });
            }
        });
    }

    #[test]
    fn every_entry_can_be_read_whole_in_every_language() {
        let size = (80, 24);
        let mut cut = BTreeSet::new();
        for language in Language::ALL {
            with_language(language, || {
                for (_, make) in screens(size) {
                    let mut app = make();
                    type_keys(&mut app, " ");
                    let shown = text(&render(&mut app, size.0, size.1));
                    let names = { app.sections().into_iter() }
                        .flat_map(|it| it.entries)
                        .map(|entry| entry.name)
                        .chain([format!("esc  {}", say!("Close"))]);
                    let names = names.filter(|name| !shown.contains(name));
                    cut.extend(names.map(|name| format!("{}: {name}", language.name())));
                }
            });
        }
        assert!(cut.is_empty(), "{cut:#?}");
    }

    #[test]
    fn a_conversation_that_goes_on_can_be_opened_from_the_details() {
        for (interactive, expected) in [(true, 1), (false, 0)] {
            let talks = Task {
                interactive,
                ..task(1, TaskState::Running, "setup finished", 60)
            };
            let mut app = app(Scheme::Plain, vec![talks]);
            press(&mut app, KeyCode::Enter);
            let entries = app.sections().into_iter().flat_map(|it| it.entries);
            let opens = entries.filter(|it| it.label == "i" && it.name == "Go on talking");
            assert_eq!(opens.count(), expected, "{interactive}");
        }
    }

    fn every_entry_works(name: &str, size: (u16, u16), shown: &App) {
        let before = seen(&mut shown.clone(), size);
        let choices = shown.choices();
        for (at, key) in choices.iter().enumerate() {
            assert!(!choices[..at].contains(key), "{name}: {key:?} twice");
            let mut app = shown.clone();
            type_keys(&mut app, " ");
            for _ in 0..at {
                press(&mut app, KeyCode::Down);
            }
            press(&mut app, KeyCode::Enter);
            assert!(!matches!(app.bottom, Bottom::Wrong(_)), "{name}: {key:?}");
            assert_ne!(seen(&mut app, size), before, "{name}: {key:?}");
        }
    }

    fn no_key_is_missing(name: &str, size: (u16, u16), fresh: &App) {
        let mut keys: Vec<KeyEvent> = (' '..='~').map(|char| KeyCode::Char(char).into()).collect();
        keys.extend(('a'..='z').map(control));
        let others = [
            KeyCode::Esc,
            KeyCode::Tab,
            KeyCode::BackTab,
            KeyCode::Backspace,
            KeyCode::Delete,
            KeyCode::Insert,
            KeyCode::PageUp,
            KeyCode::PageDown,
        ];
        keys.extend(others.map(KeyEvent::from));
        keys.extend(SAME.map(|(code, _)| KeyEvent::from(code)));
        let sections = fresh.sections();
        let entries = sections.iter().flat_map(|section| &section.entries);
        let shown: Vec<&str> = entries
            .flat_map(|entry| match &*entry.label {
                "ctrl+d/u" => vec!["ctrl+d", "ctrl+u"],
                "ctrl+j/k" => vec!["ctrl+j", "ctrl+k"],
                "0-9" => DIGITS.to_vec(),
                "/ ctrl+f" => vec!["/", "ctrl+f"],
                moves if entry.key.is_none() => moves.split(' ').collect(),
                label => vec![label],
            })
            .collect();
        keys.retain(|key| {
            let label = match key.code {
                KeyCode::Char(char) if key.modifiers == KeyModifiers::CONTROL => {
                    format!("ctrl+{char}")
                }
                KeyCode::Char(char) => char.to_string(),
                KeyCode::Enter => "enter".to_owned(),
                KeyCode::BackTab => "shift+tab".to_owned(),
                other => other.to_string().to_lowercase(),
            };
            let mut same = SAME.iter().filter(|(code, _)| *code == key.code);
            let is_shown = shown.contains(&label.as_str())
                || same.any(|(_, label)| shown.contains(label))
                || (key.code == KeyCode::Esc && shown.contains(&"q"));
            // These two open this list and leave, on every screen.
            !is_shown && key.code != KeyCode::Char(' ') && *key != control('c')
        });

        // Pressed one after the other, because a key that is not shown changes nothing.
        let before = seen(&mut fresh.clone(), size);
        let works = |keys: &[KeyEvent]| {
            let mut app = fresh.clone();
            for &key in keys {
                press(&mut app, key);
            }
            if matches!(
                app.bottom,
                Bottom::Wrong(_) | Bottom::Message(_) | Bottom::Done { .. }
            ) {
                app.bottom = Bottom::Keys;
            }
            seen(&mut app, size) != before
        };
        // A later key can undo what a movement did, so each is also pressed alone.
        let moves = |key: &KeyEvent| SAME.iter().any(|(code, _)| *code == key.code);
        if works(&keys) || keys.iter().any(|key| moves(key) && works(&[*key])) {
            keys.retain(|&key| works(&[key]));
            panic!("{name}: {keys:?} are missing in {shown:?}");
        }
    }

    #[test]
    fn a_click_on_an_entry_does_the_same_as_its_key() {
        for size in [(120, 34), (80, 24)] {
            let keys = board(TaskState::NeedsReview, size).choices();
            for key in keys {
                let mut by_key = board(TaskState::NeedsReview, size);
                press(&mut by_key, pressed(key));

                let mut by_mouse = board(TaskState::NeedsReview, size);
                type_keys(&mut by_mouse, " ");
                render(&mut by_mouse, size.0, size.1);
                let row = by_mouse.hits.place(&Does::Entry(key)).unwrap();
                click(&mut by_mouse, (row.x, row.y));

                assert_eq!(
                    seen(&mut by_mouse, size),
                    seen(&mut by_key, size),
                    "{key:?}"
                );
            }
        }
    }

    #[test]
    fn a_task_that_never_ran_is_cancelled_and_one_that_waits_to_run_again_is_dropped() {
        for state in [TaskState::Waiting, TaskState::Queued] {
            for (runs, expected) in [(1, "Cancel"), (2, "Drop")] {
                let waits = Task {
                    runs,
                    ..task(1, state, "why", 1)
                };
                let mut app = app(Scheme::Plain, vec![waits]);
                render(&mut app, 120, 34);
                let sections = app.sections();
                let mut entries = sections.iter().flat_map(|section| &section.entries);
                let entry = entries.find(|entry| entry.label == "D").unwrap();
                assert_eq!(entry.name, expected, "{state}, run {runs}");
            }
        }
    }

    fn open_before_an_answer(size: (u16, u16)) -> (App, Task) {
        let overview = task(5, TaskState::Failed, "test: exit code 101", 1);
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        app.settle_details();
        render(&mut app, size.0, size.1);
        type_keys(&mut app, " ");
        render(&mut app, size.0, size.1);
        (app, overview)
    }

    #[test]
    fn what_is_chosen_in_the_list_stays_chosen_when_the_answer_adds_entries_before_it() {
        let size = (120, 34);
        let asked = Press::Do(KeyAction::Asked);
        let (mut app, overview) = open_before_an_answer(size);
        while app.menu != Some(asked) {
            press(&mut app, KeyCode::Down);
        }
        render(&mut app, size.0, size.1);
        let row = app.hits.place(&Does::Entry(asked)).unwrap();
        let before = app.menu_place();
        give_results(&mut app, results(&overview));
        assert!(app.menu_place() > before);

        let (mut by_enter, mut by_mouse) = (app.clone(), app.clone());
        press(&mut by_enter, KeyCode::Enter);
        click(&mut by_mouse, (row.x, row.y));
        let mut by_key = app.clone();
        press(&mut by_key, KeyCode::Esc);
        press(&mut by_key, pressed(asked));
        let expected = seen(&mut by_key, size);
        assert!(by_key.details.is_some());
        assert_eq!(seen(&mut by_enter, size), expected);
        assert_eq!(seen(&mut by_mouse, size), expected);

        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Down);
        assert_eq!(app.menu, Some(asked));
    }

    #[test]
    fn when_the_chosen_entry_is_gone_nothing_else_is_done_and_the_first_one_is_chosen() {
        let size = (120, 34);
        let (mut app, overview) = open_before_an_answer(size);
        give_results(&mut app, results(&overview));
        let fix = Press::Do(KeyAction::Fix);
        while app.menu != Some(fix) {
            press(&mut app, KeyCode::Down);
        }
        put(&mut app, task(5, TaskState::Running, "a fix started", 1));

        let mut entered = app.clone();
        press(&mut entered, KeyCode::Enter);
        assert!(entered.menu.is_none() && entered.form.is_none() && entered.details.is_none());
        render(&mut app, size.0, size.1);
        assert_eq!(app.menu, Some(Press::Do(KeyAction::Open)));
    }

    #[test]
    fn the_list_closes_without_doing_anything() {
        for way_out in ["esc", "space", "outside"] {
            let size = (120, 34);
            let mut app = board(TaskState::Failed, size);
            let before = seen(&mut app, size);
            type_keys(&mut app, " ");
            assert!(seen(&mut app, size).contains("What you can do here"));
            match way_out {
                "esc" => press(&mut app, KeyCode::Esc),
                "space" => type_keys(&mut app, " "),
                _ => click(&mut app, (0, 0)),
            }
            assert_eq!(seen(&mut app, size), before, "{way_out}");
        }
    }

    #[test]
    fn down_on_the_last_entry_goes_to_the_first_one_and_up_goes_back() {
        let mut app = board(TaskState::Failed, (120, 34));
        type_keys(&mut app, " ");
        let last = app.choices().len() - 1;
        press(&mut app, KeyCode::Up);
        assert_eq!(app.menu_place(), Some(last));
        press(&mut app, KeyCode::Down);
        assert_eq!(app.menu_place(), Some(0));
        press(&mut app, KeyCode::Down);
        assert_eq!(app.menu_place(), Some(1));
    }

    #[test]
    fn an_entry_without_room_cannot_be_clicked() {
        let mut cut = 0;
        for height in 10..34 {
            let mut app = board(TaskState::Failed, (120, height));
            type_keys(&mut app, " ");
            let shown = text(&render(&mut app, 120, height));
            let hint = shown
                .lines()
                .position(|row| row.contains("Press a key, or"));
            let hint = u16::try_from(hint.unwrap()).unwrap();
            for key in app.choices() {
                match app.hits.place(&Does::Entry(key)) {
                    // The row above the hint stays empty.
                    Some(row) => assert!(row.y + 1 < hint, "{height} {key:?}"),
                    None => cut += 1,
                }
            }
        }
        assert!(cut > 0);
    }
}
