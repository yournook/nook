//! The conversations with leads that are over: their rows among the closed tasks, and the window
//! in which one is read.
//!
//! Nook has only what the program of the lead printed. It goes through a terminal of its own here,
//! and what is shown is the text of that, so nothing that the program printed reaches the terminal
//! of the user.

use std::ops::RangeInclusive;
use std::time::{Duration, Instant, SystemTime};

use nook_client::clock::Now;
use nook_client::text::one_line;
use nook_core::protocol::{LeadKey, LeadStatus, Response};
use nook_core::ui_settings::{KeyAction, Window};
use ratatui::layout::Rect;
use vt100::Parser;
use vt100::capture::{
    BasicFormattedCaptureRange, BasicFormattedCaptureState, basic_formatted_to_plain,
};

use crate::app::{App, Bottom};
use crate::asker::{Ask, Got, Then, Want};
use crate::card::age;
use crate::closed::Chosen;
use crate::dialog::{frame_in, pager_rows};
use crate::doc::{Doc, Kind, LineKind, Pager};
use crate::keys::{label, moving};
use crate::lead_notes::prints;
use crate::machine::Machine;
use crate::parts::Button;
use crate::space::Spaces;
use crate::talk_to::entry_of;
use crate::terminal::catching;
use crate::text::{fit, fold};
use crate::theme::Hue;
use crate::ui::{Area, Ui};

/// The terminal that the output goes through. Nobody has recorded how large the one of the lead
/// was. In a wider one, no row is broken that was not. If the output does not
/// [tell](height) the height, in a higher one a program that goes up to draw something again finds
/// the row.
const ROWS: u16 = 100;
const COLUMNS: u16 = 300;

/// The rows that a program can name if it knows the height. A smaller number is only near the top,
/// and a larger one asks for the end of any screen.
const NAMED_ROWS: RangeInclusive<u16> = 10..=300;

/// How many rows are kept above that. A row takes about 10 KB until the text is there.
const SCROLLBACK: usize = 10_000;

/// How much of the end of a recording is read, 16 MiB. That is far more than the rows that are kept.
const MOST_BYTES: usize = 1 << 24;

/// How long that may take. Some sequences take a terminal very long.
pub(crate) const READ_LIMIT: Duration = Duration::from_secs(10);

/// How much the terminal takes before the time is looked at.
const PIECE: usize = 4096;

/// What takes text away that the terminal of the lead had shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Loses {
    /// The use of the whole screen begins or ends. All that was on that one is gone.
    WholeScreen,
    /// The program was started again, whatever the one before it did to the terminal.
    Program,
    /// Everything on the screen is erased. Some of it can have been above the screen of the lead,
    /// where it stayed.
    Screen,
}

const LOSES: [(&[u8], Loses); 6] = [
    (b"\x1b[?1049l", Loses::WholeScreen),
    (b"\x1b[?47l", Loses::WholeScreen),
    (b"\x1b[?1049h", Loses::WholeScreen),
    (b"\x1b[?47h", Loses::WholeScreen),
    (b"\x1b[2J", Loses::Screen),
    (b"\n[nook: the lead starts again]\n", Loses::Program),
];

/// What was on the screen in a conversation, as text.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Screened {
    text: String,
    /// Whether it was too long, so that its beginning is not there.
    is_cut: bool,
}

