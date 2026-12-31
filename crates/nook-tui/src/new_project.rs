//! The dialog about the `nook.toml` of a project that is added without one: which file it
//! gets, and then how the user commits it.
//!
//! It takes the place of the dialog that finds the repository, and has its number.

use std::path::{Path, PathBuf};

use nook_protocol::init::{Draft, PRESETS, Preset};

use crate::app::App;
use crate::asker::{Ask, File, Offer, Then, Want, Work};
use crate::input::WHEEL_ROWS;
use crate::machine::MachineId;
use crate::project_form::{Change, shown_path};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// How far the keys for a page move the text.
const PAGE_ROWS: isize = 10;

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct NewProject {
    /// Which dialog an answer belongs to.
    pub(crate) number: u64,
    /// The machine that the repository is on.
    pub(crate) machine: MachineId,
    /// The folder of the repository.
    folder: PathBuf,
    /// The same as it is shown.
    pub(crate) shown_folder: String,
    /// Where its `nook.toml` is, as it is shown.
    pub(crate) path: String,
    pub(crate) step: Step,
    /// The first row of the text that is shown.
    pub(crate) first_row: usize,
    pub(crate) error: Option<String>,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Step {
    /// The user chooses the file. Nothing is registered or written yet.
    File(Choice),
    /// The project was added, which `said` says, and the file was written.
    Written { said: String, has_gate: bool },
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Choice {
    /// The kinds of project that Nook found. Empty if it knows none of them.
    pub(crate) found: Vec<&'static Preset>,
    /// Those that the file is to be for, in the order of [`PRESETS`].
    pub(crate) marked: Vec<&'static Preset>,
    /// The place of the kind that the keys are on.
    pub(crate) at: usize,
    pub(crate) draft: Draft,
    /// Whether `draft` is for the marked kinds. It can be written only then.
    is_current: bool,
    /// Whether the thread that adds the project was asked and has not answered.
    pub(crate) sending: bool,
}

/// `presets` without the one that stands for no known kind.
fn known(presets: Vec<&'static Preset>) -> Vec<&'static Preset> {
    let known = presets
        .into_iter()
        .filter(|preset| PRESETS.contains(preset));
    known.collect()
}

impl NewProject {
    fn new(number: u64, machine: MachineId, offer: Offer, home: Option<&Path>) -> Self {
        let found = known(offer.presets);
        Self {
            number,
            machine,
            shown_folder: shown_path(&offer.folder, home),
            folder: offer.folder,
            path: shown_path(&offer.path, home),
            step: Step::File(Choice {
                marked: found.clone(),
                found,
                at: 0,
                draft: offer.draft,
                is_current: true,
                sending: false,
            }),
            first_row: 0,
            error: None,
        }
    }

    /// Asks for the work `file` on the project.
    fn ask(&self, file: File) -> Ask {
        Ask {
            want: Want::Projects(Work::Add(self.machine, self.folder.clone(), file)),
            then: Then::Project {
                form: self.number,
                change: Change::Add(self.machine),
            },
        }
    }

    /// Takes in the file for the kinds that the user has marked. One for those that were
    /// marked before is late.
    fn take_offer(&mut self, offer: Offer) {
        if let Step::File(choice) = &mut self.step
            && choice.marked == known(offer.presets)
        {
            choice.draft = offer.draft;
            choice.is_current = true;
            self.error = None;
            self.first_row = 0;
        }
    }

    /// Notes why the project was not added, or why there is no other file.
    pub(crate) fn refused(&mut self, error: String) {
        if let Step::File(choice) = &mut self.step {
            choice.sending = false;
        }
        self.error = Some(error);
    }

    /// The project was added, which `said` says, and the file was written.
    pub(crate) fn written(&mut self, said: String) {
        if let Step::File(Choice { draft, .. }) = &self.step {
            let has_gate = draft.has_gate;
            self.step = Step::Written { said, has_gate };
        }
    }

    /// Moves the text by `rows`. The next drawing keeps it in its limits.
    fn scroll(&mut self, rows: isize) {
        self.first_row = self.first_row.saturating_add_signed(rows);
    }
}

impl App {
    /// Shows the file that the project of the dialog `form` can get, if that is still open.
    pub(crate) fn offered(&mut self, form: u64, offer: Offer) {
        if let Some(open) = self.new_project.as_mut().filter(|it| it.number == form) {
            open.take_offer(offer);
        } else if let Some(open) = self.project_form.take_if(|it| it.number == form) {
            let machine = open.change.machine();
            let home = self.machines[machine].home.as_deref();
            let new = NewProject::new(form, machine, offer, home);
            self.new_project = Some(Box::new(new));
        }
    }

    pub(crate) fn new_project_key(&mut self, key: KeyEvent) {
        if key.modifiers.difference(KeyModifiers::SHIFT).is_empty()
            && let Some(mut open) = self.new_project.take()
            && !self.key_closes(&mut open, key.code)
        {
            self.new_project = Some(open);
        }
    }

    /// Does what the key `code` does in the dialog. Returns whether it closes.
    fn key_closes(&mut self, open: &mut NewProject, code: KeyCode) -> bool {
        match code {
            KeyCode::Char('j') | KeyCode::Down => open.scroll(1),
            KeyCode::Char('k') | KeyCode::Up => open.scroll(-1),
            KeyCode::PageDown => open.scroll(PAGE_ROWS),
            KeyCode::PageUp => open.scroll(-PAGE_ROWS),
            _ => return self.step_key_closes(open, code),
        }
        false
    }

    fn step_key_closes(&mut self, open: &mut NewProject, code: KeyCode) -> bool {
        match &mut open.step {
            Step::File(choice) => match code {
                KeyCode::Esc => return true,
                _ if choice.sending => {}
                KeyCode::Char('h') | KeyCode::Left => choice.at = choice.at.saturating_sub(1),
                KeyCode::Char('l') | KeyCode::Right => {
                    choice.at = (choice.at + 1).min(PRESETS.len() - 1);
                }
                KeyCode::Char(' ') => {
                    let at = choice.at;
                    self.mark_kind(open, at);
                }
                KeyCode::Enter if choice.is_current => {
                    choice.sending = true;
                    let file = File::Write(choice.draft.clone());
                    open.error = None;
                    self.asks.push(open.ask(file));
                }
                KeyCode::Char('n') => {
                    choice.sending = true;
                    open.error = None;
                    self.asks.push(open.ask(File::LeaveOut));
                }
                _ => {}
            },
            Step::Written { .. } => return matches!(code, KeyCode::Esc | KeyCode::Enter),
        }
        false
    }

    /// Marks the kind at the place `at`, or takes its mark away, and asks for the file that
    /// fits.
    fn mark_kind(&mut self, open: &mut NewProject, at: usize) {
        if let Step::File(choice) = &mut open.step
            && !choice.sending
        {
            choice.at = at;
            let is_marked = |(place, preset): &(usize, &&'static Preset)| {
                choice.marked.contains(*preset) != (*place == at)
            };
            let marked = PRESETS.iter().enumerate().filter(is_marked);
            choice.marked = marked.map(|(_, preset)| *preset).collect();
            choice.is_current = false;
            let file = File::Show(Some(choice.marked.clone()));
            self.asks.push(open.ask(file));
        }
    }

    /// A click on the kind at the place `at`.
    pub(crate) fn pick_kind(&mut self, at: usize) {
        if let Some(mut open) = self.new_project.take() {
            self.mark_kind(&mut open, at);
            self.new_project = Some(open);
        }
    }

    /// A click beside the dialog does what `esc` does.
    pub(crate) fn leave_new_project(&mut self) {
        self.new_project_key(KeyCode::Esc.into());
    }

    pub(crate) fn scroll_new_project(&mut self, steps: isize) {
        if let Some(open) = &mut self.new_project {
            open.scroll(steps * WHEEL_ROWS);
        }
    }
}

#[cfg(test)]
mod tests;
