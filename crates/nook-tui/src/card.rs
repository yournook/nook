//! What a task looks like: its mark, its age, its title, its reason and how
//! far it is, and the card that draws them.

use std::time::SystemTime;

use nook_core::event::PullRequest;
use nook_core::subscription::TaskOverview;
use nook_core::task::TaskState;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::Group;
use crate::canvas::{Canvas, THICK, THIN};
use crate::parts::{Look, columns, row_ground};
use crate::talk::is_talking;
use crate::text::{fit, width};
use crate::theme::{Hue, Theme};

/// How tall a card is.
pub(crate) const CARD_HEIGHT: u16 = 4;

/// The narrowest card that shows how far its task is.
const WIDTH_FOR_STEPS: u16 = 27;

/// The narrowest card that shows the issue of its task.
const WIDTH_FOR_ISSUE: u16 = 35;

/// The mark of a state. The three states of a task that works share one, and
/// its card says which of them it is. Color is never the only difference.
pub(crate) fn mark(state: TaskState) -> &'static str {
    match state {
        TaskState::Queued => "·",
        TaskState::Cleaned | TaskState::Dropped => "-",
        TaskState::NeedsReview => "?",
        TaskState::Preparing | TaskState::Running | TaskState::Verifying => "▸",
        TaskState::Failed => "✗",
        TaskState::Error => "!",
        TaskState::Passed => "✓",
    }
}

/// The color of a state.
pub(crate) fn state_hue(state: TaskState) -> Hue {
    match state {
        TaskState::Queued | TaskState::Cleaned | TaskState::Dropped => Hue::Dim,
        TaskState::Preparing | TaskState::Running => Hue::Blue,
        TaskState::Verifying => Hue::Cyan,
        TaskState::NeedsReview => Hue::Yellow,
        TaskState::Failed | TaskState::Error => Hue::Red,
        TaskState::Passed => Hue::Green,
    }
}

/// The color of a task: that of its state, or of a conversation with the user.
pub(crate) fn hue_of(overview: &TaskOverview) -> Hue {
    if is_talking(overview) {
        Hue::Mauve
    } else {
        state_hue(overview.task.state)
    }
}

pub(crate) fn needs_you(state: TaskState) -> bool {
    Group::of(state) == Some(Group::NeedsYou)
}

/// The styles of the title and the reason of a task, on a card and in the list.
pub(crate) fn text_styles(theme: Theme, state: TaskState, chosen: bool) -> [Style; 2] {
    let title = if chosen || needs_you(state) {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Text)
    };
    let reason = if needs_you(state) {
        state_hue(state)
    } else {
        Hue::Dim
    };
    [title, theme.fg(reason)]
}

/// How long ago `since` was, in the largest whole unit: `40s`, `12m`, `5h`,
/// `3d`. A time in the future is `0s`.
pub(crate) fn age(since: SystemTime, now: SystemTime) -> String {
    let seconds = now.duration_since(since).map_or(0, |ago| ago.as_secs());
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    }
}

/// The first line of the prompt that is not empty, or the branch if there is
/// none. It is raw text, which has to be escaped before it is drawn.
pub(crate) fn title(overview: &TaskOverview) -> &str {
    overview
        .prompt
        .as_deref()
        .and_then(|prompt| prompt.lines().map(str::trim).find(|line| !line.is_empty()))
        .unwrap_or(&overview.task.branch)
}

/// What the task is doing, or why it is where it is.
pub(crate) fn reason(overview: &TaskOverview) -> String {
    match overview.task.state {
        TaskState::Preparing => "setup".to_owned(),
        TaskState::Running if overview.interactive => "talking with you".to_owned(),
        TaskState::Running => "the agent works".to_owned(),
        TaskState::Verifying => match &overview.running_check {
            Some(check) => format!("gate {} of {}: {}", check.number, check.total, check.name),
            None => "verifying".to_owned(),
        },
        TaskState::Queued
        | TaskState::NeedsReview
        | TaskState::Failed
        | TaskState::Error
        | TaskState::Cleaned
        | TaskState::Dropped => overview.task.reason.clone(),
        TaskState::Passed => match &overview.pull_request {
            Some(open) if has_every_commit(open, overview) => format!("PR #{}", open.number),
            Some(open) => format!("PR #{} lacks the last commit", open.number),
            None => overview.task.reason.clone(),
        },
    }
}

fn has_every_commit(open: &PullRequest, overview: &TaskOverview) -> bool {
    overview
        .commit
        .as_ref()
        .is_none_or(|commit| *commit == open.commit)
}

/// How far a task is: the agent, the gates, the user, and the pull request.
/// Each step has a mark.
pub(crate) struct Progress([(&'static str, &'static str); 4]);