impl Screened {
    /// What is on the screen after a program has printed `log`, with what was scrolled out of it,
    /// or why nobody can tell.
    pub(crate) fn read(log: &[u8], limit: Duration) -> Result<Self, &'static str> {
        // The program can have printed something that the terminal here does not get over.
        let read = catching(|| Self::replayed(log, Instant::now() + limit));
        read.ok_or("Nook cannot make sense of what is recorded")?
            .ok_or("it takes too long to make a text of what is recorded")
    }

    /// The same, or `None` if it is not done by the `end`.
    fn replayed(log: &[u8], end: Instant) -> Option<Self> {
        let is_late = || Instant::now() >= end;
        let (begin, mut rest) = log.split_at(log.len().saturating_sub(MOST_BYTES));
        // One row more tells whether any was lost.
        let mut parser = Parser::new(
            height(rest).try_into().unwrap(),
            COLUMNS.try_into().unwrap(),
            SCROLLBACK + 1,
        );
        loop {
            let next = next_loss(rest);
            let (text, _) = rest.split_at(next.map_or(rest.len(), |(at, ..)| at));
            for piece in text.chunks(PIECE) {
                if is_late() {
                    return None;
                }
                parser.process(piece);
            }
            let Some((at, bytes, loses)) = next else {
                break;
            };
            if is_late() {
                return None;
            }
            match loses {
                Loses::Program => {
                    keep_whole_screen(&mut parser);
                    go_below(&mut parser);
                    parser.process(bytes);
                }
                Loses::Screen => {
                    keep_rows(&mut parser);
                    parser.process(bytes);
                }
                Loses::WholeScreen => {
                    keep_whole_screen(&mut parser);
                    // It has been left, and leaving it again would go back to where the cursor was.
                    if bytes.ends_with(b"h") {
                        parser.process(bytes);
                    }
                }
            }
            rest = &rest[at + bytes.len()..];
        }
        keep_whole_screen(&mut parser);
        let screen = parser.screen();
        let mut all = String::new();
        let range = BasicFormattedCaptureRange::Full(&mut BasicFormattedCaptureState::default());
        { screen.write_contents_formatted_basic(&mut all, range) }
            .expect("a text takes everything");
        let plain: String = basic_formatted_to_plain(&all).collect();
        let is_cut = !begin.is_empty() || screen.scrollback_len() > SCROLLBACK;
        // The first line has lost its beginning, or is the row more. It can be all that there is.
        let has_more = plain.trim_end().contains('\n');
        let lines = plain.lines().skip(usize::from(is_cut && has_more));
        let lines: Vec<_> = lines.map(str::trim_end).collect();
        Some(Self {
            text: lines.join("\n").trim_matches('\n').to_owned(),
            is_cut,
        })
    }
}

/// How many rows the terminal had, as far as `log` tells: the last row that the program went to by
/// its number, or that it let scroll.
fn height(log: &[u8]) -> u16 {
    let sequences = log.split(|&byte| byte == 0x1b).skip(1);
    let rows = sequences.filter_map(|sequence| {
        let sequence = sequence.strip_prefix(b"[")?;
        let is_number = |byte: &u8| byte.is_ascii_digit() || *byte == b';';
        let end = sequence.iter().position(|byte| !is_number(byte))?;
        let mut numbers = str::from_utf8(&sequence[..end]).ok()?.split(';');
        let row = match sequence[end] {
            b'H' | b'f' | b'd' => numbers.next(),
            b'r' => numbers.nth(1),
            _ => None,
        };
        row?.parse().ok().filter(|row| NAMED_ROWS.contains(row))
    });
    rows.max().unwrap_or(ROWS)
}

/// The first place in `log` that [loses](Loses) something.
fn next_loss(log: &[u8]) -> Option<(usize, &'static [u8], Loses)> {
    let mut places = log.iter().enumerate();
    places.find_map(|(at, byte)| {
        if !matches!(byte, 0x1b | b'\n') {
            return None;
        }
        let mut all = LOSES.iter();
        let (bytes, loses) = all.find(|(bytes, _)| log[at..].starts_with(bytes))?;
        Some((at, *bytes, *loses))
    })
}

/// If a program has the whole screen, leaves that, and what was on it stays as text.
fn keep_whole_screen(parser: &mut Parser) {
    let screen = parser.screen();
    if screen.alternate_screen() {
        let last = screen.contents().replace('\n', "\r\n");
        parser.process(b"\x1b[?1049l");
        go_below(parser);
        parser.process(last.as_bytes());
        parser.process(b"\r\n");
    }
}

/// How many rows of the screen are in use.
fn used(parser: &Parser) -> usize {
    let mut rows: Vec<_> = parser.screen().rows(0, COLUMNS).collect();
    while rows.pop_if(|row| row.trim().is_empty()).is_some() {}
    rows.len()
}

/// Goes to an empty row below all that is on the screen, with nothing set anymore.
fn go_below(parser: &mut Parser) {
    let last = used(parser).max(1);
    parser.process(format!("\x1b[r\x1b[m\x1b[{last};1H\r\n").as_bytes());
}

/// Moves what is on the screen above it, where nothing erases it. The cursor stays.
fn keep_rows(parser: &mut Parser) {
    if parser.screen().alternate_screen() {
        return;
    }
    let (row, column) = parser.screen().cursor_position();
    let mut moves = b"\x1b[9999;1H".to_vec();
    moves.extend(b"\n".repeat(used(parser)));
    parser.process(&moves);
    parser.process(format!("\x1b[{};{}H", row + 1, column + 1).as_bytes());
}

