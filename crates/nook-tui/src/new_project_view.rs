//! Drawing the dialog about the `nook.toml` of a new project.

use nook_client::text::one_line;
use nook_client::trial::{conclusion, result, runs_commands, still_runs};
use nook_protocol::init::{HOW_TO_COMMIT, NO_GATE, PRESETS, Preset};
use nook_protocol::protocol::TrialProgress;

use crate::app::App;
use crate::form_view::{WIDTH, centered};
use crate::machine::Machine;
use crate::new_project::{Choice, NewProject, Phase, Step, Trial};
use crate::parts::{Button, columns, out_of_view};
use crate::text::word_rows;
use crate::theme::{Hue, Theme};
use crate::ui::{Area, Does, Ui};

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Style;

/// How tall the dialog is at most.
const HEIGHT: u16 = 32;

/// How many rows there are at least for a text that scrolls, so that the dialog does not
/// grow with each step of a trial.
const TEXT_ROWS: usize = 8;

/// How far a row is moved to the right that belongs to the one above it.
const INDENT: usize = 2;

/// Wrapped rows of text.
struct Rows {
    room: usize,
    rows: Vec<(String, Style)>,
}

impl Rows {
    fn new(room: usize) -> Self {
        let rows = Vec::new();
        Self { room, rows }
    }

    fn say(&mut self, text: &str, style: Style) {
        self.say_at(0, text, style);
    }

    /// The same, moved `indent` columns to the right.
    fn say_at(&mut self, indent: usize, text: &str, style: Style) {
        let rows = word_rows(text, self.room.saturating_sub(indent));
        if rows.is_empty() {
            self.rows.push((String::new(), style));
        }
        let before = " ".repeat(indent);
        let rows = rows
            .into_iter()
            .map(|row| (format!("{before}{row}"), style));
        self.rows.extend(rows);
    }

    fn draw(&self, ui: &mut Ui<'_>, area: Rect, first: usize) {
        for ((text, style), row) in self.rows.iter().skip(first).zip(area.rows()) {
            ui.put(row, text, *style);
        }
    }
}

/// What the dialog says in one step.
struct Says {
    pub(super) title: &'static str,
    head: Rows,
    /// What scrolls, if the step has it.
    text: Option<Rows>,
    foot: Rows,
    buttons: Vec<Button>,
}

/// Draws the dialog in the middle of `screen`, if it is open.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) {
    let Some(open) = &mut app.new_project else {
        return;
    };
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let room = usize::from(width.saturating_sub(4));
    let says = says(open, &app.machine, ui.theme(), room);
    let len = |rows: usize| u16::try_from(rows).unwrap_or(u16::MAX);
    let kinds = u16::from(matches!(open.step, Step::File(_)));
    let text = says.text.as_ref();
    let text_rows = text.map_or(0, |text| len(text.rows.len().max(TEXT_ROWS)));
    // The borders and the buttons, and an empty row above the text and the buttons.
    let fixed = len(says.head.rows.len() + says.foot.rows.len()) + kinds + 5;
    let height = fixed.saturating_add(text_rows);
    let height = height.min(HEIGHT).min(screen.height);
    let frame = centered(screen, width, height);
    let mut ui = ui.within(frame);
    let mut inside = ui.form(screen, frame, (says.title, Hue::Blue));
    let last = inside.take_bottom(1).inset();
    let used = ui.buttons(last, &says.buttons);
    if matches!(&open.step, Step::File(choice) if !choice.sending) {
        let mut rest = last;
        rest.take_left(used + 1);
        ui.put(rest, "← → space  choose kinds", ui.theme().fg(Hue::Dim));
    }
    let head = inside.take_top(len(says.head.rows.len())).inset();
    says.head.draw(&mut ui, head, 0);
    if let Step::File(choice) = &open.step {
        draw_kinds(choice, &mut ui, inside.take_top(1).inset());
    }
    inside.take_top(1);
    inside.take_bottom(1);
    let foot = inside.take_bottom(len(says.foot.rows.len())).inset();
    says.foot.draw(&mut ui, foot, 0);
    if let Some(text) = &says.text {
        ui.fill(inside, Hue::Ground);
        let last = text.rows.len().saturating_sub(inside.height.into());
        open.first_row = if open.is_at_end {
            last
        } else {
            open.first_row.min(last)
        };
        open.is_at_end = open.first_row == last;
        text.draw(&mut ui, inside.inset(), open.first_row);
        let hint = out_of_view(open.first_row, inside.height.into(), text.rows.len());
        ui.hint(frame, &hint);
    }
}

