//! What a task looks like: its mark, its age, its title, its reason and how
//! far it is, and the card that draws them.

use std::time::SystemTime;

pub(crate) use nook_client::text::age;
use nook_client::text::{WAITS_FOR_YOU, quiet};
use nook_core::note::NOTE_LEFT;
use nook_core::pull_request::Readiness;
use nook_core::subscription::TaskOverview;
use nook_core::task::TaskState;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::Group;
use crate::canvas::{Canvas, THICK, THIN};
use crate::motion::Mark;
use crate::number::{NumberHits, Numbered, link, link_in_reason};
use crate::parts::{Look, columns, row_ground};
use crate::talk::is_talking;
use crate::text::{fit, width};
use crate::theme::{Hue, Theme};

/// How tall a card is.
pub(crate) const CARD_HEIGHT: u16 = 4;

/// The narrowest card that shows how far its task is.
const WIDTH_FOR_STEPS: u16 = 27;

/// The mark of a task. The three states of a task that works share one, and
/// its card says which of them it is. Color is never the only difference.
pub(crate) fn mark(overview: &TaskOverview) -> Mark {
    Mark::Still(match overview.task.state {
        TaskState::Queued => "·",
        TaskState::Cleaned | TaskState::Dropped => "-",
        TaskState::NeedsReview => "?",
        // Nook runs nothing for it now.
        TaskState::Verifying if overview.task.waiting_check.is_some() => "·",
        TaskState::Running if overview.task.waits_for_user() => "?",
        TaskState::Preparing | TaskState::Running | TaskState::Verifying => return Mark::Runs,
        TaskState::Failed => "✗",
        TaskState::Error => "!",
        TaskState::Passed if waits_on_pull_request(overview) => "?",
        TaskState::Passed | TaskState::Merged => "✓",
    })
}

/// The color of a task's state.
pub(crate) fn state_hue(overview: &TaskOverview) -> Hue {
    match overview.task.state {
        TaskState::Queued | TaskState::Cleaned | TaskState::Dropped => Hue::Dim,
        TaskState::Running if overview.task.waits_for_user() => Hue::Yellow,
        TaskState::Preparing | TaskState::Running => Hue::Blue,
        TaskState::Verifying => Hue::Cyan,
        TaskState::NeedsReview => Hue::Yellow,
        TaskState::Failed | TaskState::Error => Hue::Red,
        TaskState::Passed if waits_on_pull_request(overview) => Hue::Yellow,
        TaskState::Passed => Hue::Green,
        TaskState::Merged => Hue::Mauve,
    }
}

/// The color of a task: that of its state, or of a conversation with the user in which
/// it is not their turn.
pub(crate) fn hue_of(overview: &TaskOverview) -> Hue {
    if is_talking(overview) && !overview.task.waits_for_user() {
        Hue::Mauve
    } else {
        state_hue(overview)
    }
}

pub(crate) fn needs_you(overview: &TaskOverview) -> bool {
    Group::of(overview) == Some(Group::NeedsYou)
}

/// Whether the verdict of the task is Passed, and its pull request needs the user.
pub(crate) fn waits_on_pull_request(overview: &TaskOverview) -> bool {
    overview.task.state == TaskState::Passed && needs_you(overview)
}

/// The styles of the title and the reason of a task, on a card and in the list.
pub(crate) fn text_styles(theme: Theme, overview: &TaskOverview, chosen: bool) -> [Style; 2] {
    let title = if chosen || needs_you(overview) {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Text)
    };
    let reason = if needs_you(overview) {
        state_hue(overview)
    } else {
        Hue::Dim
    };
    [title, theme.fg(reason)]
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

/// What the task is doing, or why it is where it is, as of `now`.
pub(crate) fn reason(overview: &TaskOverview, now: SystemTime) -> String {
    reason_naming(overview, now, true)
}

/// The [`reason`], with the number of the pull request in it only if `names_pull_request`.
/// A card leaves it out where its steps show it.
fn reason_naming(overview: &TaskOverview, now: SystemTime, names_pull_request: bool) -> String {
    let quiet = || quiet_end(overview, now);
    match overview.task.state {
        TaskState::Preparing => "setup".to_owned(),
        TaskState::Running if overview.task.waits_for_user() => WAITS_FOR_YOU.to_owned(),
        TaskState::Running if overview.interactive => format!("talking with you{}", quiet()),
        TaskState::Running => format!("the agent works{}", quiet()),
        TaskState::Verifying => match (&overview.task.waiting_check, &overview.running_check) {
            (Some(waiting), _) => waiting.to_string(),
            (None, Some(check)) => format!(
                "gate {} of {}: {}{}",
                check.number,
                check.total,
                check.name,
                quiet()
            ),
            (None, None) => "verifying".to_owned(),
        },
        TaskState::NeedsReview => match &overview.note {
            Some(note) => note_first(note, &overview.task.reason),
            None => overview.task.reason.clone(),
        },
        // Why it stopped comes first. The details have the note.
        TaskState::Failed | TaskState::Error if overview.note.is_some() => {
            format!("note · {}", overview.task.reason)
        }
        TaskState::Queued
        | TaskState::Failed
        | TaskState::Error
        | TaskState::Cleaned
        | TaskState::Dropped
        | TaskState::Merged => overview.task.reason.clone(),
        TaskState::Passed => passed_reason(overview, now, names_pull_request),
    }
}

/// How many cells of a reason that is cut are worth to be shown before how long it has
/// been quiet: `gate 2 of 4…`. Less of it says nothing, so it goes.
const SHORTEST_BEFORE_QUIET: usize = 12;

/// What follows the reason of a task that has printed nothing for a while, such as
/// ` · quiet 4m`, and nothing for any other.
fn quiet_end(overview: &TaskOverview, now: SystemTime) -> String {
    quiet(&overview.task, now).map_or_else(String::new, |quiet| format!(" · {quiet}"))
}

