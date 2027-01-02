use nook_words::say;

use super::{Form, Purpose, Row};
use crate::action::Action;
use crate::app::App;
use crate::issues::Way;
use crate::ui::Does;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// For a click beside a dialog that would lose what the user wrote.
fn kept() -> &'static str {
    say!("Still open, to keep what you wrote. esc closes it.")
}

impl Form {
    fn next_row(&mut self, forward: bool) {
        let rows = self.rows();
        if let Some(at) = rows.iter().position(|&row| Some(row) == self.row) {
            let by = if forward { 1 } else { rows.len() - 1 };
            self.row = Some(rows[(at + by) % rows.len()]);
        }
    }

    pub(super) fn turn(&mut self, last: Option<&str>, forward: bool) {
        let Some(Ok(agents)) = &self.agents else {
            return;
        };
        let count = agents.len();
        if count == 0 {
            return;
        }
        let marked = self.agent(last);
        let at = agents
            .iter()
            .position(|agent| Some(agent.as_str()) == marked);
        let next = match (at, forward) {
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
            (None, true) => 0,
            (None, false) => count - 1,
        };
        self.chosen = Some(agents[next].clone());
    }
}

impl App {
    pub(crate) fn form_key(&mut self, key: KeyEvent) {
        let Some(mut form) = self.form.take() else {
            return;
        };
        match key.code {
            _ if form.schedule.list.is_some() => self.list_key(&mut form, key),
            KeyCode::Esc => return self.go_back_behind(&form.group),
            KeyCode::Enter if key.modifiers.is_empty() && form.way == Way::Pick => {
                if self.pick(&mut form) {
                    return;
                }
            }
            KeyCode::Enter if key.modifiers.is_empty() => self.confirm(&mut form),
            _ if form.sending => {}
            code => {
                form.forget_what_went_wrong();
                let shift = key.modifiers.contains(KeyModifiers::SHIFT);
                let scrolls = matches!(
                    form.purpose,
                    Purpose::Act(
                        Action::Approve | Action::PullRequest | Action::Fix | Action::LetNookMerge,
                        _
                    )
                );
                // Above its text are the notes that go along. In the text, the keys are for it.
                let is_empty_rejection =
                    matches!(form.purpose, Purpose::Act(Action::Reject, _)) && !form.has_text();
                let scrolls = scrolls || is_empty_rejection;
                let picks = form.way == Way::Pick;
                if let KeyCode::Char(key) = code
                    && form.row.is_none()
                    && matches!(form.purpose, Purpose::Act(Action::Fix, _))
                {
                    if self.fix_key(&mut form, key) {
                        return;
                    }
                    self.form = Some(form);
                    return;
                }
                match code {
                    KeyCode::Char('t')
                        if key.modifiers == KeyModifiers::CONTROL
                            && form.purpose == Purpose::New =>
                    {
                        self.switch_tab(&mut form);
                    }
                    KeyCode::Down if picks => form.picker.step(1),
                    KeyCode::Up if picks => form.picker.step(-1),
                    KeyCode::Tab => form.next_row(!shift),
                    KeyCode::BackTab => form.next_row(false),
                    KeyCode::Left | KeyCode::Right if form.row == Some(Row::Agent) => {
                        let last = self.last_agent(&form);
                        form.turn(last.as_deref(), code == KeyCode::Right);
                    }
                    KeyCode::Left | KeyCode::Right if form.row == Some(Row::Project) => {
                        self.turn_project(&mut form, code == KeyCode::Right);
                    }
                    KeyCode::Left | KeyCode::Right if form.row == Some(Row::Method) => {
                        form.merge.turn(code == KeyCode::Right);
                    }
                    KeyCode::Left | KeyCode::Right if form.row == Some(Row::Priority) => {
                        form.schedule.turn(code == KeyCode::Right);
                    }
                    KeyCode::Char(' ' | '\u{3000}') if form.row == Some(Row::After) => {
                        form.schedule.open_list();
                    }
                    KeyCode::Char('x') if !self.given_up(&form).is_empty() => {
                        self.take_given_up_away(&mut form);
                    }
                    KeyCode::Char('D') if !self.given_up(&form).is_empty() => {
                        return self.act(Action::Drop, "");
                    }
                    KeyCode::Char(' ') if form.row == Some(Row::Draft) => {
                        form.pull_request.draft = !form.pull_request.draft;
                    }
                    KeyCode::Left | KeyCode::Right | KeyCode::Char(' ' | '\u{3000}')
                        if form.row == Some(Row::Talk) =>
                    {
                        form.talks = !form.talks;
                    }
                    // The drawing stops at the last reason.
                    KeyCode::Down if scrolls && !form.fix.edits => form.scroll += 1,
                    KeyCode::Up if scrolls && !form.fix.edits => {
                        form.scroll = form.scroll.saturating_sub(1);
                    }
                    _ => {
                        if let Some(field) = form.field_mut() {
                            let before = field.text().to_owned();
                            field.key(key);
                            if picks && before != form.picker.find.text() {
                                form.picker.at = 0;
                            }
                        }
                    }
                }
            }
        }
        self.form = Some(form);
    }

