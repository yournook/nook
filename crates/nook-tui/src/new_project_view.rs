use nook_protocol::init::{HOW_TO_COMMIT, NO_GATE, PRESETS, Preset};
use nook_words::say;

use crate::app::App;
use crate::form_view::{WIDTH, centered};
use crate::machine::Machine;
use crate::new_project::{Choice, NewProject, Step};
use crate::parts::{Button, columns, out_of_view};
use crate::text::word_rows;
use crate::theme::{Hue, Theme};
use crate::ui::{Area, Does, Ui};

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Style;

/// How tall the dialog is at most.
const HEIGHT: u16 = 32;

/// For a row that belongs to the one above it.
const INDENT: usize = 2;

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

struct Says {
    pub(super) title: &'static str,
    head: Rows,
    text: Option<Rows>,
    foot: Rows,
    buttons: Vec<Button>,
}

pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) {
    let Some(open) = &mut app.new_project else {
        return;
    };
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let room = usize::from(width.saturating_sub(4));
    let says = says(open, &app.machines[open.machine].machine, ui.theme(), room);
    let len = |rows: usize| u16::try_from(rows).unwrap_or(u16::MAX);
    let kinds = u16::from(matches!(open.step, Step::File(_)));
    let text = says.text.as_ref();
    let text_rows = text.map_or(0, |text| len(text.rows.len()));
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
        ui.put(
            rest,
            &format!("← → space  {}", say!("Choose kinds")),
            ui.theme().fg(Hue::Dim),
        );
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
        open.first_row = open.first_row.min(last);
        text.draw(&mut ui, inside.inset(), open.first_row);
        let hint = out_of_view(open.first_row, inside.height.into(), text.rows.len());
        ui.hint(frame, &hint);
    }
}

/// A click changes whether a kind is marked.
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
    let text = theme.fg(Hue::Text);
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
                Button::new(KeyCode::Enter, "enter", say!("Create")).filled(Hue::Blue),
                Button::new(KeyCode::Char('n'), "n", say!("No file")),
                Button::new(KeyCode::Esc, "esc", say!("Cancel")),
            ];
            if choice.sending {
                foot.say(say!("Adding the project…"), theme.bold(Hue::Blue));
                buttons = vec![Button::new(KeyCode::Esc, "esc", say!("Close"))];
            }
            let file = file(&choice.draft.text, room, text);
            (say!("Create nook.toml"), Some(file), buttons)
        }
        Step::Written { said, has_gate } => {
            head.say(said, theme.bold(Hue::Text));
            if !has_gate {
                head.say(NO_GATE, theme.fg(Hue::Yellow));
            }
            how_to_commit(open, machine, &mut foot, theme);
            let close = Button::new(KeyCode::Enter, "enter", say!("Close")).filled(Hue::Blue);
            (say!("Commit nook.toml"), None, vec![close])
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

fn recognized(found: &[&Preset]) -> String {
    let titles: Vec<_> = found.iter().map(|preset| preset.title).collect();
    if titles.is_empty() {
        return say!("nook recognized no known kind, from the files in the top directory only.")
            .to_owned();
    }
    let kinds = nook_words::and(titles);
    say!(
        "nook recognized {kinds}, from the files in the top directory only.",
        kinds
    )
}

fn file(content: &str, room: usize, style: Style) -> Rows {
    let mut rows = Rows::new(room);
    for line in content.lines() {
        rows.say(line, style);
    }
    rows
}

/// Nook does not commit the file, because a person has to review it.
fn how_to_commit(open: &NewProject, machine: &Machine, rows: &mut Rows, theme: Theme) {
    let text = theme.fg(Hue::Text);
    rows.say(
        say!(
            "Review nook.toml, then commit it to the default branch. nook reads it only from there."
        ),
        text,
    );
    rows.say(&machine.in_folder(&open.shown_folder), text);
    rows.say_at(INDENT, HOW_TO_COMMIT, theme.bold(Hue::Text));
}
