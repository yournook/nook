//! What the screens are drawn with: areas that are cut into parts, and one handle that draws
//! a part and notes what a click or the wheel does there.

use nook_core::protocol::{GroupId, LeadKey};
use nook_core::pull_request::MergeMethod;
use nook_core::queue::Priority;
use nook_core::task::TaskId;
use nook_core::ui_settings::KeyAction;
use ratatui::crossterm::event::KeyEvent;
use ratatui::layout::{Margin, Position, Rect};
use ratatui::style::{Modifier, Style};

use crate::app::Group;
use crate::canvas::{Border, Canvas, THICK, THIN};
use crate::details::Pane;
use crate::form::Row;
use crate::help::Topic;
use crate::keys::Press;
use crate::may_form::Part;
use crate::number::{Numbered, link};
use crate::parts::{self, Button, Look, columns, cross};
use crate::project_group::{Card, Entry};
use crate::select::Place;
use crate::text::{fit, fit_end, wrap};
use crate::theme::{Hue, Theme};

/// What a place on the screen is there for. A click does it, and the wheel moves what is
/// there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Does {
    /// Nothing, and it covers what is behind it.
    Nothing,
    /// Closes the window that is open.
    Close,
    /// The same as this key.
    Key(KeyEvent),
    /// The same as the key of this action, if it has one.
    Action(KeyAction),
    /// Shows a pull request or an issue.
    Number(Numbered),
    /// Gives the keys to the list of projects, which is opened if it was hidden.
    OpenProjects,
    /// The list of projects.
    Projects,
    /// Shows the board of a project or a group.
    Show(Entry),
    /// Hides the projects of a group in the list, or shows them.
    Fold(GroupId),
    AddProject,
    /// Chooses a task, or opens the one that is chosen.
    Task(Card),
    /// Chooses a conversation that is over, or opens the one that is chosen.
    Kept(LeadKey, u32),
    /// A column of the board.
    Column(Group),
    /// The board as one list.
    List,
    /// Chooses the item at this place in the list of the details.
    Item(usize),
    /// Chooses the next reason in the details that the user has not seen.
    NextReason,
    /// Gives a part of the details the keys.
    Pane(Pane),
    /// Gives the changes beside a conversation the keys.
    Changes,
    /// A text that can be selected, or the terminal of an agent.
    Text(Place),
    /// Opens the page on the web that the window is about.
    Page,
    /// Shows a topic of the help.
    Topic(Topic),
    /// Chooses the entry that does this in the list of what can be done.
    Entry(Press),
    /// Beside a dialog, which closes unless it has something that the user wrote.
    Leave,
    /// Gives a row of a dialog the keys.
    Row(Row),
    /// Gives the group of a project the keys in its dialog, or else its name.
    GroupRow(bool),
    /// Chooses what is at this place among what a lead may do.
    LeadMay(Part, usize),
    /// Chooses the project of a new task by the number of its space.
    InProject(u64),
    /// Chooses an agent in a dialog.
    Agent(String),
    /// Chooses how a pull request is merged.
    Method(MergeMethod),
    /// Chooses the priority of a task in a dialog.
    Priority(Priority),
    /// Chooses whether the task of a dialog waits for this one.
    After(TaskId),
    /// Marks the issue with this number for a task of its own, or takes the mark away.
    Mark(u64),
    /// Chooses the issue with this number among those that get a task.
    Planned(u64),
    /// Shows the tab of a new task with the issues, or the other one.
    Tab(bool),
    /// Chooses the item at this place in the list of a dialog, and goes on with it.
    Pick(usize),
}

impl From<Press> for Does {
    fn from(press: Press) -> Self {
        match press {
            Press::Key(key) => Self::Key(key),
            Press::Do(action) => Self::Action(action),
        }
    }
}

impl Does {
    /// Whether the wheel is for what is behind it.
    fn lets_the_wheel_through(&self) -> bool {
        matches!(
            self,
            Self::Key(_)
                | Self::Action(_)
                | Self::Number(_)
                | Self::OpenProjects
                | Self::Show(_)
                | Self::Fold(_)
                | Self::AddProject
                | Self::Task(_)
                | Self::Kept(..)
                | Self::Item(_)
                | Self::NextReason
        )
    }
}

/// Where things were drawn the last time, for the mouse.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Hits {
    /// The places in the order in which they were drawn: one covers those before it.
    pub(crate) places: Vec<(Rect, Does)>,
}