    pub(crate) fn paste_into_form(&mut self, pasted: &str) {
        if let Some(form) = self.form.as_mut().filter(|form| !form.sending)
            && let Some(field) = form.field_mut()
        {
            field.insert(pasted);
            form.picker.at = 0;
            form.forget_what_went_wrong();
        }
    }

    fn change_form(&mut self, work: impl FnOnce(&mut Self, &mut Form) -> bool) {
        if let Some(mut form) = self.form.take()
            && !work(self, &mut form)
        {
            self.form = Some(form);
        }
    }

    /// Nothing changes while the daemon has not answered.
    pub(crate) fn click_in_form(&mut self, does: Does) {
        self.change_form(|app, form| {
            if form.sending {
                return false;
            }
            match does {
                Does::Tab(issues) => app.show_tab(form, issues),
                Does::Pick(at) => {
                    form.picker.at = at;
                    return app.pick(form);
                }
                Does::Row(row) => {
                    form.row = Some(row);
                    if row == Row::After {
                        form.schedule.open_list();
                    }
                    form.pull_request.draft ^= row == Row::Draft;
                    form.talks ^= row == Row::Talk;
                }
                Does::Agent(agent) => {
                    form.row = Some(Row::Agent);
                    form.chosen = Some(agent);
                }
                Does::Method(method) => {
                    form.row = Some(Row::Method);
                    form.merge.chosen = Some(method);
                }
                Does::Priority(priority) => {
                    form.row = Some(Row::Priority);
                    form.schedule.priority = priority;
                }
                Does::InProject(number) => app.put_into(form, number),
                Does::After(task) => app.switch_after(form, task),
                _ => {}
            }
            false
        });
    }

    /// A dialog with something that the user wrote stays open. From the list of tasks, a click
    /// beside it only goes back to the dialog.
    pub(crate) fn leave_dialog(&mut self) {
        if let Some(form) = self.form.as_mut().filter(|it| it.schedule.list.is_some()) {
            form.leave_list();
            return;
        }
        let (has_text, sending, error) = match (&mut self.form, &mut self.project_form) {
            (Some(form), _) => (form.has_text(), form.sending, &mut form.error),
            (None, Some(form)) => (form.has_text(), form.sending, &mut form.error),
            (None, None) => return self.leave_new_project(),
        };
        if !has_text {
            self.close_form();
            self.project_form = None;
        } else if !sending {
            *error = Some(kept().to_owned());
        }
    }

    pub(crate) fn scroll_form(&mut self, steps: isize) {
        self.change_form(|app, form| {
            if form.schedule.list.is_some() {
                app.step_in_list(form, steps);
            } else if form.way == Way::Pick {
                form.picker.step(steps);
            } else {
                form.scroll = form.scroll.saturating_add_signed(steps.signum());
            }
            false
        });
    }
}
