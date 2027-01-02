//! What a person needs to decide about a task that waits for them, and nothing else, see
//! `docs/terminal-ui/review.md`. The other window has all details of the task.

use nook_client::ui_settings::{KeyAction, Keys, Window};
use nook_protocol::board::Group;
use nook_protocol::reason::StandsOut;
use nook_protocol::task::Task;
use nook_words::say;

use crate::action::Action;
use crate::app::{App, Bottom, Layout};
use crate::card::standing;
use crate::details::{Details, Pane, Tone};
use crate::dialog::{Title, draw_evidence, frame_in, place_of, top_line};
use crate::keys::{Press, label, moving};
use crate::parts::{Button, columns, scrolled};
use crate::project_group::Card;
use crate::seen::Looked;
use crate::select::Selection;
use crate::text::{sentence, wrap_between_words};
use crate::theme::Hue;
use crate::then::{By, Then};
use crate::ui::{Area as _, Does, Ui};

use ratatui::layout::Rect;

const LIST_WIDTH: u16 = 26;

/// More of the sentence that says why is in all details.
const SENTENCE_ROWS: usize = 3;

const ROWS_OF_EVIDENCE: u16 = 10;

/// From these rows on, the parts have empty rows between them.
const ROWS_WITH_SPACE: u16 = 16;

impl App {
    /// Whether the open details are of a task that waits for the person, for a reason they can see.
    pub(crate) fn has_review(&self) -> bool {
        let Some(details) = &self.details else {
            return false;
        };
        let overview = self.spaces.shown().live.task(details.task);
        let waits = overview.and_then(Task::group) == Some(Group::NeedsYou);
        waits && (details.reading.results.is_none() || details.reasons().next().is_some())
    }

    /// Whether the open details are shown as what the decision needs.
    pub(crate) fn reviews(&self) -> bool {
        let is_at_reason = |details: &Details| {
            details.reading.results.is_none() || details.chosen_reason().is_some()
        };
        !self.shows_all && self.has_review() && self.details.as_ref().is_some_and(is_at_reason)
    }

    fn switch_details(&mut self) {
        if !self.has_review() {
            let says = say!("Only a task that waits for you has a review.");
            self.bottom = Bottom::Wrong(says.to_owned());
            return;
        }
        self.shows_all = self.reviews();
        if let Some(details) = self.details.as_mut().filter(|_| !self.shows_all) {
            details.choose_reason(details.chosen_reason().unwrap_or(0));
            details.pane = Pane::List;
        }
    }

    /// Returns whether that was for the review.
    pub(crate) fn review_does(&mut self, action: KeyAction) -> bool {
        if action == KeyAction::AllDetails {
            self.switch_details();
            return true;
        }
        if !self.reviews() {
            return false;
        }
        if action == KeyAction::Open {
            self.go_on_from_review();
            return true;
        }
        let Some(details) = { self.details.as_mut() }.filter(|it| it.pane == Pane::List) else {
            return false;
        };
        let at = details.chosen_reason().unwrap_or(0);
        details.choose_reason(match action {
            KeyAction::Down => at + 1,
            KeyAction::Up => at.saturating_sub(1),
            KeyAction::First => 0,
            KeyAction::Last => usize::MAX,
            _ => return false,
        });
        true
    }

    fn go_on_from_review(&mut self) {
        let keys = self.keys();
        let space = self.spaces.shown();
        let Some(details) = &mut self.details else {
            return;
        };
        let Some(overview) = space.live.task(details.task) else {
            return;
        };
        let looked = space.looked(details.task);
        match stands_out(details, overview, &looked) {
            StandsOut::Reject { .. } => self.perform(KeyAction::Reject),
            StandsOut::Next { thing } => details.choose_reason(thing),
            StandsOut::GoOn => {
                let first = Then::of(details, overview, &looked, false, &keys)
                    .and_then(|then| then.first().map(|(button, _)| button.press()));
                match first {
                    Some(press) => self.press(press),
                    None => details.pane = Pane::Text,
                }
            }
        }
    }
}

fn stands_out(details: &Details, overview: &Task, looked: &Looked) -> StandsOut {
    let can_reject = Action::Reject.is_possible(overview);
    let (seen, current) = (details.seen(looked), details.chosen_reason());
    StandsOut::of(overview.new_notes(), can_reject, &seen, current)
}