impl Hits {
    /// The place at `position` that is above the others there. For the wheel, that is the
    /// uppermost one that it moves.
    pub(crate) fn at(&self, position: Position, is_wheel: bool) -> Option<&(Rect, Does)> {
        let mut from_above = self.places.iter().rev();
        from_above.find(|(area, does)| {
            area.contains(position) && !(is_wheel && does.lets_the_wheel_through())
        })
    }

    /// Where the text `place` was drawn, if it was.
    pub(crate) fn text(&self, place: Place) -> Option<Rect> {
        let mut places = self.places.iter();
        let text = places.find(|(_, does)| *does == Does::Text(place));
        text.map(|(area, _)| *area)
    }

    /// The text at `position` that can be selected, with its area. The empty column at each
    /// side belongs to it, but not to the terminal of an agent.
    pub(crate) fn text_at(&self, position: Position) -> Option<(Rect, Place)> {
        let mut from_above = self.places.iter().rev();
        from_above.find_map(|&(area, ref does)| match does {
            Does::Text(place) => {
                let beside = u16::from(!matches!(place, Place::Agent | Place::SignIn));
                let with_sides = Rect {
                    x: area.x.saturating_sub(beside),
                    width: area.width + 2 * beside,
                    ..area
                };
                with_sides
                    .contains(position)
                    .then_some(Some((area, *place)))
            }
            // The changes can cover the terminal.
            Does::Changes => area.contains(position).then_some(None),
            _ => None,
        })?
    }
}

/// Cutting an area into parts. What is taken away from one is not in it anymore.
pub(crate) trait Area: Sized {
    /// The row that is `at` rows below the first one. It has no height below the last one.
    fn row(self, at: u16) -> Rect;
    /// What is inside a border.
    fn inside(self) -> Rect;
    /// What is between an empty column at each side.
    fn inset(self) -> Rect;
    fn take_left(&mut self, columns: u16) -> Rect;
    fn take_right(&mut self, columns: u16) -> Rect;
    fn take_top(&mut self, rows: u16) -> Rect;
    fn take_bottom(&mut self, rows: u16) -> Rect;
}

impl Area for Rect {
    fn row(mut self, at: u16) -> Rect {
        self.take_top(at);
        self.take_top(1)
    }

    fn inside(self) -> Rect {
        self.inner(Margin::new(1, 1))
    }

    fn inset(self) -> Rect {
        self.inner(Margin::new(1, 0))
    }

    fn take_left(&mut self, columns: u16) -> Rect {
        let width = columns.min(self.width);
        let taken = Self { width, ..*self };
        (self.x, self.width) = (self.x + width, self.width - width);
        taken
    }

    fn take_right(&mut self, columns: u16) -> Rect {
        let mut taken = *self;
        *self = taken.take_left(self.width.saturating_sub(columns));
        taken
    }

    fn take_top(&mut self, rows: u16) -> Rect {
        let height = rows.min(self.height);
        let taken = Self { height, ..*self };
        (self.y, self.height) = (self.y + height, self.height - height);
        taken
    }

    fn take_bottom(&mut self, rows: u16) -> Rect {
        let mut taken = *self;
        *self = taken.take_top(self.height.saturating_sub(rows));
        taken
    }
}

/// What a screen is drawn with. What draws a part also notes what a click on it does.
pub(crate) struct Ui<'a> {
    pub(crate) canvas: Canvas<'a>,
    pub(crate) look: Look,
    /// The places of what was drawn, as in [`Hits`].
    pub(crate) hits: &'a mut Vec<(Rect, Does)>,
}