impl Progress {
    pub(crate) fn of(overview: &TaskOverview) -> Self {
        let open = overview.pull_request.as_ref();
        let is_pushed = open.is_some_and(|open| has_every_commit(open, overview));
        let pull_request = if is_pushed { "✓" } else { "·" };
        let with = |agent, gates, you| {
            Self([
                (agent, "agent"),
                (gates, "gates"),
                (you, "you"),
                (pull_request, "PR"),
            ])
        };
        let reviewed = overview.previous_state == Some(TaskState::NeedsReview);
        match overview.task.state {
            TaskState::Queued | TaskState::Cleaned | TaskState::Dropped => with("·", "·", "·"),
            TaskState::Preparing | TaskState::Running => with("▸", "·", "·"),
            TaskState::Verifying => with("✓", "▸", "·"),
            TaskState::NeedsReview => with("✓", "✓", "?"),
            TaskState::Failed if reviewed => with("✓", "✓", "✗"),
            TaskState::Failed => with("✓", "✗", "?"),
            TaskState::Error if overview.previous_state == Some(TaskState::Verifying) => {
                with("✓", "!", "?")
            }
            TaskState::Error => with("!", "·", "?"),
            TaskState::Passed if reviewed => with("✓", "✓", "✓"),
            TaskState::Passed => with("✓", "✓", "-"),
        }
    }

    /// The steps as they are drawn, with `between` after the mark.
    pub(crate) fn steps(&self, theme: Theme, between: &str) -> [(String, Style); 4] {
        self.0.map(|(mark, name)| {
            let style = match mark {
                "✓" => theme.fg(Hue::Green),
                "✗" | "!" => theme.bold(Hue::Red),
                "?" => theme.bold(Hue::Yellow),
                "▸" => theme.bold(Hue::Blue),
                _ => theme.fg(Hue::Dim),
            };
            (format!("{mark}{between}{name}"), style)
        })
    }
}

