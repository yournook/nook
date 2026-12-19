//! What a task looks like: its mark, its age, its title, its reason and how
//! far it is, and the card that draws them.

use std::time::SystemTime;

use nook_core::subscription::TaskOverview;
use nook_core::task::TaskState;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::canvas::Canvas;
use crate::text::{fit, width};
use crate::theme::Theme;

/// How tall a card is.
pub(crate) const CARD_HEIGHT: u16 = 4;

/// The mark of a state. The three states of a task that works share one, and
/// its card says which of them it is. Color is never the only difference.
pub(crate) fn mark(state: TaskState) -> &'static str {
    match state {
        TaskState::Queued => "·",
        TaskState::Cleaned => "-",
        TaskState::NeedsReview => "?",
        TaskState::Preparing | TaskState::Running | TaskState::Verifying => "▸",
        TaskState::Failed => "✗",
        TaskState::Error => "!",
        TaskState::Passed => "✓",
    }
}

/// The style of the mark of a state.
pub(crate) fn mark_style(theme: &Theme, state: TaskState) -> Style {
    match state {
        TaskState::Queued | TaskState::Cleaned => theme.dim,
        TaskState::Preparing | TaskState::Running | TaskState::Verifying => theme.busy,
        TaskState::NeedsReview => theme.waits,
        TaskState::Failed | TaskState::Error => theme.bad,
        TaskState::Passed => theme.good,
    }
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
        TaskState::Running => "the agent works".to_owned(),
        TaskState::Verifying => match &overview.running_check {
            Some(check) => format!("gate {} of {}: {}", check.number, check.total, check.name),
            None => "verifying".to_owned(),
        },
        TaskState::Queued
        | TaskState::NeedsReview
        | TaskState::Passed
        | TaskState::Failed
        | TaskState::Error
        | TaskState::Cleaned => overview.task.reason.clone(),
    }
}

/// How far a task is: the agent, the gates, the user, and the pull request.
/// Each step has a mark.
pub(crate) struct Progress {
    steps: [(&'static str, &'static str); 4],
    /// The step the task is at.
    at: usize,
}

impl Progress {
    pub(crate) fn of(overview: &TaskOverview) -> Self {
        let waiting = [("·", "agent"), ("·", "gates"), ("·", "you"), ("·", "PR")];
        let with = |agent, gates, you, at| Self {
            steps: [
                (agent, "agent"),
                (gates, "gates"),
                (you, "you"),
                ("·", "PR"),
            ],
            at,
        };
        let reviewed = overview.previous_state == Some(TaskState::NeedsReview);
        match overview.task.state {
            TaskState::Queued | TaskState::Cleaned => Self {
                steps: waiting,
                at: 0,
            },
            TaskState::Preparing | TaskState::Running => with("▸", "·", "·", 0),
            TaskState::Verifying => with("✓", "▸", "·", 1),
            TaskState::NeedsReview => with("✓", "✓", "?", 2),
            TaskState::Failed if reviewed => with("✓", "✓", "✗", 2),
            TaskState::Failed => with("✓", "✗", "?", 1),
            TaskState::Error => {
                if overview.previous_state == Some(TaskState::Verifying) {
                    with("✓", "!", "?", 1)
                } else {
                    with("!", "·", "?", 0)
                }
            }
            TaskState::Passed if reviewed => with("✓", "✓", "✓", 2),
            TaskState::Passed => with("✓", "✓", "-", 1),
        }
    }

    /// All the steps, or only the one the task is at if `columns` are too few.
    pub(crate) fn text(&self, columns: usize) -> String {
        let all = self
            .steps
            .iter()
            .map(|(mark, name)| format!("{mark}{name}"))
            .collect::<Vec<_>>()
            .join(" ");
        if width(&all) <= columns {
            return all;
        }
        let (mark, name) = self.steps[self.at];
        fit(&format!("{mark}{name}"), columns)
    }
}

/// The corners and lines of a card.
struct Border {
    top_left: &'static str,
    top_right: &'static str,
    bottom_left: &'static str,
    bottom_right: &'static str,
    horizontal: &'static str,
    vertical: &'static str,
}

const THIN: Border = Border {
    top_left: "╭",
    top_right: "╮",
    bottom_left: "╰",
    bottom_right: "╯",
    horizontal: "─",
    vertical: "│",
};