/// The kinds of project, each with whether it is marked. A click changes that.
fn draw_kinds(choice: &Choice, ui: &mut Ui<'_>, mut rest: Rect) {
    let theme = ui.theme();
    for (at, preset) in PRESETS.iter().enumerate() {
        let is_chosen = at == choice.at;
        let mark = if choice.marked.contains(preset) {
            "[x]"
        } else {
            "[ ]"
        };
        let text = format!("{mark} {}", preset.name);
        let area = rest.take_left(columns(&text));
        rest.take_left(2);
        ui.row_ground(area, is_chosen);
        let style = if is_chosen {
            theme.bold(Hue::Yellow)
        } else {
            theme.fg(Hue::Text)
        };
        ui.put(area, &text, style);
        ui.hits.push((area, Does::Pick(at)));
    }
}

fn says(open: &NewProject, machine: &Machine, theme: Theme, room: usize) -> Says {
    let (text, dim) = (theme.fg(Hue::Text), theme.fg(Hue::Dim));
    let (mut head, mut foot) = (Rows::new(room), Rows::new(room));
    let (title, body, buttons) = match &open.step {
        Step::File(choice) => {
            head.say(&open.path, theme.bold(Hue::Text));
            head.say(&recognized(&choice.found), text);
            if let Some(copies) = choice.draft.copies() {
                foot.say(&copies, theme.fg(Hue::Yellow));
            }
            if !choice.draft.has_gate {
                foot.say(NO_GATE, theme.fg(Hue::Yellow));
            }
            if let Some(error) = &open.error {
                foot.say(error, theme.bold(Hue::Red));
            }
            let mut buttons = vec![
                Button::new(KeyCode::Enter, "enter", "create").filled(Hue::Blue),
                Button::new(KeyCode::Char('n'), "n", "no file"),
                Button::new(KeyCode::Esc, "esc", "cancel"),
            ];
            if choice.sending {
                foot.say("Adding the project…", theme.bold(Hue::Blue));
                buttons = vec![Button::new(KeyCode::Esc, "esc", "close")];
            }
            let file = file(&choice.draft.text, room, text);
            ("Create nook.toml", Some(file), buttons)
        }
        Step::Offer { said, draft } => {
            head.say(said, theme.bold(Hue::Text));
            head.say(&runs_commands(&machine.place()), text);
            let buttons = vec![
                Button::new(KeyCode::Char('y'), "y", "run them").filled(Hue::Blue),
                Button::new(KeyCode::Char('n'), "n", "not now"),
            ];
            let file = file(&draft.text, room, text);
            ("Try the gates?", Some(file), buttons)
        }
        Step::Trial(trial) => {
            head.say(&open.path, theme.bold(Hue::Text));
            let buttons = match &trial.phase {
                Phase::Running => vec![Button::new(KeyCode::Esc, "esc", "stop").filled(Hue::Red)],
                Phase::Stopping => {
                    foot.say("Stopping the trial…", theme.bold(Hue::Blue));
                    vec![Button::new(KeyCode::Esc, "esc", "close without waiting")]
                }
                Phase::Over { is_stopped, .. } => {
                    let hue = match (is_stopped, trial.has_failed()) {
                        (true, _) => Hue::Text,
                        (false, true) => Hue::Red,
                        (false, false) => Hue::Green,
                    };
                    let conclusion = conclusion(*is_stopped, trial.has_failed());
                    foot.say(&machine.commands_in(conclusion), theme.bold(hue));
                    how_to_commit(open, machine, &mut foot, theme);
                    vec![close()]
                }
                Phase::Lost(why) => {
                    foot.say(why, theme.bold(Hue::Red));
                    let how = machine.commands_in("`nook init --try` tries the gates again.");
                    foot.say(&how, text);
                    how_to_commit(open, machine, &mut foot, theme);
                    vec![close()]
                }
            };
            ("The trial", Some(steps(trial, theme, room)), buttons)
        }
        Step::Written { said, has_gate } => {
            head.say(said, theme.bold(Hue::Text));
            if *has_gate {
                let how = machine.commands_in("`nook init --try` tries its gates later.");
                head.say(&how, dim);
            } else {
                head.say(NO_GATE, theme.fg(Hue::Yellow));
            }
            how_to_commit(open, machine, &mut foot, theme);
            ("Commit nook.toml", None, vec![close()])
        }
    };
    Says {
        title,
        head,
        text: body,
        foot,
        buttons,
    }
}