/// A conversation that is over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeptTalk {
    pub(crate) of: LeadKey,
    /// What a person reads for the project or the group.
    label: String,
    pub(crate) number: u32,
    /// `None` if nobody can tell.
    pub(crate) ended_at: Option<SystemTime>,
}

impl KeptTalk {
    pub(crate) fn is(&self) -> Chosen {
        Chosen::Talk(self.of.clone(), self.number)
    }

    pub(crate) fn name(&self) -> String {
        format!("conversation {} · lead of {}", self.number, self.label)
    }
}

/// The conversations that are over, of all projects and groups.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Talks {
    pub(crate) is_known: bool,
    pub(crate) all: Vec<KeptTalk>,
    /// Why some are missing: those with this lead, or all.
    problems: Vec<(Option<LeadKey>, String)>,
}

impl Talks {
    fn of(leads: Vec<LeadStatus>) -> Self {
        let mut talks = Self {
            is_known: true,
            ..Self::default()
        };
        for LeadStatus {
            of,
            label,
            cleared,
            ends,
            error,
            ..
        } in leads
        {
            let label = one_line(&label);
            if let Some(error) = error {
                let why =
                    format!("The conversations with the lead of {label} are missing: {error}");
                talks.problems.push((Some(of.clone()), one_line(&why)));
            }
            // The last one first.
            talks.all.extend(cleared.into_iter().rev().map(|number| {
                let end = ends.iter().find(|end| end.conversation == number);
                KeptTalk {
                    of: of.clone(),
                    label: label.clone(),
                    number,
                    ended_at: end.map(|end| end.ended_at),
                }
            }));
        }
        talks
    }

    fn failed(why: &str) -> Self {
        let why = one_line(&format!("The conversations with leads are missing: {why}"));
        Self {
            is_known: true,
            all: Vec::new(),
            problems: vec![(None, why)],
        }
    }

    /// What the heading of the list says of them, if it shows `count`.
    pub(crate) fn count(&self, count: usize) -> String {
        match count {
            _ if !self.is_known => " · reading the conversations…".to_owned(),
            0 => String::new(),
            1 => " · 1 conversation".to_owned(),
            count => format!(" · {count} conversations"),
        }
    }

    /// Why the board that `spaces` shows has not all of its conversations in the list.
    pub(crate) fn problem(&self, spaces: &Spaces) -> Option<String> {
        let is_here = |of: &Option<LeadKey>| of.as_ref().is_none_or(|of| spaces.shows_lead(of));
        let mut here = self.problems.iter().filter(|(of, _)| is_here(of));
        let (_, first) = here.next()?;
        Some(match here.count() {
            0 => first.clone(),
            more => format!("(+{more} more) {first}"),
        })
    }
}

impl Spaces {
    /// Whether the lead `of` a project or a group belongs to the board that is shown: that of its
    /// project, or the one of the group and those of its projects.
    pub(crate) fn shows_lead(&self, of: &LeadKey) -> bool {
        let entry = entry_of(of);
        self.shown_entry() == entry || self.shown_group_has(&entry)
    }
}

/// The window in which a conversation is read.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct KeptView {
    /// Tells its answer from that for another one.
    number: u64,
    talk: KeptTalk,
    /// `None` until the daemon has answered.
    pager: Option<Pager>,
    /// Whether that says why the conversation cannot be read.
    has_failed: bool,
    is_cut: bool,
    /// What was looked for last, folded.
    pub(crate) search: Option<String>,
}

impl KeptView {
    fn new(number: u64, talk: KeptTalk) -> Self {
        Self {
            number,
            talk,
            pager: None,
            has_failed: false,
            is_cut: false,
            search: None,
        }
    }

    fn take(&mut self, got: Result<Screened, String>, machine: &Machine) {
        let written = |kind, text: String| Doc::written(&[(kind, text)]);
        let doc = match got {
            Ok(Screened { text, is_cut }) => {
                self.is_cut = is_cut;
                if text.is_empty() {
                    written(
                        LineKind::Quiet,
                        "There was nothing on its screen.".to_owned(),
                    )
                } else {
                    let mut doc = Doc::new(Kind::Plain);
                    if is_cut {
                        let all = prints(&self.talk.of, self.talk.number);
                        let all = machine.commands_in(&all);
                        doc.push(format!("[Nook left out the beginning. {all}]\n\n").as_bytes());
                    }
                    doc.push(text.as_bytes());
                    doc
                }
            }
            Err(why) => {
                self.has_failed = true;
                let why = one_line(&why);
                let why = format!("The conversation cannot be read: {why}.");
                written(LineKind::Failure, why)
            }
        };
        self.pager = Some(Pager::new(doc, false));
    }
}

