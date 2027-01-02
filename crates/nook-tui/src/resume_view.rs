//! What the dialogs of a resume and a retry say.
//!
//! The one of a resume takes the same rows before and after the daemon has said what is possible,
//! so that nothing moves while the user types.

use nook_protocol::account::Override;
use nook_protocol::status::IfResumed;
use nook_protocol::task::{LimitStop, Task, TaskState};
use nook_words::{said_by_daemon, say};

use crate::action::Action;
use crate::app::App;
use crate::form::Form;
use crate::form_view::VALUE_AT;
use crate::keys::fill;
use crate::resume::Possible;
use crate::text::{fit, sentence, wrap_between_words};
use crate::theme::{Hue, Theme};
use crate::ui::{Area as _, Ui};
use crate::usage::{account_of, still_holds};

use ratatui::layout::Rect;
use ratatui::style::Style;

const REASON_ROWS: usize = 3;

/// What the user can do instead comes last. A longer reason is cut.
const REFUSAL_ROWS: usize = 7;

/// How many rows say at most what a resume does if the field stays empty.
const EMPTY_ROWS: usize = 2;

/// The rows of the field, if the screen has room for them.
pub(crate) const FIELD_ROWS: u16 = 7;

/// An empty one, and the one of the agent.
pub(crate) const ROWS_BELOW: u16 = 2;

type Line = (String, Style);

#[derive(Clone, Copy)]
pub(crate) struct Drawn<'a> {
    pub(crate) app: &'a App,
    pub(crate) overview: &'a Task,
    pub(crate) theme: Theme,
    pub(crate) room: usize,
}