fn close() -> Button {
    Button::new(KeyCode::Enter, "enter", "close").filled(Hue::Blue)
}

/// Says which kinds Nook found, and where it looked.
fn recognized(found: &[&Preset]) -> String {
    let titles: Vec<_> = found.iter().map(|preset| preset.title).collect();
    let kinds = if titles.is_empty() {
        "no known kind".to_owned()
    } else {
        titles.join(" and ")
    };
    format!("Nook recognized {kinds}, from the files in the top directory only.")
}

fn file(content: &str, room: usize, style: Style) -> Rows {
    let mut rows = Rows::new(room);
    for line in content.lines() {
        rows.say(line, style);
    }
    rows
}

/// How each step of the trial goes, and what it left running.
fn steps(trial: &Trial, theme: Theme, room: usize) -> Rows {
    let mut rows = Rows::new(room);
    if trial.steps.is_empty() && matches!(trial.phase, Phase::Running) {
        rows.say("Starting the trial…", theme.fg(Hue::Dim));
    }
    for progress in &trial.steps {
        match progress {
            TrialProgress::Waiting { step, waits_for } => {
                let waits = one_line(&format!("{step} waits for {waits_for}"));
                rows.say(&waits, theme.fg(Hue::Dim));
            }
            TrialProgress::Started { step } => {
                let runs = one_line(&format!("{step} runs"));
                rows.say(&runs, theme.bold(Hue::Blue));
            }
            TrialProgress::Ended(ended) => {
                let (result, output) = result(ended);
                let hue = if ended.failure.is_some() {
                    Hue::Red
                } else {
                    Hue::Green
                };
                rows.say(&result, theme.bold(hue));
                for line in output.lines() {
                    rows.say_at(INDENT, line, theme.fg(Hue::Text));
                }
            }
            TrialProgress::Over { .. } => {}
        }
    }
    if let Phase::Over { left, .. } = &trial.phase {
        for process in left {
            rows.say(&still_runs(process), theme.fg(Hue::Yellow));
        }
    }
    rows
}

/// Nook does not commit the file, because a person has to review it.
fn how_to_commit(open: &NewProject, machine: &Machine, rows: &mut Rows, theme: Theme) {
    let text = theme.fg(Hue::Text);
    if !rows.rows.is_empty() {
        rows.say("", text);
    }
    rows.say(
        "Review nook.toml, then commit it to the default branch. Nook reads it only from there.",
        text,
    );
    rows.say(&machine.in_folder(&open.shown_folder), text);
    rows.say_at(INDENT, HOW_TO_COMMIT, theme.bold(Hue::Text));
}