impl App {
    /// The conversation that is read, if one is.
    pub(crate) fn kept(&self) -> Option<&KeptView> {
        self.closed.as_ref()?.reads.as_deref()
    }

    pub(crate) fn kept_mut(&mut self) -> Option<&mut KeptView> {
        self.closed.as_mut()?.reads.as_deref_mut()
    }

    /// Opens the conversation that is chosen in the list.
    pub(crate) fn open_kept(&mut self) {
        if let Some(talk) = self.chosen_talk().cloned() {
            self.read_kept(talk);
        }
    }

    fn read_kept(&mut self, talk: KeptTalk) {
        let number = self.next_number();
        self.asks.push(Ask {
            want: Want::LeadLog(talk.of.clone(), talk.number),
            then: Then::Kept { number },
        });
        if let Some(closed) = &mut self.closed {
            closed.reads = Some(Box::new(KeptView::new(number, talk)));
        }
    }

    /// Goes back to the list. Returns whether a conversation was open.
    pub(crate) fn leave_kept(&mut self) -> bool {
        let closed = self.closed.as_mut();
        closed.is_some_and(|closed| closed.reads.take().is_some())
    }

    /// A click on a conversation in the list.
    pub(crate) fn click_kept(&mut self, on: Chosen) {
        if self.chosen_talk().is_some_and(|talk| talk.is() == on) {
            self.open_kept();
        } else {
            self.select_closed(on);
        }
    }

    /// Takes in what was asked for with this `number`, unless that is not open anymore.
    pub(crate) fn kept_answered(&mut self, number: u64, got: Result<Got, String>) {
        let machine = self.machine.clone();
        if let Some(view) = self.kept_mut().filter(|view| view.number == number) {
            let got = match got {
                Ok(Got::LeadLog(Ok(screened))) => Ok(screened),
                Ok(Got::LeadLog(Err(why))) => {
                    let all = machine.commands_in(&prints(&view.talk.of, view.talk.number));
                    Err(format!("{why}. {}", all.trim_end_matches('.')))
                }
                Ok(other) => Err(other.unexpected()),
                Err(why) => Err(why),
            };
            view.take(got, &machine);
        } else if let Some(closed) = self.closed.as_mut().filter(|it| it.number == number) {
            closed.talks = match got {
                Ok(Got::Response(Response::Leads { leads })) => Talks::of(leads),
                Ok(other) => Talks::failed(&other.unexpected()),
                Err(why) => Talks::failed(&why),
            };
            // Whoever has done nothing yet wants the first row, which can be a new one.
            if closed.is_untouched {
                closed.selected = None;
            }
            self.keep_a_closed_selection();
        }
    }

    pub(crate) fn scroll_kept(&mut self, rows: isize) {
        if let Some(pager) = self.kept_mut().and_then(|view| view.pager.as_mut()) {
            pager.scroll(rows);
        }
    }

    /// Finds `text` in the conversation, or finds again what was looked for last.
    pub(crate) fn find_in_kept(&mut self, text: Option<&str>, forward: bool) {
        let Some(view) = self.kept_mut() else {
            return;
        };
        if let Some(text) = text {
            view.search = Some(fold(text));
            if let Some(pager) = &mut view.pager {
                pager.forget_found();
            }
        }
        let (Some(needle), Some(pager)) = (&view.search, &mut view.pager) else {
            return;
        };
        if !pager.find(needle, forward) {
            self.bottom = Bottom::Wrong("This conversation does not have it.".to_owned());
        }
    }

    /// Whether there is something to find while a conversation is read, if `action` is about that.
    pub(crate) fn works_in_kept(view: &KeptView, action: KeyAction) -> bool {
        match action {
            KeyAction::Find => view.pager.is_some(),
            KeyAction::NextMatch | KeyAction::PreviousMatch => view.search.is_some(),
            _ => true,
        }
    }