impl Ui<'_> {
    /// The same, clipped to `area`.
    pub(crate) fn within(&mut self, area: Rect) -> Ui<'_> {
        Ui {
            canvas: self.canvas.within(area),
            look: self.look,
            hits: self.hits,
        }
    }

    pub(crate) fn theme(&self) -> Theme {
        self.look.theme
    }

    /// How many rows a screen keeps at its end: the last one, and the one for a message above
    /// it. Without hints, one row is for both.
    pub(crate) fn last_rows(&self) -> u16 {
        1 + u16::from(self.look.has_hints)
    }

    pub(crate) fn fill(&mut self, area: Rect, hue: Hue) {
        self.canvas.fill(area, self.look.theme.ground(hue));
    }

    /// Writes what fits of `text` from the left end of `row` on. Returns where it is.
    pub(crate) fn put(&mut self, row: Rect, text: &str, style: Style) -> Rect {
        let text = fit(text, row.width.into());
        if row.height > 0 {
            self.canvas.put(row.x, row.y, &text, style);
        }
        let width = columns(&text);
        Rect { width, ..row }
    }

    /// The same, and takes the columns of the text away from `rest`, so that what is put
    /// next is after it.
    pub(crate) fn put_next(&mut self, rest: &mut Rect, text: &str, style: Style) -> Rect {
        let at = self.put(*rest, text, style);
        rest.take_left(at.width)
    }

    /// The same at the right end of `rest`, so that what is put last next is before it.
    pub(crate) fn put_last(&mut self, rest: &mut Rect, text: &str, style: Style) -> Rect {
        let text = fit(text, rest.width.into());
        let at = rest.take_right(columns(&text));
        self.put(at, &text, style)
    }

    /// Does what [`put_next`](Self::put_next) does. The number of `to` in the text can be
    /// clicked.
    pub(crate) fn put_linked(
        &mut self,
        rest: &mut Rect,
        text: &str,
        style: Style,
        to: Option<&Numbered>,
    ) {
        let text = fit(text, rest.width.into());
        let at = self.put_next(rest, &text, style);
        if let Some(to) = to {
            let text = (at.x, at.y, text.as_str());
            link(&mut self.canvas, self.look, text, to, self.hits);
        }
    }

    /// Writes `text` in the rows of `area`, wrapped.
    pub(crate) fn put_lines(&mut self, area: Rect, text: &str, style: Style) {
        let lines = wrap(text, area.width.into(), area.height.into());
        for (line, row) in lines.iter().zip(area.rows()) {
            self.put(row, line, style);
        }
    }

    /// Draws `all` from the left end of `row` on, as far as there is room. Returns the
    /// columns that they took, with one empty cell after each.
    pub(crate) fn buttons(&mut self, row: Rect, all: &[Button]) -> u16 {
        parts::buttons(&mut self.canvas, self.look, row, all, self.hits)
    }

    /// Takes a button and the two empty cells after it from the left of `row`. Returns whether
    /// there was room for it.
    pub(crate) fn large_button(&mut self, row: &mut Rect, button: &Button) -> bool {
        let used = self.buttons(*row, std::slice::from_ref(button));
        row.take_left(used + 1);
        used > 0
    }

    pub(crate) fn foot(&mut self, row: Rect, all: &[Button], moves: &str) {
        parts::foot(&mut self.canvas, self.look, row, all, moves, self.hits);
    }

    /// Draws the [foot](Self::foot) of the screen, unless the user hides it.
    pub(crate) fn hints(&mut self, row: Rect, all: &[Button], moves: &str) {
        if self.look.has_hints {
            self.foot(row, all, moves);
        }
    }

    /// Draws a border with a title. Returns what is inside it.
    pub(crate) fn titled(
        &mut self,
        area: Rect,
        (border, line): (&Border, Style),
        (title, hue): (&str, Hue),
    ) -> Rect {
        let title = (title, self.theme().bold(hue));
        parts::titled(&mut self.canvas, area, border, line, title);
        area.inside()
    }

    /// Says something at the right end of the lower edge of the frame `area`.
    pub(crate) fn hint(&mut self, area: Rect, hint: &str) {
        parts::edge_hint(&mut self.canvas, area, hint, self.look.theme);
    }

    /// Draws the `frame` of a screen that is open over the board, with the button of the
    /// help, because it covers that of the first row. A click on its cross or beside it
    /// closes it. Returns what is inside it.
    pub(crate) fn window(&mut self, screen: Rect, frame: Rect, title: (&str, Hue)) -> Rect {
        self.fill(frame, Hue::Ground);
        let (inside, cross) = self.with_cross(screen, frame, &THICK, title);
        let help = Rect {
            x: cross.x.saturating_sub(4),
            ..cross
        };
        if help.x > frame.x {
            let ground = if self.look.is_over(help) {
                Hue::Hover
            } else {
                Hue::Surface
            };
            self.fill(help, ground);
            let style = self.theme().bold(Hue::Yellow);
            self.canvas.put(help.x, help.y, " ? ", style);
            self.hits.push((help, Does::Action(KeyAction::Help)));
        }
        inside
    }

    /// The same for a dialog, which is over everything else and has no button of the help.
    pub(crate) fn dialog(&mut self, screen: Rect, frame: Rect, title: (&str, Hue)) -> Rect {
        self.fill(frame, Hue::Panel);
        self.with_cross(screen, frame, &THIN, title).0
    }

    /// The same for a dialog with a field, which a click beside it closes only if the field
    /// is empty. Its title can name the pull request or the issue that it is about.
    pub(crate) fn form(
        &mut self,
        screen: Rect,
        frame: Rect,
        (title, hue): (&str, Hue),
        number: Option<&Numbered>,
    ) -> Rect {
        self.fill(frame, Hue::Panel);
        let line = self.theme().edge(hue);
        let inside = self.titled(frame, (&THIN, line), (title, hue));
        let mut links = Vec::new();
        if let Some(number) = number {
            let shown = fit_end(title, usize::from(frame.width).saturating_sub(6));
            let at = (frame.x + 3, frame.y, shown.as_str());
            link(&mut self.canvas, self.look, at, number, &mut links);
        }
        let cross = cross(&mut self.canvas, self.look, frame);
        self.hits.extend([
            (screen, Does::Leave),
            (frame, Does::Nothing),
            (cross, Does::Close),
        ]);
        self.hits.extend(links);
        inside
    }

    /// Returns what is inside the frame, and where its cross is.
    fn with_cross(
        &mut self,
        screen: Rect,
        frame: Rect,
        border: &Border,
        title: (&str, Hue),
    ) -> (Rect, Rect) {
        let line = self.theme().edge(title.1);
        let inside = self.titled(frame, (border, line), title);
        let cross = cross(&mut self.canvas, self.look, frame);
        self.hits.extend([
            (screen, Does::Close),
            (frame, Does::Nothing),
            (cross, Does::Close),
        ]);
        (inside, cross)
    }

    /// Writes the address of the page that the window is about in the `rows` of `area`. A
    /// click on it opens the page.
    pub(crate) fn page_link(&mut self, area: Rect, rows: &[&str]) {
        let mut style = self
            .theme()
            .fg(Hue::Blue)
            .add_modifier(Modifier::UNDERLINED);
        if self.look.is_over(area) {
            style = style.add_modifier(Modifier::BOLD);
        }
        for (text, row) in rows.iter().zip(area.rows()) {
            self.put(row, text, style);
        }
        self.hits.push((area, Does::Page));
    }

    /// Draws the background of a row that is chosen or under the pointer.
    pub(crate) fn row_ground(&mut self, row: Rect, chosen: bool) {
        parts::row_ground(&mut self.canvas, self.look, row, chosen);
    }
}

