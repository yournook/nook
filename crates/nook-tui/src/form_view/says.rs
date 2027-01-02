use nook_protocol::task::Task;
use nook_words::say;

use crate::action::Action;
use crate::app::App;
use crate::form::merge_hold;
use crate::form::{
    Form, Purpose, approve, drop, fix, issue, line_note, merge, new_task, pull_request, recheck,
};
use crate::preview::Preview;
use crate::resume_view::Drawn;
use crate::text::{fit, wrap_between_words};
use crate::theme::{Hue, Theme};
use crate::{no_resume, prompt_form, schedule_view};

use ratatui::style::Style;

/// For a sentence about what comes.
const SENTENCE_ROWS: usize = 4;

/// For what a pull request lacks.
pub(crate) const MISSING_ROWS: usize = 6;

#[derive(Default)]
pub(crate) struct Says {
    pub(crate) title: String,
    pub(crate) room: usize,
    pub(crate) before: Vec<(String, Style)>,
    /// They scroll if there is no room for all of them.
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
        if line.is_empty() {
            self.before.push((String::new(), style));
        }
        self.wrapped(line, SENTENCE_ROWS, style);
    }

    /// For a name, which takes one row.
    pub(crate) fn cut(&mut self, line: &str, style: Style) {
        self.before.push((fit(line, self.room), style));
    }

    pub(crate) fn lines(&mut self, lines: &[&str], style: Style) {
        for line in lines {
            self.line(line, style);
        }
    }

    pub(crate) fn after(&mut self, line: &str, style: Style) {
        if line.is_empty() {
            self.after.push((String::new(), style));
        }
        let rows = wrap_between_words(line, self.room, SENTENCE_ROWS).into_iter();
        self.after.extend(rows.map(|row| (row, style)));
    }

    /// The rows are broken between words.
    pub(crate) fn wrapped(&mut self, text: &str, rows: usize, style: Style) {
        let rows = wrap_between_words(text, self.room, rows).into_iter();
        self.before.extend(rows.map(|row| (row, style)));
    }

    /// All of it, in as many rows as it takes.
    pub(crate) fn reason(&mut self, text: &str, style: Style) {
        let rows = wrap_between_words(text, self.room, usize::MAX).into_iter();
        self.reasons.extend(rows.map(|row| (row, style)));
    }

    /// Before the daemon said what would be done, says what the dialog `waits` for, and after a
    /// refusal why nothing can be done, and then the `rest`.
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

fn closes() -> [&'static str; 4] {
    [
        say!("It is closed on GitHub and not merged."),
        say!("The task, its worktree, and its branches stay."),
        "",
        say!("Why, if you want a comment there that says so"),
    ]
}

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
        Purpose::NoteLine(_) => return line_note::says(form, theme, room),
        Purpose::Act(action, task) => (action, task),
    };
    let overview = app.spaces.shown().live.task(task);
    let name = overview.map_or_default(Task::title);
    says.cut(&name, theme.bold(Hue::Text));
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
            says.title = say!("Reject task {task}", task);
            let asks = say!("What is wrong? You can run the task again afterwards.");
            says.line(asks, text);
            if let Some(overview) = overview {
                line_note::says_of_rejection(overview, &mut says, theme);
            }
        }
        Action::Stop => {
            says.title = say!("Stop task {task}?", task);
            let stops = say!("Every process of the task is stopped. The worktree stays.");
            says.line(stops, text);
        }
        Action::Change => {
            says.title = say!("Change when task {task} starts", task);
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
        Action::HoldMerge => {
            says.title = merge_hold::title(action, task);
            for said in overview.map_or_default(|it| merge_hold::says_of_hold(it, &app.keys())) {
                says.line(&said, text);
            }
        }
        Action::LetNookMerge => {
            says.title = merge_hold::title(action, task);
            merge_hold::says_of_release(form, &mut says, text);
        }
        Action::Retry => {
            says.title = say!("Retry task {task}?", task);
            says.before
                .extend(drawn.map_or_default(|it| it.retry(form)));
        }
        Action::Resume => {
            says.title = if form.resume.has_no_way() {
                say!("Task {task} cannot be resumed", task)
            } else {
                say!("Resume task {task}?", task)
            };
            says.before
                .extend(drawn.map_or_default(|it| it.resume(form)));
        }
        Action::Update => {
            says.title = say!("Bring the new changes into task {task}?", task);
            let does = [
                say!(
                    "What the tasks that it needs have now is merged into its branch, and the gates run again."
                ),
                say!("The agent does not run."),
            ];
            says.lines(&does, text);
        }
        Action::Close => {
            let number = form.closes.unwrap_or(0);
            says.title = say!("Close pull request #{number}", number);
            says.lines(&closes(), text);
        }
    }
    says
}