    /// Does `action` while a conversation is read. Returns whether it is one of that window.
    pub(crate) fn kept_does(&mut self, action: KeyAction) -> bool {
        let Some(view) = self.kept_mut() else {
            return false;
        };
        match (action, &mut view.pager) {
            (KeyAction::Back, _) => {
                self.leave_kept();
            }
            (KeyAction::Open, _) if view.has_failed => {
                let talk = view.talk.clone();
                self.read_kept(talk);
            }
            (KeyAction::Down, Some(pager)) => pager.scroll(1),
            (KeyAction::Up, Some(pager)) => pager.scroll(-1),
            (KeyAction::First, Some(pager)) => pager.go_to_start(),
            (KeyAction::Last, Some(pager)) => pager.go_to_end(),
            (KeyAction::HalfDown, Some(pager)) => pager.half_page(true),
            (KeyAction::HalfUp, Some(pager)) => pager.half_page(false),
            (
                KeyAction::Help | KeyAction::Find | KeyAction::NextMatch | KeyAction::PreviousMatch,
                _,
            ) => return false,
            // Nothing else is for what is behind it, also while there is no text that could move.
            _ => {}
        }
        true
    }
}

/// Draws the conversation that is read over the faded `screen`. Returns the last row in the frame,
/// as the list does.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<Rect> {
    let frame = frame_in(screen, app.layout, &app.spaces.shown().link)?;
    let now = app.clock;
    let has_field = matches!(app.bottom, Bottom::Find(_));
    let keys = app.settings.keys().on(Window::Closed);
    let view = app.kept_mut()?;
    let theme = ui.theme();
    // The mark, the line of the frame, the help, and the cross keep their places.
    let title = format!("◆  {}", view.talk.name());
    let title = fit(&title, usize::from(frame.width).saturating_sub(16));
    let mut body = ui.window(screen, frame, (&title, Hue::Mauve));
    let last = body.row(body.height.saturating_sub(1));
    body.take_bottom(ui.last_rows());
    let note = body.take_top(2).row(0).inset();
    let again = label(&keys, KeyAction::Open);
    let (said, hue) = match (&view.pager, view.talk.ended_at) {
        (None, _) => ("reading it…".to_owned(), Hue::Dim),
        // Also without the row of keys, which has a button for it.
        _ if view.has_failed && !again.is_empty() => (format!("{again} tries again."), Hue::Yellow),
        _ if view.is_cut => ("Its beginning is left out.".to_owned(), Hue::Yellow),
        (_, Some(ended_at)) => (format!("over for {}", age(ended_at, now)), Hue::Dim),
        (_, None) => ("over".to_owned(), Hue::Dim),
    };
    ui.put(note, &said, theme.fg(hue));
    let search = view.search.as_deref();
    if let Some(pager) = &mut view.pager {
        let more = pager_rows(ui, body, pager, (search, None));
        ui.hint(frame, &more);
    }
    if !has_field {
        let mut all = vec![Button::of(&keys, KeyAction::Back, "back")];
        if view.has_failed {
            all.push(Button::of(&keys, KeyAction::Open, "try again"));
        } else if view.pager.is_some() {
            all.push(Button::of(&keys, KeyAction::Find, "find"));
        }
        if search.is_some() {
            all.push(Button::of(&keys, KeyAction::NextMatch, "next match"));
        }
        let steps = [KeyAction::Down, KeyAction::Up];
        ui.hints(last, &all, &moving(&keys, steps, "scroll"));
    }
    Some(last)
}

/// Draws the row of `talk` in the list of the closed tasks.
pub(crate) fn row(ui: &mut Ui<'_>, row: Rect, talk: &KeptTalk, is_chosen: bool, now: Now<'_>) {
    let theme = ui.theme();
    ui.row_ground(row, is_chosen);
    let mut right = row;
    let mut left = right.take_left(row.width / 2);
    left.take_left(1);
    let hue = theme.fg(Hue::Mauve);
    if is_chosen {
        ui.put(left, "▌", hue);
    }
    left.take_left(1);
    ui.put_next(&mut left, "◆", hue);
    left.take_left(1);
    let name = if is_chosen {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Text)
    };
    ui.put(left, &talk.name(), name);
    let mut right = right.inset();
    let dim = theme.fg(Hue::Dim);
    let age = talk.ended_at.map(|ended_at| age(ended_at, now.at));
    ui.put_last(&mut right, &age.unwrap_or_default(), dim);
    right.take_right(1);
    ui.put(right, "over", dim);
}

#[cfg(test)]
pub(crate) mod tests;