/// What tests ask for.
#[cfg(test)]
impl Hits {
    /// The places that nothing covers, with what `what` gives for them.
    pub(crate) fn seen<T>(&self, what: impl Fn(&Does) -> Option<T>) -> Vec<(Rect, T)> {
        let covers = |does: &Does| {
            use Does::{Close, Leave, Nothing, Projects};
            matches!(does, Nothing | Close | Projects | Leave)
        };
        let places = self.places.iter().enumerate();
        let places = places.filter_map(|(at, (area, does))| {
            let mut above = self.places[at + 1..].iter();
            let is_covered =
                above.any(|(other, does)| covers(does) && other.contains(area.as_position()));
            what(does).filter(|_| !is_covered).map(|it| (*area, it))
        });
        places.collect()
    }

    /// Each button with its key, or with the default one of what it does.
    pub(crate) fn buttons(&self) -> Vec<(Rect, KeyEvent)> {
        self.seen(|does| match does {
            Does::Key(key) => Some(*key),
            Does::Action(action) => Some(crate::keys::default_of(*action)),
            _ => None,
        })
    }

    /// The button with `key`, if there is one.
    pub(crate) fn button(&self, key: impl Into<KeyEvent>) -> Option<Rect> {
        let key = key.into();
        let mut all = self.buttons().into_iter();
        all.find(|(_, it)| *it == key).map(|(area, _)| area)
    }

    pub(crate) fn numbers(&self) -> Vec<(Rect, Numbered)> {
        self.seen(|does| match does {
            Does::Number(number) => Some(number.clone()),
            _ => None,
        })
    }

    pub(crate) fn tasks(&self) -> Vec<(Rect, TaskId)> {
        self.seen(|does| match does {
            Does::Task(card) => Some(card.task),
            _ => None,
        })
    }

    /// The first place that does this, and that nothing covers.
    pub(crate) fn place(&self, wanted: &Does) -> Option<Rect> {
        let all = self.seen(|does| (does == wanted).then_some(()));
        all.first().map(|(area, ())| *area)
    }

    /// The frame and the cross of the window that is above the others.
    pub(crate) fn window(&self) -> (Rect, Rect) {
        let last = |wanted: &Does| {
            let mut from_above = self.places.iter().rev();
            from_above.find(|(_, does)| does == wanted).unwrap().0
        };
        (last(&Does::Nothing), last(&Does::Close))
    }
}