/// Draws the card of `overview` into `area`, which is as wide as it is told
/// and as tall as [`CARD_HEIGHT`].
pub(crate) fn draw(
    canvas: &mut Canvas<'_>,
    area: Rect,
    overview: &TaskOverview,
    chosen: bool,
    now: SystemTime,
    look: Look,
) {
    let Rect { x, y, width: w, .. } = area;
    if w < 6 {
        return;
    }
    let theme = look.theme;
    let state = overview.task.state;
    let hue = hue_of(overview);
    let (border, line) = match state {
        _ if chosen => (&THICK, theme.edge(hue)),
        TaskState::Failed | TaskState::Error => (&THIN, theme.fg(hue)),
        _ => (&THIN, theme.fg(Hue::Line)),
    };
    let dim = theme.fg(Hue::Dim);
    let right = x + w - 1;
    let between = usize::from(w - 4);
    row_ground(canvas, look, area, chosen);
    canvas.frame(area, border, line);

    // The top: the mark and the number, and the age on the right.
    canvas.put(x + 2, y, &format!(" {} ", mark(state)), theme.bold(hue));
    let id = overview.task.id;
    let number = match &overview.issue {
        Some(issue) if w >= WIDTH_FOR_ISSUE => format!("{id} · issue #{}", issue.number),
        _ => id.to_string(),
    };
    let number = fit(&number, between.saturating_sub(4));
    canvas.put(x + 5, y, &number, dim);
    if 4 + width(&number) < between {
        canvas.put(x + 5 + columns(&number), y, " ", dim);
    }
    let age = format!(" {} ", age(overview.state_since, now));
    // There is a line between the two.
    if 4 + width(&number) + 1 + width(&age) < between {
        canvas.put(right - 1 - columns(&age), y, &age, dim);
    }

    let styles = text_styles(theme, state, chosen);
    let texts = [title(overview).to_owned(), reason(overview)];
    for ((text, style), y) in texts.iter().zip(styles).zip(y + 1..) {
        canvas.put(x + 2, y, &fit(text, between), style);
    }

    if w >= WIDTH_FOR_STEPS {
        let mut at = x + 1;
        for (step, style) in Progress::of(overview).steps(theme, "") {
            at += canvas.put(at, y + 3, " ", style);
            at += canvas.put(at, y + 3, &step, style);
        }
        canvas.put(at, y + 3, " ", dim);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use nook_core::subscription::TaskOverview;
    use nook_core::task::TaskState;

    use super::{Progress, age, reason, title};
    use crate::fixtures::{now, pull_request, task, verifying};
    use crate::theme::{Depth, Scheme, Theme};

    #[test]
    fn an_age_is_in_the_largest_whole_unit() {
        let ago = |seconds| age(now() - Duration::from_secs(seconds), now());

        assert_eq!(ago(0), "0s");
        assert_eq!(ago(40), "40s");
        assert_eq!(ago(59), "59s");
        assert_eq!(ago(60), "1m");
        assert_eq!(ago(12 * 60 + 59), "12m");
        assert_eq!(ago(3599), "59m");
        assert_eq!(ago(5 * 3600), "5h");
        assert_eq!(ago(86399), "23h");
        assert_eq!(ago(3 * 86400 + 5), "3d");
    }

    #[test]
    fn a_time_in_the_future_is_0s() {
        assert_eq!(age(now() + Duration::from_secs(90), now()), "0s");
    }

    #[test]
    fn the_title_is_the_first_line_of_the_prompt_that_is_not_empty_else_the_branch() {
        let with = |prompt: Option<&str>| TaskOverview {
            prompt: prompt.map(str::to_owned),
            ..task(7, TaskState::Queued, "waits", 1)
        };

        assert_eq!(title(&with(Some("fix it\nnow"))), "fix it");
        assert_eq!(title(&with(Some("\n  \n\tdo this\nthat"))), "do this");
        assert_eq!(title(&with(Some(" \n\n"))), "nook/7");
        assert_eq!(title(&with(None)), "nook/7");
    }

    #[test]
    fn the_reason_of_a_task_that_works_says_what_it_does() {
        let reason_of = |state| reason(&task(1, state, "recorded", 1));

        assert_eq!(reason_of(TaskState::Preparing), "setup");
        assert_eq!(reason_of(TaskState::Running), "the agent works");
        assert_eq!(
            reason(&verifying(1, (2, 4, "lint"), 1)),
            "gate 2 of 4: lint"
        );
        assert_eq!(
            reason(&task(1, TaskState::Verifying, "recorded", 1)),
            "verifying"
        );
    }

    #[test]
    fn the_reason_of_any_other_task_is_the_recorded_one() {
        for state in [
            TaskState::Queued,
            TaskState::NeedsReview,
            TaskState::Passed,
            TaskState::Failed,
            TaskState::Error,
        ] {
            assert_eq!(reason(&task(1, state, "recorded", 1)), "recorded");
        }
    }

    #[test]
    fn a_passed_task_names_its_pull_request_and_whether_that_has_the_last_commit() {
        let theme = Theme::new(Scheme::Plain, Depth::Exact);
        for (commit, says, step) in [
            ("c0de", "PR #40", "✓PR"),
            ("1a7e", "PR #40 lacks the last commit", "·PR"),
        ] {
            let overview = TaskOverview {
                commit: Some(commit.to_owned()),
                pull_request: Some(pull_request(1)),
                ..task(1, TaskState::Passed, "recorded", 1)
            };
            assert_eq!(reason(&overview), says);
            let steps = Progress::of(&overview).steps(theme, "");
            assert_eq!(steps[3].0, step);
        }
    }

    #[test]
    fn progress_shows_the_agent_the_gates_the_user_and_the_pull_request() {
        let progress = |overview: &TaskOverview| {
            let theme = Theme::new(Scheme::Plain, Depth::Exact);
            let steps = Progress::of(overview).steps(theme, "");
            steps.map(|(step, _)| step).join(" ")
        };
        let error = |previous| TaskOverview {
            previous_state: previous,
            ..task(1, TaskState::Error, "e", 1)
        };

        assert_eq!(
            progress(&task(1, TaskState::Queued, "", 1)),
            "·agent ·gates ·you ·PR"
        );
        assert_eq!(
            progress(&task(1, TaskState::Preparing, "", 1)),
            "▸agent ·gates ·you ·PR"
        );
        assert_eq!(
            progress(&task(1, TaskState::Running, "", 1)),
            "▸agent ·gates ·you ·PR"
        );
        assert_eq!(
            progress(&verifying(1, (1, 2, "a"), 1)),
            "✓agent ▸gates ·you ·PR"
        );
        assert_eq!(
            progress(&task(1, TaskState::Failed, "", 1)),
            "✓agent ✗gates ?you ·PR"
        );
        assert_eq!(
            progress(&error(Some(TaskState::Running))),
            "!agent ·gates ?you ·PR"
        );
        assert_eq!(
            progress(&error(Some(TaskState::Preparing))),
            "!agent ·gates ?you ·PR"
        );
        assert_eq!(progress(&error(None)), "!agent ·gates ?you ·PR");
        assert_eq!(
            progress(&error(Some(TaskState::Verifying))),
            "✓agent !gates ?you ·PR"
        );
        assert_eq!(
            progress(&task(1, TaskState::Passed, "", 1)),
            "✓agent ✓gates -you ·PR"
        );
        assert_eq!(
            progress(&task(1, TaskState::NeedsReview, "", 1)),
            "✓agent ✓gates ?you ·PR"
        );
        let reviewed = |state| TaskOverview {
            previous_state: Some(TaskState::NeedsReview),
            ..task(1, state, "", 1)
        };
        assert_eq!(
            progress(&reviewed(TaskState::Passed)),
            "✓agent ✓gates ✓you ·PR"
        );
        assert_eq!(
            progress(&reviewed(TaskState::Failed)),
            "✓agent ✓gates ✗you ·PR"
        );
    }
}