/// Returns the last row in the frame, with an empty one above it for a message. Draws nothing if
/// there is no room or no details are open.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<Rect> {
    let board = app.board();
    let project = app.names(app.spaces.shown());
    let has_page = app.page().is_some();
    let now = app.clock;
    let space = app.spaces.shown();
    let keys = &app.settings.keys().on(Window::Details);
    let details = app.details.as_mut()?;
    let overview = space.live.task(details.task)?;
    let looked = &space.looked(details.task);
    let frame = frame_in(screen, app.layout, &space.link)?;
    let (mark, hue) = standing(overview);
    let card = Card {
        space: space.number,
        task: overview.id,
    };
    let waiting = board.column(Group::NeedsYou);
    let title = Title {
        overview,
        project,
        place: place_of(card, mark, waiting, ui.look.motion),
        run: None,
        hue,
    };
    let mut body = ui.window(screen, frame, ("", hue));
    top_line(ui, frame, &title, now);
    let last = body.row(body.height - 1);
    let space_between = u16::from(screen.height >= ROWS_WITH_SPACE);
    body.take_bottom(2);
    body.take_top(space_between);

    let parts = &mut ui.within(body);
    let is_wide = app.layout == Layout::Columns;
    if is_wide {
        let list = body.take_left(LIST_WIDTH.min(body.width / 3));
        draw_reasons(parts, list, details, looked);
        body.take_left(1);
    }
    let evidence = (body, space_between);
    draw_reason(parts, evidence, details, is_wide, app.selection.as_mut());

    // A field is in the last row.
    if !matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_)) {
        if details.chosen_line().is_some() {
            last_row_of_lines(ui, last, details, overview, keys);
        } else {
            let then = Then::of(details, overview, looked, has_page, keys);
            let out = stands_out(details, overview, looked);
            last_row(ui, last, (then.as_ref(), out), details.seen(looked), keys);
        }
    }
    Some(last)
}

fn heading(details: &Details) -> (&'static str, String) {
    let total = details.reasons().count();
    let at = details.chosen_reason().map_or(0, |at| at + 1);
    let place = say!("{at} of {total}", at, total);
    (crate::details::look_at_heading(), place)
}

fn draw_reasons(ui: &mut Ui<'_>, area: Rect, details: &mut Details, looked: &Looked) {
    let theme = ui.theme();
    ui.hits.push((area, Does::Pane(Pane::List)));
    let mut area = area.inset();
    let (name, place) = heading(details);
    let mut row = area.take_top(1);
    ui.put_next(&mut row, name, theme.bold(Tone::Waits.hue()));
    row.take_left(2);
    ui.put(row, &place, theme.fg(Hue::Dim));
    area.take_top(1);
    let mut rows = Vec::new();
    let mut kept = None;
    for (at, item) in details.reasons() {
        let first = rows.len();
        rows.push((at, item, None));
        let about = item.fit_about(usize::from(area.width).saturating_sub(2));
        rows.extend(about.map(|about| (at, item, Some(about))));
        if Some(at) == details.at() {
            kept = Some(first..=rows.len() - 1);
        }
    }
    let first = scrolled(details.scroll, kept.clone(), area.height.into(), rows.len());
    for ((at, (of, item, about)), row) in rows.iter().enumerate().skip(first).zip(area.rows()) {
        let is_chosen = { kept.as_ref() }.is_some_and(|kept| kept.contains(&at));
        ui.hits.push((row, Does::Item(*of)));
        let mut line = row;
        let mark = line.take_left(2);
        let Some(about) = about else {
            let (mark_of, hue) = match () {
                () if is_chosen => ("▌", Hue::Yellow),
                () if item.was_looked_at(looked) => ("○", Hue::Dim),
                () => ("●", Hue::Yellow),
            };
            ui.put(mark, mark_of, theme.fg(hue));
            let style = if is_chosen {
                theme.bold(Hue::Yellow)
            } else {
                theme.bold(Hue::Text)
            };
            ui.put(line, &item.text, style);
            continue;
        };
        ui.put(line, about, theme.fg(Hue::Dim));
    }
    details.scroll = first;
}

