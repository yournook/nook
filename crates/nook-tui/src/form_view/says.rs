//! What each dialog says above its field.

use nook_protocol::task::Task;

use crate::action::Action;
use crate::app::App;
use crate::form::{
    Form, Purpose, approve, drop, fix, issue, merge, new_task, pull_request, recheck,
};
use crate::preview::Preview;
use crate::resume_view::Drawn;
use crate::text::{fit, wrap_words};
use crate::theme::{Hue, Theme};
use crate::{no_resume, prompt_form, schedule_view};

use ratatui::style::Style;

/// How many rows there are for what a pull request lacks.
pub(crate) const MISSING_ROWS: usize = 6;

/// What a dialog says above its field, in rows with room for `room` columns.
#[derive(Default)]
pub(crate) struct Says {
    pub(crate) title: String,
    pub(crate) room: usize,
    pub(crate) before: Vec<(String, Style)>,
    /// The reasons, which scroll if there is no room for all of them.
    pub(crate) reasons: Vec<(String, Style)>,
    pub(crate) after: Vec<(String, Style)>,
}

impl Says {
    pub(crate) fn new(title: String, room: usize) -> Self {
        Self {
            title,
            room,
            ..Self::default()
        }
    }

    pub(crate) fn line(&mut self, line: &str, style: Style) {
        self.before.push((fit(line, self.room), style));
    }

    /// The same for more than one line.
    pub(crate) fn lines(&mut self, lines: &[&str], style: Style) {
        for line in lines {
            self.line(line, style);
        }
    }

    /// The same below the reasons.
    pub(crate) fn after(&mut self, line: &str, style: Style) {
        self.after.push((fit(line, self.room), style));
    }

    /// Says `text` in at most `rows` rows that are broken between words.
    pub(crate) fn wrapped(&mut self, text: &str, rows: usize, style: Style) {
        let rows = wrap_words(text, self.room, rows).into_iter();
        self.before.extend(rows.map(|row| (row, style)));
    }

    /// What would be done, if the daemon said that. Before that it says what it `waits` for, and
    /// after a refusal why nothing can be done, and then the `rest`.
    pub(crate) fn plan<'a, T>(
        &mut self,
        preview: &'a Preview<T>,
        waits: &str,
        rest: Option<&str>,
        theme: Theme,
    ) -> Option<&'a T> {
        match &preview.said {
            None => self.line(waits, theme.fg(Hue::Dim)),
            Some(Err(why)) => {
                self.wrapped(why, MISSING_ROWS, theme.bold(Hue::Red));
                self.lines(rest.as_slice(), theme.fg(Hue::Dim));
            }
            Some(Ok(plan)) => return Some(plan),
        }
        None
    }
}

/// What each dialog says above its field. Each line fits into the widest dialog.
pub(super) fn says(app: &App, form: &Form, theme: Theme, room: usize) -> Says {
    let text = theme.fg(Hue::Text);
    let mut says = Says::new(String::new(), room);
    let (action, task) = match form.purpose {
        Purpose::New => return new_task::says(form, theme, room),
        Purpose::Act(Action::PullRequest, task) => {
            return pull_request::says(app, form, task, theme, room);
        }
        Purpose::Act(Action::Merge, task) => return merge::says(form, task, theme, room),
        Purpose::Act(Action::Fix, task) => return fix::says(form, task, theme, room),
        Purpose::Issue(task) => return issue::says(app, form, task, theme, room),
        Purpose::Act(action, task) => (action, task),
    };
    let overview = app.spaces.shown().live.task(task);
    let name = overview.map_or_default(Task::title);
    says.line(&name, theme.bold(Hue::Text));
    says.line("", text);
    let drawn = overview.map(|overview| Drawn {
        app,
        overview,
        theme,
        room,
    });
    match action {
        Action::Fix | Action::PullRequest | Action::Merge => {}
        Action::Approve => approve::says(app, task, theme, &mut says),
        Action::Recheck => recheck::says(app, form, task, theme, &mut says),
        Action::Drop => drop::says(task, overview, theme, &mut says),
        Action::Reject => {
            says.title = format!("Reject task {task}");
            let asks = "What is wrong? You can run the task again afterwards.";
            says.line(asks, text);
        }
        Action::Stop => {
            says.title = format!("Stop task {task}?");
            let stops = "Every process of the task is stopped. The worktree stays.";
            says.line(stops, text);
        }
        Action::Change => {
            says.title = format!("Change when task {task} starts");
            for (said, style) in schedule_view::says(app, form, theme) {
                says.line(&said, style);
            }
        }
        Action::Prompt => {
            says.title = overview.map_or_default(|it| prompt_form::title(form, it));
            let (now, keys) = (app.now(), &app.keys());
            let lines = overview.map(|it| prompt_form::says(form, it, now, theme, room, keys));
            says.before.extend(lines.into_iter().flatten());
        }
        Action::NoResume => {
            says.title = no_resume::title(task);
            let keys = &app.keys();
            for said in overview.map_or_default(|it| no_resume::says(it, app.now(), keys)) {
                says.line(&said, text);
            }
        }
        Action::Retry => {
            says.title = format!("Retry task {task}?");
            says.before
                .extend(drawn.map_or_default(|it| it.retry(form)));
        }
        Action::Resume => {
            says.title = if form.resume.has_no_way() {
                format!("Task {task} cannot be resumed")
            } else {
                format!("Resume task {task}?")
            };
            says.before
                .extend(drawn.map_or_default(|it| it.resume(form)));
        }
        Action::Update => {
            says.title = format!("Bring the new changes into task {task}?");
            let does = [
                "What the tasks that it needs have now is merged",
                "into its branch, and the gates run again.",
                "The agent does not run.",
            ];
            says.lines(&does, text);
        }
        Action::Close => {
            says.title = format!("Close pull request #{}", form.closes.unwrap_or(0));
            let closes = [
                "It is closed on GitHub and not merged.",
                "The task, its worktree, and its branches stay.",
                "",
                "Why, if you want a comment there that says so",
            ];
            says.lines(&closes, text);
        }
    }
    says
}