/// The [`reason`] in at most `room` columns, with the number of the pull request only if
/// `names_pull_request`. The name of a gate is cut first, because how long it has been
/// quiet or the task that it waits for is at the end.
pub(crate) fn fit_reason(
    overview: &TaskOverview,
    now: SystemTime,
    room: usize,
    names_pull_request: bool,
) -> String {
    let reason = reason_naming(overview, now, names_pull_request);
    let waiting = overview.task.waiting_check.as_deref();
    let Some((name, rest)) = waiting.and_then(|waiting| {
        let rest = reason.strip_prefix(&waiting.name)?;
        Some((&waiting.name, rest))
    }) else {
        let quiet = quiet_end(overview, now);
        let Some(text) = reason.strip_suffix(&quiet) else {
            return fit(&reason, room);
        };
        let before = room.saturating_sub(width(&quiet));
        if !quiet.is_empty() && width(text) > before && before < SHORTEST_BEFORE_QUIET {
            return fit(quiet.trim_start_matches(" · "), room);
        }
        return format!("{}{quiet}", fit(text, before));
    };
    let name = fit(name, room.saturating_sub(width(rest)));
    fit(format!("{name}{rest}").trim_start(), room)
}

/// Why a task with the `note` needs the user. The note is at the end of `reason`, where a
/// card has no room for it, so it goes to the beginning, before what else was found.
fn note_first(note: &str, reason: &str) -> String {
    let other = reason.split(NOTE_LEFT).next().unwrap_or_default();
    let other = other.trim_end_matches(", ");
    // Nothing but the note was found.
    if other.is_empty() || other.ends_with(" but ") {
        format!("note: {note}")
    } else {
        format!("note: {note} · {other}")
    }
}

/// What a Passed task says about its pull request, or why it has none.
fn passed_reason(overview: &TaskOverview, now: SystemTime, names_pull_request: bool) -> String {
    let Some(open) = &overview.pull_request else {
        return match &overview.push_failed {
            Some(failed) => format!("no PR: {}", failed.detail),
            None => overview.task.reason.clone(),
        };
    };
    let name = if names_pull_request {
        format!("PR #{}", open.number)
    } else {
        "PR".to_owned()
    };
    let mut text = match overview.pull_request_readiness() {
        Readiness::NeedsYou(problems) if changed_nothing(overview) => {
            format!("the agent changed nothing, {name} {}", problems[0])
        }
        Readiness::NeedsYou(problems) => format!("{name} {}", problems[0]),
        Readiness::Open(how) if names_pull_request => format!("{name} {how}"),
        Readiness::Open(how) => how.to_string(),
        // It lacks the last commit.
        Readiness::NotPushed | Readiness::Merged => {
            let why = overview.push_failed.as_ref();
            let why = why.map_or_else(String::new, |failed| format!(": {}", failed.detail));
            format!("{name} lacks the last commit{why}")
        }
    };
    if let Some(unreachable) = &overview.pull_request_unreachable {
        let ago = age(unreachable.last_answer, now);
        text = format!("{text}, as of {ago} ago");
    }
    text
}

/// Whether nothing is wrong with the pull request of the task, but it has commits that Nook
/// did not push and does not merge.
pub(crate) fn has_other_commits(overview: &TaskOverview) -> bool {
    matches!(
        overview.pull_request_readiness(),
        Readiness::Open(open) if open.has_other_commits()
    )
}

/// Whether the agent was to fix the Passed task and changed nothing.
fn changed_nothing(overview: &TaskOverview) -> bool {
    overview.previous_state == Some(TaskState::Running) && !overview.interactive
}