/// What it is, why, and what shows it.
fn draw_reason(
    ui: &mut Ui<'_>,
    (mut area, space_between): (Rect, u16),
    details: &mut Details,
    is_wide: bool,
    selection: Option<&mut Selection>,
) {
    let theme = ui.theme();
    ui.hits.push((area, Does::Pane(Pane::Text)));
    let inner = area.inset();
    let (_, place) = heading(details);
    let has_the_keys = details.pane == Pane::Text;
    let Some(item) = details.current() else {
        let says = details.reading.failure.as_ref().map_or_else(
            || say!("Reading the results…").to_owned(),
            |failure| say!("Could not read the results: {why}", why = failure),
        );
        ui.put_lines(inner, &says, theme.fg(Hue::Dim));
        return;
    };
    let mut row = area.take_top(1).inset();
    if !is_wide {
        ui.put_last(&mut row, &place, theme.fg(Hue::Dim));
        row.take_right(2);
    }
    let style = theme.marked(Hue::Yellow, has_the_keys);
    let has_lines = item.lines().nth(1).is_some();
    for (at, why) in item.whys.iter().enumerate() {
        if at > 0 {
            // The evidence has its rows however many reasons there are.
            if area.height < ROWS_OF_EVIDENCE {
                break;
            }
            row = area.take_top(1).inset();
        }
        ui.put_next(&mut row, &why.title, style);
        if let Some(line) = why.line.filter(|_| has_lines) {
            row.take_left(1);
            let number = format!(":{}", line.1);
            let at = ui.put_next(&mut row, &number, theme.fg(Hue::Blue));
            ui.hits.push((at, Does::Line(line)));
        }
        if item.about.as_deref() == Some(&why.says) || item.shows_only(&why.says) {
            continue;
        }
        for says in wrap_between_words(&sentence(&why.says), inner.width.into(), SENTENCE_ROWS) {
            let row = area.take_top(1).inset();
            ui.put(row, &says, theme.fg(Hue::Text));
        }
    }
    let counts = details.counts().unwrap_or_default();
    let room = usize::from(inner.width).saturating_sub(usize::from(columns(&counts)) + 2);
    if let Some(about) = item.fit_about(room) {
        let mut row = area.take_top(1).inset();
        ui.put_next(&mut row, &about, theme.bold(Hue::Text));
        row.take_left(2);
        ui.put(row, &counts, theme.fg(Hue::Dim));
    }
    area.take_top(space_between);
    let named = { details.named_elsewhere() }.filter(|_| area.height > 8);
    let named = named.map_or_else(Vec::new, |named| match named.len() {
        0 => vec![(
            say!("Neither what was asked nor what the agent said names this file."),
            String::new(),
        )],
        _ => named,
    });
    let mut below = area.take_bottom(u16::try_from(named.len()).unwrap_or(0));
    let hint = draw_evidence(ui, area, details, selection);
    if !hint.is_empty() {
        let mut row = area.row(area.height.saturating_sub(1)).inset();
        let hint = format!(" {hint} ");
        let at = ui.put_last(&mut row, &hint, theme.fg(Hue::Dim));
        ui.fill(at, Hue::Panel);
    }
    for (whose, says) in named {
        let mut row = below.take_top(1).inset();
        ui.put_next(&mut row, whose, theme.fg(Hue::Dim));
        row.take_left(2);
        ui.put(row, &says, theme.fg(Hue::Text));
    }
}

/// The ways to go on are at the right, and the one that stands out is the last of them.
fn last_row(
    ui: &mut Ui<'_>,
    row: Rect,
    (then, out): (Option<&Then<'_>>, StandsOut),
    seen: Vec<bool>,
    keys: &Keys,
) {
    let mut row = row.inset();
    let all = Button::of(keys, KeyAction::AllDetails, say!("All details"));
    let back = Button::of(keys, KeyAction::Back, say!("Close"));
    let used = ui.buttons(row, &[all, back]);
    row.take_left(used);
    let mut ways = then.map_or_else(Vec::new, Then::ways);
    let enter = |name: String, hue| {
        let key = label(keys, KeyAction::Open);
        Button::new(Press::Do(KeyAction::Open), key, name).filled(hue)
    };
    let main = match out {
        StandsOut::Reject { notes } => {
            ways.retain(|(by, _)| *by != By::Act(Action::Reject));
            let name = say!(
                one "Reject with {count} note",
                many "Reject with {count} notes",
                count = notes
            );
            Some(enter(name, Action::Reject.hue()))
        }
        StandsOut::Next { .. } => {
            let left = seen.iter().filter(|seen| !**seen).count();
            Some(enter(say!("Next, {count} left", count = left), Hue::Yellow))
        }
        StandsOut::GoOn => then.and_then(Then::first).map(|(button, hue)| {
            ways.retain(|(_, other)| other.press() != button.press());
            button.filled(hue)
        }),
    };
    let mut right: Vec<Button> = Vec::new();
    for button in main.into_iter().chain(ways.into_iter().map(|(_, it)| it)) {
        if row.width < button.width() {
            break;
        }
        row.take_right(button.width() + 1);
        right.insert(0, button);
    }
    let width = right.iter().map(|it| it.width() + 1).sum::<u16>();
    let place = Rect {
        x: row.right() + 1,
        width,
        ..row
    };
    ui.buttons(place, &right);
}

/// While a line is chosen for a note.
fn last_row_of_lines(ui: &mut Ui<'_>, row: Rect, details: &Details, overview: &Task, keys: &Keys) {
    ui.foot(
        row,
        &line_buttons(details, overview, keys),
        &moves_of_lines(keys),
    );
}

pub(crate) fn line_buttons(details: &Details, overview: &Task, keys: &Keys) -> Vec<Button> {
    let note = details.chosen_line_note(overview);
    let name = match note {
        Some(_) => say!("Change the note"),
        None => say!("Write a note"),
    };
    let write = Button::new(
        Press::Do(KeyAction::Open),
        label(keys, KeyAction::Open),
        name,
    );
    let settle = Button::of(
        keys,
        KeyAction::SettleNote,
        say!("Settled", as "a button at a note on a line"),
    );
    let back = Button::of(keys, KeyAction::Back, say!("Back"));
    let mut all = vec![write.filled(Hue::Yellow)];
    all.extend(note.map(|_| settle));
    all.push(back);
    all
}

pub(crate) fn moves_of_lines(keys: &Keys) -> String {
    moving(keys, [KeyAction::Down, KeyAction::Up], say!("Line"))
}

#[cfg(test)]
mod tests;