impl Drawn<'_> {
    fn wrapped(self, said: &str, style: Style, rows: usize) -> Vec<Line> {
        let rows = wrap_between_words(said, self.room, rows).into_iter();
        rows.map(|row| (row, style)).collect()
    }

    fn all(self, lines: &[(&str, Style)]) -> Vec<Line> {
        let lines = lines.iter();
        lines
            .flat_map(|&(line, style)| self.wrapped(line, style, usize::MAX))
            .collect()
    }

    fn always(self) -> Vec<Line> {
        let overview = self.overview;
        let kept = if overview.state == TaskState::Dropped {
            let branch = &overview.branch;
            say!(
                "What the agent changed is kept on the branch {branch}.",
                branch
            )
        } else {
            say!("What the agent changed so far is kept.").to_owned()
        };
        let stop = overview.stopped_at_limit.as_ref();
        let limit = stop.map(|stop| self.after_limit(stop));
        let mut lines = limit.map_or_else(Vec::new, |(line, style)| self.all(&[(&line, style)]));
        lines.extend(self.all(&[(&kept, self.theme.fg(Hue::Text))]));
        lines
    }

    fn after_limit(self, stop: &LimitStop) -> Line {
        if !still_holds(self.app, stop) {
            let over = say!("The usage limit is not reached anymore, so the agent can go on.");
            return (over.to_owned(), self.theme.fg(Hue::Text));
        }
        let mut says = self.before_the_end(stop);
        if self.overview.next_start().is_some() {
            says = format!("{says} {}", say!("nook resumes it by itself after that."));
        }
        (says, self.theme.bold(Hue::Yellow))
    }

    fn before_the_end(self, stop: &LimitStop) -> String {
        let until = stop.limit.ends_at.and_then(|at| self.app.now().clock(at));
        let until = until.unwrap_or_else(|| say!("at an unknown time").to_owned());
        let accounts = self.app.accounts();
        let own = account_of(stop);
        let chosen = accounts.find(accounts.chosen(own.kind));
        let decider = self.app.decider(own.kind);
        let decider = decider.filter(|_| accounts.has_several(own.kind));
        if let Some(Override { variable, .. }) = decider {
            if own.id.is_none() {
                return say!(
                    "The usage limit ends {until}. A run before that stops again, also in a new conversation, because {variable} decides about the login.",
                    until,
                    variable
                );
            }
            let name = accounts
                .find(own)
                .map_or(say!("its account"), |it| &it.name);
            return say!(
                "The usage limit of {name} ends {until}. A new conversation uses the login that {variable} names.",
                name,
                until,
                variable
            );
        }
        match chosen {
            // A limit is only that of the account in which the conversation began.
            Some(chosen) if chosen.key != own => {
                let name = accounts
                    .find(own)
                    .map_or(say!("its account"), |it| &it.name);
                say!(
                    "The usage limit of {name} ends {until}, and a resume before that stops again. A new conversation uses {account}.",
                    name,
                    until,
                    account = chosen.name
                )
            }
            Some(chosen) if accounts.has_several(own.kind) => say!(
                "The usage limit of {name} ends {until}. A run before that stops again, unless it is a new conversation and you choose another account with u.",
                name = chosen.name,
                until
            ),
            _ => say!(
                "The usage limit ends {until}. A run before that stops again.",
                until
            ),
        }
    }

    fn resumes(self, does: &IfResumed) -> Vec<Line> {
        let (text, dim) = (self.theme.fg(Hue::Text), self.theme.fg(Hue::Dim));
        let empty = match &does.prompt {
            Some(left) => &say!("An empty field sends what no agent got yet: {left}", left),
            None if does.talks => {
                say!("With an empty field, it is told nothing, and you talk on the terminal.")
            }
            None => say!("An empty field lets it go on from where it stopped."),
        };
        let mut lines = self.all(&[
            (
                say!("The conversation goes on: the agent remembers it."),
                text,
            ),
            (
                say!("It is told how the task stands, and what you write."),
                text,
            ),
        ]);
        lines.extend(self.wrapped(empty, dim, EMPTY_ROWS));
        if Action::Retry.is_possible(self.overview) {
            let instead = say!("esc, then <retry>, starts a new conversation instead.");
            lines.extend(self.all(&[(&fill(&self.app.keys(), instead), dim)]));
        }
        lines
    }

    /// If it is too long, `why` in it is cut, because the end says what the user can do.
    fn refused(self, why: &str, refusal: &str, rows: usize) -> Vec<Line> {
        let style = self.theme.bold(Hue::Yellow);
        // The commands in `why` are already those for the machine of the daemon.
        let (why, refusal) = (&*said_by_daemon(why), &*sentence(&said_by_daemon(refusal)));
        let Some((before, after)) = refusal.split_once(why) else {
            return self.wrapped(&self.app.machine().commands_in(refusal), style, rows);
        };
        let after = self.app.machine().commands_in(after);
        let with = |columns| format!("{before}{}{after}", fit(why, columns));
        let all: Vec<usize> = (0..=self.room * rows).collect();
        let fitting = all.partition_point(|&columns| {
            self.wrapped(&with(columns), style, usize::MAX).len() <= rows
        });
        self.wrapped(&with(fitting.saturating_sub(1)), style, rows)
    }

    fn retries(self) -> Vec<Line> {
        let (text, dim) = (self.theme.fg(Hue::Text), self.theme.fg(Hue::Dim));
        let empty = if self.overview.prompt.is_some() {
            say!("An empty field gives it the first prompt, or what no agent got yet.")
        } else {
            say!("With an empty field, you talk on the terminal.")
        };
        self.all(&[
            (
                say!("A new conversation starts, so it remembers nothing."),
                text,
            ),
            (
                say!("It gets what you asked before, then what you write."),
                text,
            ),
            (empty, dim),
        ])
    }

    /// How many rows the longest text takes that the dialog of a resume can get to.
    fn rows(self) -> usize {
        let longest = if Action::Retry.is_possible(self.overview) {
            self.retries().len() + REASON_ROWS
        } else {
            REFUSAL_ROWS
        };
        self.always().len() + longest
    }

    /// If the user wanted to resume the task, it has as many rows as before it was known that this
    /// is not possible.
    pub(crate) fn retry(self, form: &Form) -> Vec<Line> {
        let does = self.always().into_iter().chain(self.retries());
        let Some(why) = form.resume.why_retry() else {
            return does.collect();
        };
        let why = say!("It cannot be resumed: {why}.", why = said_by_daemon(why));
        let why = self.wrapped(&why, self.theme.bold(Hue::Yellow), REASON_ROWS);
        filled(why.into_iter().chain(does).collect(), self.rows())
    }

    pub(crate) fn resume(self, form: &Form) -> Vec<Line> {
        let theme = self.theme;
        let mut rows = self.rows();
        let mut lines = self.always();
        let left = rows - lines.len();
        lines.extend(match &form.resume.possible.said {
            None => {
                let looks = say!("Looking whether its conversation can go on…");
                self.all(&[(looks, theme.fg(Hue::Dim))])
            }
            Some(Err(why)) => self.wrapped(why, theme.bold(Hue::Red), left),
            Some(Ok(possible)) => match &**possible {
                Possible::Neither { why, refusal } => {
                    let free = if form.resume.has_field() {
                        0
                    } else {
                        usize::from(FIELD_ROWS + ROWS_BELOW)
                    };
                    rows += free;
                    self.refused(why, refusal, left + free)
                }
                Possible::Resume(does) => self.resumes(does),
                // It is the dialog of a retry then.
                Possible::Retry { .. } => Vec::new(),
            },
        });
        filled(lines, rows)
    }
}

fn filled(mut lines: Vec<Line>, rows: usize) -> Vec<Line> {
    lines.resize(rows.max(lines.len()), Line::default());
    lines
}

/// The agent of a resume, which nobody chooses.
pub(crate) fn agent(form: &Form, ui: &mut Ui<'_>, mut area: Rect) {
    let (name, about) = match form.resume.possible.plan() {
        Some(Possible::Resume(does)) => (
            does.agent.as_str(),
            format!("  {}", say!("has the conversation")),
        ),
        Some(Possible::Neither { .. }) => return,
        _ => ("…", String::new()),
    };
    let (text, dim) = (ui.theme().fg(Hue::Text), ui.theme().fg(Hue::Dim));
    ui.put(area, say!("Agent"), dim);
    area.take_left(VALUE_AT);
    ui.put_next(&mut area, name, text);
    ui.put(area, &about, dim);
}