/// How far a task is: the agent, the gates, the user, and the pull request.
/// Each step has a mark.
pub(crate) struct Progress {
    steps: [(Mark, &'static str); 4],
    /// Whether a rule of GitHub or a commit that Nook did not push stops the merge of the
    /// pull request.
    is_stopped: bool,
    /// The number of the pull request of the task, if it has one.
    number: Option<u64>,
}

impl Progress {
    pub(crate) fn of(overview: &TaskOverview) -> Self {
        let (pull_request, is_stopped) = match overview.pull_request_readiness() {
            Readiness::Merged => ("✓", false),
            Readiness::NeedsYou(_) => ("?", false),
            Readiness::Open(open) if open.waits() => ("▸", false),
            Readiness::Open(open) if open.can_be_merged() => ("✓", false),
            Readiness::Open(_) => ("·", true),
            Readiness::NotPushed => ("·", false),
        };
        let steps = |agent, gates, you| Self {
            steps: [
                (agent, "agent"),
                (gates, "gates"),
                (Mark::Still(you), "you"),
                (Mark::Still(pull_request), "PR"),
            ],
            is_stopped,
            number: overview.pull_request.as_ref().map(|open| open.number),
        };
        let with = |agent, gates, you| steps(Mark::Still(agent), Mark::Still(gates), you);
        let gates = match overview.checks_passed {
            Some(true) => "✓",
            Some(false) => "✗",
            None => "-",
        };
        let reviewed = overview.previous_state == Some(TaskState::NeedsReview);
        match overview.task.state {
            TaskState::Queued | TaskState::Cleaned | TaskState::Dropped => with("·", "·", "·"),
            TaskState::Preparing | TaskState::Running => {
                steps(mark(overview), Mark::Still("·"), "·")
            }
            TaskState::Verifying => steps(Mark::Still("✓"), mark(overview), "·"),
            TaskState::NeedsReview => with("✓", gates, "?"),
            TaskState::Failed if reviewed => with("✓", gates, "✗"),
            TaskState::Failed => with("✓", "✗", "?"),
            TaskState::Error if overview.previous_state == Some(TaskState::Verifying) => {
                with("✓", "!", "?")
            }
            TaskState::Error => with("!", "·", "?"),
            TaskState::Passed | TaskState::Merged if reviewed => with("✓", gates, "✓"),
            TaskState::Passed | TaskState::Merged => with("✓", gates, "-"),
        }
    }

    /// The steps as they are drawn, with `between` after the mark.
    pub(crate) fn steps(&self, look: Look, between: &str) -> [(String, Style); 4] {
        let theme = look.theme;
        let mut steps = self.steps.map(|(mark, name)| {
            let style = match mark {
                Mark::Still("✓") => theme.fg(Hue::Green),
                Mark::Still("✗" | "!") => theme.bold(Hue::Red),
                Mark::Still("?") => theme.bold(Hue::Yellow),
                Mark::Runs => theme.bold(Hue::Blue),
                Mark::Still("▸") => theme.fg(Hue::Blue),
                Mark::Still(_) => theme.fg(Hue::Dim),
            };
            let mark = look.motion.symbol(mark);
            (format!("{mark}{between}{name}"), style)
        });
        if self.is_stopped {
            steps[3].1 = theme.fg(Hue::Yellow);
        }
        steps
    }

    /// The number of the pull request as the last step shows it after its name.
    pub(crate) fn number(&self) -> Option<String> {
        self.number.map(|number| format!(" #{number}"))
    }
}

/// The issue of the task and how often it ran, as the top line of its card shows them after
/// the number of the task. `has_room` says whether they fit, with the age at their right or
/// without it. The user looks for a task by its issue, so its number goes last. The word
/// `issue` goes before the run does, and the age after it. Without the run, the line is that
/// of a task that ran once.
fn labels(overview: &TaskOverview, has_room: impl Fn(&[String], bool) -> bool) -> Vec<String> {
    let short = overview.issue.as_ref().map(|it| format!("#{}", it.number));
    let long = short.as_ref().map(|short| format!("issue {short}"));
    let run = (overview.runs > 1).then(|| format!("run {}", overview.runs));
    let ways = [
        ([&long, &run], true),
        ([&short, &run], true),
        ([&long, &None], true),
        ([&short, &None], false),
    ];
    ways.into_iter()
        .map(|(way, with_age)| (way.into_iter().flatten().cloned().collect(), with_age))
        .find_map(|(way, with_age): (Vec<_>, _)| has_room(&way, with_age).then_some(way))
        .unwrap_or_default()
}

/// Draws the card of `overview` into `area`, which is as wide as it is told
/// and as tall as [`CARD_HEIGHT`]. Returns the numbers on it that can be clicked.
pub(crate) fn draw(
    canvas: &mut Canvas<'_>,
    area: Rect,
    overview: &TaskOverview,
    chosen: bool,
    now: SystemTime,
    look: Look,
) -> NumberHits {
    let mut numbers = NumberHits::new();
    let Rect { x, y, width: w, .. } = area;
    if w < 6 {
        return numbers;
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

    // The top: the mark, the number, the issue, the run, and the age on the right.
    let mark = look.motion.symbol(mark(overview));
    canvas.put(x + 2, y, &format!(" {mark} "), theme.bold(hue));
    let number = fit(&overview.task.id.to_string(), between.saturating_sub(4));
    let age = format!(" {} ", age(overview.state_since, now));
    // There is a line between any two of them.
    let has_room = |labels: &[String], with_age: bool| {
        let labels: usize = labels.iter().map(|label| 3 + width(label)).sum();
        let age = if with_age { 1 + width(&age) } else { 0 };
        4 + width(&number) + labels + age < between
    };
    let labels = labels(overview, has_room);
    let mut end = x + 5 + canvas.put(x + 5, y, &number, dim);
    for label in &labels {
        canvas.put(end, y, " ", dim);
        // The line of the border stays in the cell between the two spaces.
        end += 2;
        let used = canvas.put(end, y, &format!(" {label}"), dim);
        // Only the label of the issue has its number.
        if let Some(number) = Numbered::issue_of(overview) {
            link(canvas, look, (end + 1, y, label), &number, &mut numbers);
        }
        end += used;
    }
    if has_room(&labels, false) {
        canvas.put(end, y, " ", dim);
    }
    if has_room(&labels, true) {
        canvas.put(right - 1 - columns(&age), y, &age, dim);
    }

    let progress = (w >= WIDTH_FOR_STEPS).then(|| Progress::of(overview));
    // The number of the pull request is in the steps if they have room for it, and then
    // only there.
    let number = progress.as_ref().and_then(Progress::number);
    let number =
        number.filter(|number| usize::from(w) >= usize::from(WIDTH_FOR_STEPS) + width(number));
    let styles = text_styles(theme, overview, chosen);
    let texts = [
        fit(title(overview), between),
        fit_reason(overview, now, between, number.is_none()),
    ];
    for ((text, style), y) in texts.iter().zip(styles).zip(y + 1..) {
        canvas.put(x + 2, y, text, style);
    }
    if number.is_none() {
        let reason = (x + 2, y + 2, texts[1].as_str());
        link_in_reason(canvas, look, reason, overview, &mut numbers);
    }

    if let Some(progress) = progress {
        let mut steps = progress.steps(look, "");
        if let Some(number) = &number {
            steps[3].0.push_str(number);
        }
        let mut at = x + 1;
        for (step, style) in steps {
            at += canvas.put(at, y + 3, " ", style);
            let used = canvas.put(at, y + 3, &step, style);
            // Only the last step can have a number.
            if let Some(number) = Numbered::pull_request_of(overview) {
                link(canvas, look, (at, y + 3, &step), &number, &mut numbers);
            }
            at += used;
        }
        canvas.put(at, y + 3, " ", dim);
    }
    numbers
}

#[cfg(test)]
mod tests {
    use nook_core::event::{PullRequest, PushFailed};
    use nook_core::issue::Issue;
    use nook_core::subscription::TaskOverview;
    use nook_core::task::TaskState;

    use nook_core::pull_request::{
        Mergeability, PullRequestCheckOutcome, PullRequestState, PullRequestStatus, ReviewVerdict,
        Rules,
    };
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    use super::{
        CARD_HEIGHT, Progress, draw, fit_reason, hue_of, mark, reason, state_hue, title,
        waits_on_pull_request,
    };
    use crate::app::Group;
    use crate::canvas::Canvas;
    use crate::fixtures::*;
    use crate::motion::{Mark, Motion};
    use crate::parts::Look;
    use crate::text::width;
    use crate::theme::{Depth, Hue, Scheme, Theme};

    #[test]
    fn a_task_that_runs_says_how_long_it_is_quiet() {
        let said = |overview, seconds| reason(&quiet_for(overview, seconds), now());
        let agent = || task(1, TaskState::Running, "ready", 600);
        let talk = || TaskOverview {
            interactive: true,
            ..agent()
        };
        assert_eq!(said(agent(), 59), "the agent works");
        assert_eq!(said(agent(), 60), "the agent works · quiet 1m");
        assert_eq!(said(agent(), 299), "the agent works · quiet 4m");
        assert_eq!(said(talk(), 240), "talking with you · quiet 4m");
        let gate = said(verifying(1, (2, 4, "lint"), 600), 240);
        assert_eq!(gate, "gate 2 of 4: lint · quiet 4m");

        // It still works.
        let quiet = quiet_for(talk(), 240);
        assert_eq!(mark(&quiet), Mark::Runs);
        assert_eq!(hue_of(&quiet), Hue::Mauve);
        assert_eq!(Group::of(&quiet), Some(Group::Working));
        assert_eq!(
            card(&quiet_for(agent(), 240), 33)[2..],
            [
                "│ the agent works · quiet 4m    │",
                "╰ ▸agent ·gates ·you ·PR ───────╯",
            ]
        );
    }

    #[test]
    fn the_name_of_a_gate_is_cut_before_how_long_it_is_quiet() {
        let gate = quiet_for(verifying(1, (2, 4, "integration"), 600), 240);
        let fitted = |room| fit_reason(&gate, now(), room, true);
        assert_eq!(fitted(35), "gate 2 of 4: integration · quiet 4m");
        assert_eq!(fitted(34), "gate 2 of 4: integrati… · quiet 4m");
        assert_eq!(fitted(23), "gate 2 of 4… · quiet 4m");
        assert_eq!(fitted(22), "quiet 4m");
        let agent = quiet_for(task(1, TaskState::Running, "ready", 600), 240);
        let fitted = |room| fit_reason(&agent, now(), room, true);
        assert_eq!(fitted(26), "the agent works · quiet 4m");
        assert_eq!(fitted(25), "the agent wor… · quiet 4m");
        assert_eq!(fitted(16), "quiet 4m");
        for (language, name) in LANGUAGES {
            let gate = quiet_for(verifying(1, (2, 4, name), 600), 240);
            for room in 0..60 {
                let text = fit_reason(&gate, now(), room, true);
                assert!(width(&text) <= room, "{language}, {room}: {text}");
                let is_whole = text.ends_with("quiet 4m");
                assert_eq!(is_whole, room >= 8, "{language}, {room}: {text}");
            }
        }
    }

    #[test]
    fn a_task_whose_agent_waits_needs_the_user_and_says_so() {
        let overview = waits_for_the_user(1);
        assert_eq!(overview.task.state, TaskState::Running);
        assert_eq!(Group::of(&overview), Some(Group::NeedsYou));
        assert_eq!(mark(&overview), Mark::Still("?"));
        assert_eq!(state_hue(&overview), Hue::Yellow);
        assert_eq!(hue_of(&overview), Hue::Yellow);
        assert_eq!(
            card(&overview, 33),
            [
                "╭─ ? 1 ─────────────────── 10m ─╮",
                "│ Task number 1                 │",
                "│ waits for you                 │",
                "╰ ?agent ·gates ·you ·PR ───────╯",
            ]
        );
    }

    #[test]
    fn a_note_is_the_first_thing_that_a_card_says_until_the_task_is_decided() {
        let said = |state, text: &str| {
            let overview = TaskOverview {
                note: Some("the docs are wrong".to_owned()),
                ..task(7, state, text, 1)
            };
            reason(&overview, now())
        };
        let left = "the agent left a note: the docs are wrong";
        for (text, expected) in [
            (
                format!("every check passed, but {left}"),
                "note: the docs are wrong",
            ),
            (left.to_owned(), "note: the docs are wrong"),
            (
                format!("every check passed, but the tests are protected, {left}"),
                "note: the docs are wrong · every check passed, but the tests are protected",
            ),
            (
                format!("nothing was checked, {left}, {left}"),
                "note: the docs are wrong · nothing was checked",
            ),
        ] {
            assert_eq!(said(TaskState::NeedsReview, &text), expected);
        }
        for state in [TaskState::Failed, TaskState::Error] {
            assert_eq!(said(state, "exit code 1"), "note · exit code 1");
        }
        // It works, or nobody has to do anything.
        assert_eq!(said(TaskState::Running, "ready"), "the agent works");
        for state in [TaskState::Queued, TaskState::Dropped, TaskState::Cleaned] {
            assert_eq!(said(state, "why"), "why");
        }
        let without = task(7, TaskState::Failed, "exit code 1", 1);
        assert_eq!(reason(&without, now()), "exit code 1");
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
        let reason_of = |state| reason(&task(1, state, "recorded", 1), now());

        assert_eq!(reason_of(TaskState::Preparing), "setup");
        assert_eq!(reason_of(TaskState::Running), "the agent works");
        assert_eq!(
            reason(&verifying(1, (2, 4, "lint"), 1), now()),
            "gate 2 of 4: lint"
        );
        assert_eq!(
            reason(&task(1, TaskState::Verifying, "recorded", 1), now()),
            "verifying"
        );
    }

    #[test]
    fn a_task_whose_gate_waits_stands_still_and_says_for_which_task() {
        let here = waiting(21, "mutants", None, 1);
        assert_eq!(reason(&here, now()), "mutants waits for task 19");
        assert_eq!(mark(&here), Mark::Still("·"));
        assert_eq!(steps(&here), "✓agent ·gates ·you ·PR");

        let elsewhere = waiting(21, "mutants", Some("web"), 1);
        let said = reason(&elsewhere, now());
        assert_eq!(said, "mutants waits for task 19 of web");
    }

    #[test]
    fn the_name_of_a_gate_that_waits_is_cut_before_the_task_that_it_waits_for() {
        let fitted = |of, room| fit_reason(&waiting(21, "mutants", of, 1), now(), room, true);
        assert_eq!(fitted(None, 25), "mutants waits for task 19");
        assert_eq!(fitted(None, 24), "mutan… waits for task 19");
        assert_eq!(fitted(None, 19), "… waits for task 19");
        assert_eq!(fitted(None, 18), "waits for task 19");
        assert_eq!(fitted(None, 16), "waits for task …");
        let web = Some("web");
        assert_eq!(fitted(web, 32), "mutants waits for task 19 of web");
        assert_eq!(fitted(web, 31), "mutan… waits for task 19 of web");
        assert_eq!(fitted(web, 22), "waits for task 19 of …");

        for (language, name) in LANGUAGES {
            for room in 0..60 {
                let text = fit_reason(&waiting(21, name, None, 1), now(), room, true);
                assert!(width(&text) <= room, "{language}, {room}: {text}");
                let is_whole = text.ends_with("waits for task 19");
                assert_eq!(is_whole, room >= 17, "{language}, {room}: {text}");
            }
        }
        let hostile = waiting(21, "a\u{1b}[31m\u{202e}b", None, 1);
        let text = fit_reason(&hostile, now(), 60, true);
        assert_eq!(text, r"a\u{1b}[31m\u{202e}b waits for task 19");
        let other = task(1, TaskState::Error, "agent: exit code 1", 1);
        assert_eq!(fit_reason(&other, now(), 8, true), "agent: …");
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
            assert_eq!(reason(&task(1, state, "recorded", 1), now()), "recorded");
        }
    }

    #[test]
    fn a_task_that_could_not_be_pushed_says_why_and_stays_ready() {
        let failed = PushFailed {
            commit: "1a7e".to_owned(),
            detail: "no remote".to_owned(),
        };
        for (open, says) in [
            (None, "no PR: no remote"),
            (
                Some(pull_request(1)),
                "PR #40 lacks the last commit: no remote",
            ),
        ] {
            let overview = TaskOverview {
                commit: Some("1a7e".to_owned()),
                pull_request: open,
                push_failed: Some(failed.clone()),
                ..task(1, TaskState::Passed, "recorded", 1)
            };
            assert_eq!(reason(&overview, now()), says);
            assert_eq!(Group::of(&overview), Some(Group::Ready));
        }
    }

    #[test]
    fn a_passed_task_names_its_pull_request_and_whether_that_has_the_last_commit() {
        // GitHub was not asked yet.
        for (commit, says, step) in [
            ("c0de", "PR #40 ▸ waits for GitHub", "▸PR"),
            ("1a7e", "PR #40 lacks the last commit", "·PR"),
        ] {
            let overview = TaskOverview {
                commit: Some(commit.to_owned()),
                pull_request: Some(pull_request(1)),
                ..task(1, TaskState::Passed, "recorded", 1)
            };
            assert_eq!(reason(&overview, now()), says);
            let steps = Progress::of(&overview).steps(still(Scheme::Plain), "");
            assert_eq!(steps[3].0, step);
        }
    }

    #[test]
    fn progress_shows_the_agent_the_gates_the_user_and_the_pull_request() {
        let progress = steps;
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
    }

    #[test]
    fn a_gate_that_did_not_pass_is_not_ticked_whatever_the_user_decides() {
        for (checks_passed, gates) in [(Some(true), "✓"), (Some(false), "✗"), (None, "-")] {
            let after = |previous, state| {
                steps(&TaskOverview {
                    previous_state: Some(previous),
                    checks_passed,
                    ..task(1, state, "", 1)
                })
            };
            let review = TaskState::NeedsReview;
            for (previous, state, you) in [
                (TaskState::Verifying, review, "?"),
                (review, TaskState::Passed, "✓"),
                (review, TaskState::Failed, "✗"),
            ] {
                let says = format!("✓agent {gates}gates {you}you ·PR");
                assert_eq!(after(previous, state), says, "{state}");
            }
        }
    }

    /// How things look while the motion is off.
    fn still(scheme: Scheme) -> Look {
        Look {
            theme: Theme::new(scheme, Depth::Exact),
            pointer: None,
            motion: Motion {
                now: now(),
                is_on: false,
            },
        }
    }

    /// The top line of a card that is `w` cells wide.
    fn top(overview: &TaskOverview, w: u16, chosen: bool) -> String {
        let area = Rect::new(0, 0, w, CARD_HEIGHT);
        let mut buffer = Buffer::empty(area);
        let look = still(Scheme::Plain);
        let mut canvas = Canvas::new(&mut buffer);
        draw(&mut canvas, area, overview, chosen, now(), look);
        (0..w).map(|x| buffer[(x, 0)].symbol()).collect()
    }

    #[test]
    fn a_card_is_drawn_if_it_is_at_least_6_columns_wide() {
        for w in 0..=5 {
            assert_eq!(top(&running(Some(176)), w, false).trim(), "", "{w}");
        }
        assert_eq!(top(&running(Some(176)), 6, false), "╭─ ▸ ╮");
    }

    /// Task 4, which has been running for 3 minutes.
    fn running(issue: Option<u64>) -> TaskOverview {
        TaskOverview {
            issue: issue.map(|number| Issue {
                number,
                ..crate::fixtures::issue(52)
            }),
            ..task(4, TaskState::Running, "", 180)
        }
    }

    #[test]
    fn a_card_shows_the_issue_as_long_as_there_is_room() {
        let overview = running(Some(176));
        for (w, expected) in [
            (40, "╭─ ▸ 4 ─ issue #176 ────────────── 3m ─╮"),
            (28, "╭─ ▸ 4 ─ issue #176 ── 3m ─╮"),
            (27, "╭─ ▸ 4 ─ #176 ─────── 3m ─╮"),
            (22, "╭─ ▸ 4 ─ #176 ── 3m ─╮"),
            // The age goes before the issue does.
            (21, "╭─ ▸ 4 ─ #176 ──────╮"),
            (17, "╭─ ▸ 4 ─ #176 ──╮"),
            (16, "╭─ ▸ 4 ─── 3m ─╮"),
        ] {
            assert_eq!(top(&overview, w, false), expected, "{w}");
        }
    }

    #[test]
    fn the_line_between_the_numbers_is_that_of_the_border() {
        let overview = running(Some(176));
        for (w, expected) in [
            (40, "┏━ ▸ 4 ━ issue #176 ━━━━━━━━━━━━━━ 3m ━┓"),
            (22, "┏━ ▸ 4 ━ #176 ━━ 3m ━┓"),
            (17, "┏━ ▸ 4 ━ #176 ━━┓"),
            (16, "┏━ ▸ 4 ━━━ 3m ━┓"),
        ] {
            assert_eq!(top(&overview, w, true), expected, "{w}");
        }
    }

    #[test]
    fn a_card_without_an_issue_shows_the_number_and_the_age() {
        for (w, expected) in [
            (40, "╭─ ▸ 4 ─────────────────────────── 3m ─╮"),
            (15, "╭─ ▸ 4 ── 3m ─╮"),
            (14, "╭─ ▸ 4 ──────╮"),
            (10, "╭─ ▸ 4 ──╮"),
            (9, "╭─ ▸ 4──╮"),
        ] {
            assert_eq!(top(&running(None), w, false), expected, "{w}");
        }
    }

    /// The columns are 20, 28, and 33 cells wide. Without the run, the lines are those of
    /// [`a_card_shows_the_issue_as_long_as_there_is_room`].
    #[test]
    fn a_card_says_how_often_the_task_ran_as_long_as_there_is_room() {
        let overview = TaskOverview {
            runs: 2,
            ..running(Some(176))
        };
        for (w, expected) in [
            (38, "╭─ ▸ 4 ─ issue #176 ─ run 2 ──── 3m ─╮"),
            (36, "╭─ ▸ 4 ─ issue #176 ─ run 2 ── 3m ─╮"),
            // The word goes before the run does.
            (35, "╭─ ▸ 4 ─ #176 ─ run 2 ─────── 3m ─╮"),
            (33, "╭─ ▸ 4 ─ #176 ─ run 2 ───── 3m ─╮"),
            (30, "╭─ ▸ 4 ─ #176 ─ run 2 ── 3m ─╮"),
            // The run goes before the age and the issue do.
            (29, "╭─ ▸ 4 ─ issue #176 ─── 3m ─╮"),
            (28, "╭─ ▸ 4 ─ issue #176 ── 3m ─╮"),
            (27, "╭─ ▸ 4 ─ #176 ─────── 3m ─╮"),
            (20, "╭─ ▸ 4 ─ #176 ─────╮"),
            (16, "╭─ ▸ 4 ─── 3m ─╮"),
            (9, "╭─ ▸ 4──╮"),
        ] {
            assert_eq!(top(&overview, w, false), expected, "{w}");
        }
    }

    #[test]
    fn a_card_without_an_issue_says_how_often_the_task_ran() {
        let overview = TaskOverview {
            runs: 2,
            ..running(None)
        };
        for (w, expected) in [
            (33, "╭─ ▸ 4 ─ run 2 ──────────── 3m ─╮"),
            (28, "╭─ ▸ 4 ─ run 2 ─────── 3m ─╮"),
            (23, "╭─ ▸ 4 ─ run 2 ── 3m ─╮"),
            (22, "╭─ ▸ 4 ───────── 3m ─╮"),
            (20, "╭─ ▸ 4 ─────── 3m ─╮"),
            (14, "╭─ ▸ 4 ──────╮"),
        ] {
            assert_eq!(top(&overview, w, false), expected, "{w}");
        }
        let often = TaskOverview {
            runs: 12,
            ..overview
        };
        assert_eq!(top(&often, 24, false), "╭─ ▸ 4 ─ run 12 ── 3m ─╮");
        assert_eq!(top(&often, 23, false), "╭─ ▸ 4 ────────── 3m ─╮");
    }

    #[test]
    fn the_line_before_the_run_is_that_of_the_border() {
        let with = |issue| TaskOverview {
            runs: 2,
            ..running(issue)
        };
        for (issue, w, expected) in [
            (Some(176), 38, "┏━ ▸ 4 ━ issue #176 ━ run 2 ━━━━ 3m ━┓"),
            (Some(176), 30, "┏━ ▸ 4 ━ #176 ━ run 2 ━━ 3m ━┓"),
            (Some(176), 20, "┏━ ▸ 4 ━ #176 ━━━━━┓"),
            (None, 28, "┏━ ▸ 4 ━ run 2 ━━━━━━━ 3m ━┓"),
            (None, 23, "┏━ ▸ 4 ━ run 2 ━━ 3m ━┓"),
            (None, 20, "┏━ ▸ 4 ━━━━━━━ 3m ━┓"),
        ] {
            assert_eq!(top(&with(issue), w, true), expected, "{w}");
        }
    }

    /// The steps of a task as text.
    fn steps(overview: &TaskOverview) -> String {
        let steps = Progress::of(overview).steps(still(Scheme::Plain), "");
        steps.map(|(step, _)| step).join(" ")
    }

    #[test]
    fn each_problem_of_a_pull_request_makes_a_passed_task_need_the_user() {
        use PullRequestCheckOutcome::{Failed, RunningAgain};
        use ReviewVerdict::ChangesRequested;
        let look = still(Scheme::Dark);
        let theme = look.theme;
        let cases = [
            (
                with_review(github(), "mika", ChangesRequested, false),
                "PR #40 changes requested",
            ),
            (
                with_check(github(), "test", Failed),
                "PR #40 CI failed: test",
            ),
            (
                with_check(with_check(github(), "build", Failed), "test", RunningAgain),
                "PR #40 CI failed: build, test",
            ),
            (conflicting(github(), None), "PR #40 conflicts with main"),
            (
                in_state(github(), PullRequestState::Closed),
                "PR #40 was closed without a merge",
            ),
            (
                in_state(github(), PullRequestState::Merged),
                "PR #40 was merged, but the task is open",
            ),
        ];
        for (status, says) in cases {
            let overview = with_status(1, status, 60);

            // The verdict of the task does not change.
            assert_eq!(overview.task.state, TaskState::Passed);
            assert_eq!(reason(&overview, now()), says);
            assert_eq!(mark(&overview), Mark::Still("?"), "{says}");
            assert_eq!(state_hue(&overview), Hue::Yellow, "{says}");
            assert!(waits_on_pull_request(&overview), "{says}");
            assert_eq!(Group::of(&overview), Some(Group::NeedsYou), "{says}");
            // The gates and the user stay as they were. Only the pull request asks.
            assert_eq!(steps(&overview), "✓agent ✓gates -you ?PR", "{says}");
            let styles = Progress::of(&overview).steps(look, "");
            assert_eq!(styles[3].1, theme.bold(Hue::Yellow));
            assert_eq!(styles[2].1, theme.fg(Hue::Dim));
        }
    }

    #[test]
    fn a_pull_request_that_needs_nothing_says_whether_it_can_be_merged_and_leaves_the_task_ready() {
        use PullRequestCheckOutcome::{Passed, Running};
        use ReviewVerdict::{Approved, ChangesRequested};
        let look = still(Scheme::Dark);
        let theme = look.theme;
        let passed = || with_check(github(), "test", Passed);
        let draft = |mut status: PullRequestStatus| {
            status.is_draft = true;
            status
        };
        let ruled = |rules| PullRequestStatus { rules, ..passed() };
        // Right after a push, GitHub has not registered the checks of the commit yet.
        let pushed = PullRequestStatus {
            checks_registered: false,
            mergeability: Mergeability::Unknown,
            rules: Rules::Unknown,
            ..github()
        };
        let cases = [
            (
                with_check(github(), "lint", Running),
                "PR #40 ▸ checks run",
                "▸PR",
                Hue::Blue,
            ),
            (pushed, "PR #40 ▸ waits for GitHub", "▸PR", Hue::Blue),
            (passed(), "PR #40 ✓ ready to merge", "✓PR", Hue::Green),
            (github(), "PR #40 ✓ ready to merge", "✓PR", Hue::Green),
            (
                draft(passed()),
                "PR #40 ✓ checks passed, draft",
                "·PR",
                Hue::Yellow,
            ),
            (
                ruled(Rules::NeedsApproval),
                "PR #40 ✓ checks passed, needs an approval",
                "·PR",
                Hue::Yellow,
            ),
            (
                ruled(Rules::Behind),
                "PR #40 ✓ checks passed, behind main",
                "·PR",
                Hue::Yellow,
            ),
            // It has no checks that could have passed.
            (draft(github()), "PR #40 draft", "·PR", Hue::Yellow),
            (
                with_review(passed(), "mika", Approved, false),
                "PR #40 ✓ ready to merge",
                "✓PR",
                Hue::Green,
            ),
            // Changes that the agent has answered no longer count.
            (
                with_review(passed(), "mika", ChangesRequested, true),
                "PR #40 ✓ ready to merge",
                "✓PR",
                Hue::Green,
            ),
            // Somebody else pushed to it, so GitHub may merge it but Nook does not.
            (
                other_commits(),
                "PR #40 has other commits, ✓ checks passed",
                "·PR",
                Hue::Yellow,
            ),
            (
                with_check(other_commits(), "lint", Running),
                "PR #40 has other commits, ▸ checks run",
                "▸PR",
                Hue::Blue,
            ),
        ];
        for (status, says, step, hue) in cases {
            let overview = with_status(1, status, 60);

            assert_eq!(reason(&overview, now()), says);
            assert_eq!(mark(&overview), Mark::Still("✓"), "{says}");
            assert_eq!(state_hue(&overview), Hue::Green, "{says}");
            assert_eq!(Group::of(&overview), Some(Group::Ready), "{says}");
            assert_eq!(steps(&overview), format!("✓agent ✓gates -you {step}"));
            let styles = Progress::of(&overview).steps(look, "");
            assert_eq!(styles[3].1, theme.fg(hue), "{says}");
        }
    }

    #[test]
    fn a_pull_request_without_a_mark_of_its_own_says_why_in_words() {
        let look = still(Scheme::Dark);
        let theme = look.theme;
        let none = TaskOverview {
            previous_state: Some(TaskState::Verifying),
            ..task(1, TaskState::Passed, "every check passed", 60)
        };
        let lacks = TaskOverview {
            commit: Some("1a7e".to_owned()),
            ..with_status(1, github(), 60)
        };
        let draft = with_status(
            1,
            PullRequestStatus {
                is_draft: true,
                ..github()
            },
            60,
        );
        for (overview, says, hue) in [
            (&none, "every check passed", Hue::Dim),
            (&lacks, "PR #40 lacks the last commit", Hue::Dim),
            (&draft, "PR #40 draft", Hue::Yellow),
        ] {
            assert_eq!(steps(overview), "✓agent ✓gates -you ·PR");
            assert_eq!(reason(overview, now()), says);
            let styles = Progress::of(overview).steps(look, "");
            assert_eq!(styles[3].1, theme.fg(hue), "{says}");
        }
    }

    #[test]
    fn the_checks_have_not_passed_while_github_has_not_answered_for_the_last_commit() {
        let passed = with_check(github(), "test", PullRequestCheckOutcome::Passed);
        let unregistered = PullRequestStatus {
            checks_registered: false,
            ..github()
        };
        let undecided = PullRequestStatus {
            mergeability: Mergeability::Unknown,
            ..passed
        };
        for status in [unregistered, undecided] {
            let overview = with_status(1, status, 60);
            let said = reason(&overview, now());
            assert_eq!(said, "PR #40 ▸ waits for GitHub");
            assert!(!said.contains("passed") && !said.contains('✓'), "{said}");
            assert_eq!(steps(&overview), "✓agent ✓gates -you ▸PR");
        }
    }

    #[test]
    fn what_github_said_about_an_older_commit_does_not_count() {
        let status = with_review(github(), "mika", ReviewVerdict::ChangesRequested, false);
        // The task has a commit that the pull request lacks.
        let overview = TaskOverview {
            commit: Some("1a7e".to_owned()),
            ..with_status(1, status, 60)
        };

        assert_eq!(reason(&overview, now()), "PR #40 lacks the last commit");
        assert_eq!(Group::of(&overview), Some(Group::Ready));
        assert_eq!(steps(&overview), "✓agent ✓gates -you ·PR");
        // A pull request that is closed lacks the commit, but needs the user.
        let closed = TaskOverview {
            pull_request_status: Some(in_state(github(), PullRequestState::Closed)),
            ..overview
        };
        assert_eq!(Group::of(&closed), Some(Group::NeedsYou));
    }

    #[test]
    fn a_task_that_waits_or_runs_is_grouped_by_its_state_alone() {
        let status = with_review(github(), "mika", ReviewVerdict::ChangesRequested, false);
        for (state, group) in [
            (TaskState::Queued, Some(Group::Queued)),
            (TaskState::Running, Some(Group::Working)),
            (TaskState::Verifying, Some(Group::Working)),
            (TaskState::Merged, None),
            (TaskState::Cleaned, None),
        ] {
            let overview = TaskOverview {
                task: task(1, state, "recorded", 1).task,
                ..with_status(1, status.clone(), 60)
            };

            assert_eq!(Group::of(&overview), group, "{state}");
        }
    }

    #[test]
    fn a_card_says_how_long_ago_github_last_answered() {
        let read = |overview: &TaskOverview| reason(overview, now());
        let quiet = unreachable_for(with_status(1, github(), 60), 12 * 60 + 30);
        let asks = unreachable_for(
            with_status(
                2,
                with_review(github(), "mika", ReviewVerdict::ChangesRequested, false),
                60,
            ),
            3 * 3600,
        );
        let none = TaskOverview {
            pull_request: None,
            ..unreachable_for(task(3, TaskState::Passed, "every check passed", 60), 60)
        };

        // The last answer stays, and its mark with it.
        assert_eq!(read(&quiet), "PR #40 ✓ ready to merge, as of 12m ago");
        assert_eq!(steps(&quiet), "✓agent ✓gates -you ✓PR");
        assert_eq!(read(&asks), "PR #40 changes requested, as of 3h ago");
        assert_eq!(read(&none), "every check passed");
        assert_eq!(Group::of(&quiet), Some(Group::Ready));
    }

    /// Every row of a card that is `w` cells wide.
    fn card(overview: &TaskOverview, w: u16) -> Vec<String> {
        let area = Rect::new(0, 0, w, CARD_HEIGHT);
        let mut buffer = Buffer::empty(area);
        let mut canvas = Canvas::new(&mut buffer);
        draw(
            &mut canvas,
            area,
            overview,
            false,
            now(),
            still(Scheme::Plain),
        );
        (0..CARD_HEIGHT)
            .map(|y| (0..w).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn the_bottom_line_says_how_far_the_task_is_and_which_pull_request_it_has() {
        let overview = TaskOverview {
            prompt: Some("Show the issue of a task on the card".to_owned()),
            previous_state: Some(TaskState::NeedsReview),
            issue: Some(Issue {
                number: 199,
                ..crate::fixtures::issue(52)
            }),
            pull_request: Some(PullRequest {
                number: 213,
                ..pull_request(8)
            }),
            ..with_status(8, github(), 180)
        };

        assert_eq!(
            card(&overview, 33),
            [
                "╭─ ✓ 8 ─ issue #199 ─────── 3m ─╮",
                "│ Show the issue of a task on … │",
                "│ ✓ ready to merge              │",
                "╰ ✓agent ✓gates ✓you ✓PR #213 ──╯",
            ]
        );
    }

    #[test]
    fn the_number_of_the_pull_request_is_on_a_card_once_in_the_steps_if_they_have_room() {
        let overview = with_status(1, github(), 60);
        let count = |rows: &[String]| rows.concat().matches("#40").count();

        let roomy = card(&overview, 31);
        assert_eq!(roomy[2], "│ ✓ ready to merge            │");
        assert_eq!(roomy[3], "╰ ✓agent ✓gates -you ✓PR #40 ─╯");
        assert_eq!(count(&roomy), 1);

        let narrower = card(&overview, 30);
        assert_eq!(narrower[2], "│ PR #40 ✓ ready to merge    │");
        assert_eq!(narrower[3], "╰ ✓agent ✓gates -you ✓PR ────╯");
        assert_eq!(count(&narrower), 1);

        // A problem names the pull request without its number.
        let conflict = with_status(1, conflicting(github(), None), 60);
        assert_eq!(card(&conflict, 31)[2], "│ PR conflicts with main      │");
        assert_eq!(card(&conflict, 30)[2], "│ PR #40 conflicts with main │");
    }

    #[test]
    fn a_task_that_works_again_shows_the_pull_request_of_an_earlier_run() {
        let look = still(Scheme::Dark);
        for (state, says) in [
            (TaskState::Running, "the agent works"),
            (TaskState::NeedsReview, "recorded"),
        ] {
            let overview = TaskOverview {
                commit: Some("1a7e".to_owned()),
                pull_request: Some(pull_request(1)),
                pull_request_status: Some(github()),
                ..task(1, state, "recorded", 60)
            };
            let rows = card(&overview, 40);
            assert!(rows[3].contains(" ·PR #40 "), "{}", rows[3]);
            assert_eq!(rows[2].trim_matches(['│', ' ']), says);
            let styles = Progress::of(&overview).steps(look, "");
            assert_eq!(styles[3].1, look.theme.fg(Hue::Dim), "{state}");
        }
    }

    #[test]
    fn the_words_about_a_pull_request_are_cut_at_the_end_on_a_narrow_card() {
        let overview = with_status(1, github(), 60);
        for (w, expected) in [
            (27, "│ PR #40 ✓ ready to merge │"),
            (26, "│ PR #40 ✓ ready to mer… │"),
            (14, "│ PR #40 ✓ … │"),
        ] {
            assert_eq!(card(&overview, w)[2], expected, "{w}");
        }
        // That it has other commits comes first, so the checks are cut.
        let other = with_status(1, other_commits(), 60);
        for (w, expected) in [
            (29, "│ PR #40 has other commits… │"),
            (28, "│ PR #40 has other commit… │"),
        ] {
            assert_eq!(card(&other, w)[2], expected, "{w}");
        }
        // Without the number, they fit in 16 columns.
        for room in 0..40 {
            let text = fit_reason(&overview, now(), room, false);
            assert!(width(&text) <= room, "{room}: {text}");
            assert_eq!(text == "✓ ready to merge", room >= 16, "{room}: {text}");
        }
    }

    #[test]
    fn a_merged_task_is_off_the_board_and_has_every_step_done() {
        let merged = TaskOverview {
            previous_state: Some(TaskState::Passed),
            pull_request: Some(pull_request(9)),
            ..task(9, TaskState::Merged, "PR #38", 2 * 86400)
        };

        assert_eq!(Group::of(&merged), None);
        assert_eq!(mark(&merged), Mark::Still("✓"));
        assert_eq!(state_hue(&merged), Hue::Mauve);
        assert_eq!(reason(&merged, now()), "PR #38");
        assert_eq!(steps(&merged), "✓agent ✓gates -you ✓PR");
    }
}
