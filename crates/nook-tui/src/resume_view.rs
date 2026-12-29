//! What the dialogs say that run the agent of a task again: a resume and a retry.
//!
//! The dialog of a resume opens before the daemon has said what is possible. It takes the same
//! rows before and after that, so that nothing moves while the user types.

use nook_core::account::Override;
use nook_core::status::IfResumed;
use nook_core::task::{LimitStop, Task, TaskState};
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::action::Action;
use crate::app::App;
use crate::canvas::Canvas;
use crate::form::Form;
use crate::form_view::VALUE_AT;
use crate::keys::fill;
use crate::resume::Possible;
use crate::retry_stop::{TAKEN_OVER, is_held_in_the_queue};
use crate::text::{fit, wrap_between_words};
use crate::theme::{Hue, Theme};
use crate::usage::{account_of, still_holds};

/// How many rows the reason has at most why a task can only be retried.
const REASON_ROWS: usize = 3;

/// How many rows are kept for why nothing is possible and what the user can do instead, which
/// comes last. A longer reason is cut.
const REFUSAL_ROWS: usize = 7;

/// How many rows say at most what a resume does if the field stays empty.
const EMPTY_ROWS: usize = 2;

/// The rows of the field in both dialogs, if the screen has room for them.
pub(crate) const FIELD_ROWS: u16 = 7;

/// The rows below that: an empty one, and the one of the agent.
pub(crate) const ROWS_BELOW: u16 = 2;

type Line = (String, Style);

/// What both dialogs are drawn with.
#[derive(Clone, Copy)]
pub(crate) struct Drawn<'a> {
    pub(crate) app: &'a App,
    pub(crate) overview: &'a Task,
    pub(crate) theme: Theme,
    /// The columns of a row.
    pub(crate) room: usize,
}