const THICK: Border = Border {
    top_left: "┏",
    top_right: "┓",
    bottom_left: "┗",
    bottom_right: "┛",
    horizontal: "━",
    vertical: "┃",
};

/// Draws the card of `overview` into `area`, which is as wide as it is told
/// and as tall as [`CARD_HEIGHT`].
pub(crate) fn draw(
    canvas: &mut Canvas<'_>,
    area: Rect,
    overview: &TaskOverview,
    chosen: bool,
    now: SystemTime,
    theme: &Theme,
) {
    let Rect { x, y, width: w, .. } = area;
    if w < 6 {
        return;
    }
    let border = if chosen { &THICK } else { &THIN };
    let line = if chosen { theme.chosen } else { theme.border };
    let state = overview.task.state;
    let right = x + w - 1;
    let between = usize::from(w - 4);

    // The top: the mark and the number, and the age on the right.
    canvas.put(x, y, border.top_left, line);
    canvas.repeat(x + 1, y, border.horizontal, w - 2, line);
    canvas.put(right, y, border.top_right, line);
    canvas.put(x + 2, y, " ", line);
    canvas.put(x + 3, y, mark(state), mark_style(theme, state));
    let number = fit(&overview.task.id.to_string(), between.saturating_sub(4));
    let number_width = width(&number);
    canvas.put(x + 5, y, &number, theme.dim);
    let age = age(overview.state_since, now);
    let age_width = width(&age);
    // The age has a space on each side, and there is a line between the two.
    if 4 + number_width + 1 + age_width + 2 < between {
        let at = right - 2 - u16::try_from(age_width).unwrap_or(0);
        canvas.put(at, y, &age, theme.dim);
        canvas.put(at - 1, y, " ", theme.dim);
        canvas.put(
            at + u16::try_from(age_width).unwrap_or(0),
            y,
            " ",
            theme.dim,
        );
    }
    if 4 + number_width < between {
        canvas.put(x + 4, y, " ", theme.dim);
        canvas.put(
            x + 5 + u16::try_from(number_width).unwrap_or(0),
            y,
            " ",
            theme.dim,
        );
    }

    // The two lines of text.
    let title_style = if chosen { theme.chosen } else { theme.normal };
    for (offset, text, style) in [
        (1, title(overview).to_owned(), title_style),
        (2, reason(overview), theme.normal),
    ] {
        canvas.put(x, y + offset, border.vertical, line);
        canvas.put(right, y + offset, border.vertical, line);
        canvas.put(x + 2, y + offset, &fit(&text, between), style);
    }

    // The bottom, with how far the task is.
    canvas.put(x, y + 3, border.bottom_left, line);
    canvas.repeat(x + 1, y + 3, border.horizontal, w - 2, line);
    canvas.put(right, y + 3, border.bottom_right, line);
    let progress = Progress::of(overview).text(between);
    let progress_width = u16::try_from(width(&progress)).unwrap_or(0);
    canvas.put(x + 1, y + 3, " ", line);
    canvas.put(x + 2, y + 3, &progress, theme.dim);
    canvas.put(x + 2 + progress_width, y + 3, " ", line);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use nook_core::subscription::TaskOverview;
    use nook_core::task::TaskState;

    use super::{Progress, age, reason, title};
    use crate::fixtures::{now, task, verifying};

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
    fn progress_shows_the_agent_the_gates_the_user_and_the_pull_request() {
        let progress = |overview: &TaskOverview| Progress::of(overview).text(100);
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

    #[test]
    fn a_card_that_is_too_narrow_shows_only_the_step_the_task_is_at() {
        let at = |state, columns| Progress::of(&task(1, state, "", 1)).text(columns);

        assert_eq!(at(TaskState::Queued, 21), "·agent");
        assert_eq!(at(TaskState::Running, 21), "▸agent");
        assert_eq!(at(TaskState::Failed, 21), "✗gates");
        assert_eq!(at(TaskState::Passed, 21), "✓gates");
        assert_eq!(at(TaskState::Failed, 22), "✓agent ✗gates ?you ·PR");
        assert_eq!(at(TaskState::Failed, 3), "✗g…");
    }
}