impl Drawn<'_> {
    /// `said` in at most `rows` rows.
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

    /// What holds whether the conversation goes on or not.
    fn always(self) -> Vec<Line> {
        let overview = self.overview;
        let kept = if overview.state == TaskState::Dropped {
            let branch = &overview.branch;
            format!("What the agent changed is kept on the branch {branch}.")
        } else {
            "What the agent changed so far is kept.".to_owned()
        };
        let stop = overview.stopped_at_limit.as_ref();
        let limit = stop.map(|stop| self.after_limit(stop));
        let mut lines = limit.map_or_else(Vec::new, |(line, style)| self.all(&[(&line, style)]));
        lines.extend(self.all(&[(&kept, self.theme.fg(Hue::Text))]));
        lines
    }

    /// Whether the agent of another run can work, after the last one stopped at a usage limit.
    fn after_limit(self, stop: &LimitStop) -> Line {
        if !still_holds(self.app, stop) {
            let over = "The usage limit is not reached anymore, so the agent can go on.";
            return (over.to_owned(), self.theme.fg(Hue::Text));
        }
        let mut says = self.before_the_end(stop);
        if self.overview.next_start().is_some() {
            says += " Nook resumes it by itself after that.";
        }
        (says, self.theme.bold(Hue::Yellow))
    }

    /// What a run does that starts before the limit at which the last one stopped is over.
    fn before_the_end(self, stop: &LimitStop) -> String {
        let until = stop.limit.ends_at.and_then(|at| self.app.now().clock(at));
        let until = until.unwrap_or_else(|| "at an unknown time".to_owned());
        let accounts = &self.app.accounts;
        let own = account_of(stop);
        let chosen = accounts.find(accounts.chosen(own.kind));
        let decider = self.app.decider(own.kind);
        let decider = decider.filter(|_| accounts.has_several(own.kind));
        if let Some(Override { variable, .. }) = decider {
            if own.id.is_none() {
                return format!(
                    "The usage limit ends {until}. A run before that stops again, also in a new \
                     conversation, because {variable} decides about the login."
                );
            }
            let name = accounts.find(own).map_or("its account", |it| &it.name);
            return format!(
                "The usage limit of {name} ends {until}. A new conversation uses the login that \
                 {variable} names."
            );
        }
        match chosen {
            // A limit is only that of the account in which the conversation began.
            Some(chosen) if chosen.key != own => {
                let name = accounts.find(own).map_or("its account", |it| &it.name);
                format!(
                    "The usage limit of {name} ends {until}, and a resume before that stops \
                     again. A new conversation uses {}.",
                    chosen.name
                )
            }
            Some(chosen) if accounts.has_several(own.kind) => format!(
                "The usage limit of {} ends {until}. A run before that stops again, unless it is \
                 a new conversation and you choose another account with u.",
                chosen.name
            ),
            _ => format!("The usage limit ends {until}. A run before that stops again."),
        }
    }

    /// What a resume does, which `does` that if the field stays empty.
    fn resumes(self, does: &IfResumed) -> Vec<Line> {
        let (text, dim) = (self.theme.fg(Hue::Text), self.theme.fg(Hue::Dim));
        let empty = match &does.prompt {
            Some(left) => &format!("An empty field sends what no agent got yet: {left}"),
            None if does.talks => {
                "With an empty field, it is told nothing, and you talk on the terminal."
            }
            None => "An empty field lets it go on from where it stopped.",
        };
        let mut lines = self.all(&[
            ("The conversation goes on: the agent remembers it.", text),
            ("It is told how the task stands, and what you write.", text),
        ]);
        lines.extend(self.wrapped(empty, dim, EMPTY_ROWS));
        if Action::Retry.is_possible(self.overview) {
            let instead = "esc, then <retry>, starts a new conversation instead.";
            lines.extend(self.all(&[(&fill(self.app.settings.keys(), instead), dim)]));
        }
        lines
    }

    /// `refusal` in at most `rows` rows. If it is longer, it is `why` in it that is cut, because
    /// the end says what the user can do.
    fn refused(self, why: &str, refusal: &str, rows: usize) -> Vec<Line> {
        let style = self.theme.bold(Hue::Yellow);
        // The commands in `why` are already those for the machine of the daemon.
        let (before, after) = refusal.split_once(why).unwrap_or((refusal, ""));
        let after = self.app.machine.commands_in(after);
        let with = |columns| format!("{before}{}{after}", fit(why, columns));
        let all: Vec<usize> = (0..=self.room * rows).collect();
        let fitting = all.partition_point(|&columns| {
            self.wrapped(&with(columns), style, usize::MAX).len() <= rows
        });
        self.wrapped(&with(fitting.saturating_sub(1)), style, rows)
    }

    /// What a retry does.
    fn retries(self) -> Vec<Line> {
        let (text, dim) = (self.theme.fg(Hue::Text), self.theme.fg(Hue::Dim));
        if is_held_in_the_queue(self.overview) {
            return self.all(&TAKEN_OVER.map(|line| (line, text)));
        }
        let empty = if self.overview.prompt.is_some() {
            "An empty field gives it the first prompt, or what no agent got yet."
        } else {
            "With an empty field, you talk on the terminal."
        };
        self.all(&[
            ("A new conversation starts, so it remembers nothing.", text),
            ("It gets what you asked before, then what you write.", text),
            (empty, dim),
        ])
    }

    /// How many rows the longest text takes that the dialog of a resume can get to. That is never
    /// the one of a resume.
    fn rows(self) -> usize {
        let longest = if Action::Retry.is_possible(self.overview) {
            self.retries().len() + REASON_ROWS
        } else {
            REFUSAL_ROWS
        };
        self.always().len() + longest
    }

    /// What the dialog of a retry says. If the user wanted to resume the task, it begins with
    /// why that is not possible, and has as many rows as before that was known.
    pub(crate) fn retry(self, form: &Form) -> Vec<Line> {
        let does = self.always().into_iter().chain(self.retries());
        let Some(why) = form.resume.why_retry() else {
            return does.collect();
        };
        let why = format!("It cannot be resumed: {why}.");
        let why = self.wrapped(&why, self.theme.bold(Hue::Yellow), REASON_ROWS);
        filled(why.into_iter().chain(does).collect(), self.rows())
    }

    /// What the dialog of a resume says, as far as the daemon has answered.
    pub(crate) fn resume(self, form: &Form) -> Vec<Line> {
        let theme = self.theme;
        let mut rows = self.rows();
        let mut lines = self.always();
        let left = rows - lines.len();
        lines.extend(match &form.resume.possible.said {
            None => {
                let looks = "Looking whether its conversation can go on…";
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

/// `lines` with empty ones after them, up to `rows`.
fn filled(mut lines: Vec<Line>, rows: usize) -> Vec<Line> {
    lines.resize(rows.max(lines.len()), Line::default());
    lines
}

/// The agent of a resume, which nobody chooses, in the first row of `area`.
pub(crate) fn agent(form: &Form, canvas: &mut Canvas<'_>, theme: Theme, area: Rect) {
    let (name, about) = match form.resume.possible.plan() {
        Some(Possible::Resume(does)) => (does.agent.as_str(), "  has the conversation"),
        Some(Possible::Neither { .. }) => return,
        _ => ("…", ""),
    };
    let dim = theme.fg(Hue::Dim);
    canvas.put(area.x, area.y, "agent", dim);
    let mut left = area;
    left.x += VALUE_AT;
    left.width = area.width.saturating_sub(VALUE_AT);
    let name = fit(name, usize::from(left.width));
    let used = canvas.put(left.x, left.y, &name, theme.fg(Hue::Text));
    let about = fit(about, usize::from(left.width - used));
    canvas.put(left.x + used, left.y, &about, dim);
}
