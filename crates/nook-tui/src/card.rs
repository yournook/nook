//! What a task looks like: its mark, its age, its title, its reason and how
//! far it is, and the card that draws them.

use std::time::SystemTime;

use nook_client::clock::Now;
pub(crate) use nook_client::text::age;
use nook_client::text::{WAITS_FOR_YOU, next_start, next_start_within, quiet};
use nook_core::dependency;
use nook_core::hold;
use nook_core::note::NOTE_LEFT;
use nook_core::pull_request::Readiness;
use nook_core::queue::Turn;
use nook_core::task::{Task, TaskState};
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::Group;
use crate::canvas::{THICK, THIN};
use crate::motion::Mark;
use crate::number::Numbered;
use crate::parts::{Look, columns};
use crate::relations::{Relations, why_it_waits};
use crate::text::{fit, width};
use crate::theme::{Hue, Theme};
use crate::ui::{Area, Ui};

/// How tall a card is.
pub(crate) const CARD_HEIGHT: u16 = 4;

/// The narrowest card that shows how far its task is.
const WIDTH_FOR_STEPS: u16 = 27;

/// What the state of a task means on every screen.
pub(crate) struct Standing {
    /// Where the task is on the board, or `None` for one that is not there. A task that
    /// passed needs the user as long as its pull request does or a task that it started
    /// from has other changes now, one that runs as long as
    /// its agent waits for them, and one that waits as long as it is behind a task that was
    /// dropped or cleaned, or as long as the changes that it needs conflict. One that failed
    /// does not, as long as Nook is to start it again by itself.
    pub(crate) group: Option<Group>,
    /// The three states of a task that works share one, and its card says which of them it
    /// is. Color is never the only difference.
    pub(crate) mark: Mark,
    /// The color of the state, or of a conversation in which it is not the user's turn.
    pub(crate) hue: Hue,
    /// How far the agent, the gates, and the user are.
    steps: [Mark; 3],
}

impl Standing {
    pub(crate) fn of(overview: &Task) -> Self {
        use Hue::{Blue, Cyan, Dim, Green, Mauve, Red, Yellow};
        // The issue of the task says it by the same rule.
        let needs_person = overview.needs_person();
        let group = match overview.state {
            _ if needs_person => Some(Group::NeedsYou),
            TaskState::Waiting | TaskState::Queued => Some(Group::Queued),
            TaskState::Preparing | TaskState::Running | TaskState::Verifying => {
                Some(Group::Working)
            }
            TaskState::NeedsReview | TaskState::Failed | TaskState::Error | TaskState::Passed => {
                Some(Group::Ready)
            }
            TaskState::Cleaned | TaskState::Dropped | TaskState::Merged => None,
        };
        let before = overview.previous_state;
        let reviewed = before == Some(TaskState::NeedsReview);
        // What the user approved can have failed its gates.
        let gates = match overview.checks_passed {
            Some(true) => "✓",
            Some(false) => "✗",
            None => "-",
        };
        let approved = if reviewed { "✓" } else { "-" };
        // `▸` is what Nook runs now.
        let (mark, hue, steps) = match overview.state {
            // It would wait forever.
            TaskState::Waiting | TaskState::Queued if needs_person => {
                ("?", Yellow, ["·", "·", "?"])
            }
            TaskState::Waiting | TaskState::Queued => ("·", Dim, ["·", "·", "·"]),
            TaskState::Running if needs_person => ("?", Yellow, ["?", "·", "·"]),
            TaskState::Running if overview.interactive => ("▸", Mauve, ["▸", "·", "·"]),
            TaskState::Preparing | TaskState::Running => ("▸", Blue, ["▸", "·", "·"]),
            // Nook runs nothing for it now.
            TaskState::Verifying if overview.waiting_check.is_some() => {
                ("·", Cyan, ["✓", "·", "·"])
            }
            TaskState::Verifying => ("▸", Cyan, ["✓", "▸", "·"]),
            TaskState::NeedsReview => ("?", Yellow, ["✓", gates, "?"]),
            TaskState::Failed => {
                // If its conversation could not go on, it is as far as it was before the resume.
                let resumed = overview.before_resume.as_ref();
                let steps = match overview.verdict_state() {
                    _ if overview.rejection().is_some() => ["✓", gates, "✗"],
                    TaskState::Passed | TaskState::NeedsReview => ["✓", gates, "?"],
                    TaskState::Error => in_error(resumed.and_then(|it| it.previous_state)),
                    TaskState::Dropped => ["·", "·", "·"],
                    _ => ["✓", "✗", "?"],
                };
                ("✗", Red, steps)
            }
            TaskState::Error => ("!", Red, in_error(before)),
            TaskState::Passed if needs_person => ("?", Yellow, ["✓", gates, approved]),
            TaskState::Passed => ("✓", Green, ["✓", gates, approved]),
            TaskState::Merged => ("✓", Mauve, ["✓", gates, approved]),
            TaskState::Cleaned | TaskState::Dropped => ("-", Dim, ["·", "·", "·"]),
        };
        // Nook goes on with it by itself, so nobody has to do anything.
        let (group, steps) = match overview.next_start() {
            Some(_) => (
                Some(Group::Queued),
                steps.map(|it| if it == "?" { "·" } else { it }),
            ),
            None => (group, steps),
        };
        let mark_of = |symbol| match symbol {
            "▸" => Mark::Runs,
            symbol => Mark::Still(symbol),
        };
        Self {
            group,
            mark: mark_of(mark),
            hue,
            steps: steps.map(mark_of),
        }
    }
}

/// The steps of a task that ended in an error in the state `before`.
fn in_error(before: Option<TaskState>) -> [&'static str; 3] {
    if before == Some(TaskState::Verifying) {
        ["✓", "!", "?"]
    } else {
        ["!", "·", "?"]
    }
}

pub(crate) fn needs_you(overview: &Task) -> bool {
    Standing::of(overview).group == Some(Group::NeedsYou)
}

/// Whether the verdict of the task is Passed, and its pull request needs the user.
pub(crate) fn waits_on_pull_request(overview: &Task) -> bool {
    overview.state == TaskState::Passed && needs_you(overview)
}

/// The styles of the title and the reason of a task, on a card and in the list.
pub(crate) fn text_styles(theme: Theme, overview: &Task, chosen: bool) -> [Style; 2] {
    let standing = Standing::of(overview);
    let needs_you = standing.group == Some(Group::NeedsYou);
    let title = if chosen || needs_you {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Text)
    };
    let reason = if needs_you { standing.hue } else { Hue::Dim };
    [title, theme.fg(reason)]
}

/// The first line of the prompt that is not empty, or the branch if there is
/// none. It is raw text, which has to be escaped before it is drawn.
pub(crate) fn title(overview: &Task) -> &str {
    overview
        .prompt
        .as_deref()
        .and_then(|prompt| prompt.lines().map(str::trim).find(|line| !line.is_empty()))
        .unwrap_or(&overview.branch)
}

/// What the task is doing, or why it is where it is, as of `now`.
pub(crate) fn reason(overview: &Task, now: Now<'_>) -> String {
    let (text, end) = reason_and_end(overview, now, true);
    text + &end
}

/// The [`reason`] in two parts, with the number of the pull request in it only if
/// `names_pull_request`. A card leaves it out where its steps show it. The second part is
/// what says the most in little room: how long the task has been quiet, such as
/// ` · quiet 4m`, the task that a gate waits for, or when Nook starts the task again.
fn reason_and_end(overview: &Task, now: Now<'_>, names_pull_request: bool) -> (String, String) {
    let quiet = || {
        let quiet = quiet(overview.activity, now.at);
        quiet.map_or_else(String::new, |quiet| format!(" · {quiet}"))
    };
    let text = match overview.state {
        TaskState::Preparing => "setup".to_owned(),
        TaskState::Running if overview.waits_for_user() => WAITS_FOR_YOU.to_owned(),
        TaskState::Running if overview.interactive => {
            return ("talking with you".to_owned(), quiet());
        }
        TaskState::Running => return ("the agent works".to_owned(), quiet()),
        TaskState::Verifying => match (&overview.waiting_check, &overview.running_check) {
            (Some(waiting), _) => {
                let whole = waiting.to_string();
                let end = whole.strip_prefix(&waiting.name).unwrap_or_default();
                return (waiting.name.clone(), end.to_owned());
            }
            (None, Some(check)) => {
                let text = format!("gate {} of {}: {}", check.number, check.total, check.name);
                return (text, quiet());
            }
            (None, None) => "verifying".to_owned(),
        },
        TaskState::NeedsReview => match &overview.note {
            Some(note) => note_first(note, &overview.reason),
            None => overview.reason.clone(),
        },
        // Why it stopped comes first. The details have the note.
        TaskState::Failed | TaskState::Error => {
            let note = overview.note.as_ref().map(|_| "note".to_owned());
            let not_started = overview.start_failed.as_ref().map(ToString::to_string);
            let no_resume = overview.no_resume().map(|why| why.to_string());
            let reason = Some(overview.reason.clone());
            let said: Vec<_> = { [note, not_started, no_resume, reason].into_iter() }
                .flatten()
                .collect();
            let next = overview.next_start().map(|next| next_start(next, now));
            let end = next.map_or_else(String::new, |next| format!(" · {next}"));
            return (said.join(" · "), end);
        }
        TaskState::Waiting => match overview.open_conflict() {
            Some(conflict) => conflict.to_string(),
            None => dependency::describe_stuck(
                &overview.held_back_by,
                &overview.blocked_by,
                overview.stuck_behind(),
            ),
        },
        // Whether a rule may still drop it is in the details.
        TaskState::Queued if overview.waits_for_a_rule() => closed_in_the_queue(overview),
        // Known now, while the reason is from when it was queued.
        TaskState::Queued => { overview.turn.as_deref() }
            .and_then(Turn::same_files_hold)
            .map(|hold| hold.to_string())
            .or_else(|| Some(overview.no_room.as_ref()?.reason.clone()))
            .unwrap_or_else(|| hold::without_lack(&overview.reason)),
        TaskState::Cleaned | TaskState::Dropped | TaskState::Merged => overview.reason.clone(),
        TaskState::Passed => passed_reason(overview, now.at, names_pull_request),
    };
    (text, String::new())
}

/// How many cells of a reason that is cut are worth to be shown before how long it has
/// been quiet: `gate 2 of 4…`. Less of it says nothing, so it goes.
const SHORTEST_BEFORE_QUIET: usize = 12;

/// The [`reason`] in at most `room` columns, with the number of the pull request only if
/// `names_pull_request`. The name of a gate is cut first, and what is at the end last. What
/// a task waits for is said in fewer words.
pub(crate) fn fit_reason(
    overview: &Task,
    now: Now<'_>,
    room: usize,
    names_pull_request: bool,
) -> String {
    let (mut text, end) = match overview.state {
        TaskState::Waiting if overview.open_conflict().is_none() => {
            (why_it_waits(overview), String::new())
        }
        _ => reason_and_end(overview, now, names_pull_request),
    };
    if let Some(no_room) = &overview.no_room
        && text == no_room.reason
        && width(&text) > room
    {
        text.clone_from(&no_room.short);
    }
    let before = room.saturating_sub(width(&end));
    let is_cut = width(&text) > before;
    match end.strip_prefix(" · ") {
        Some(end) if is_cut && before < SHORTEST_BEFORE_QUIET => match overview.next_start() {
            Some(next) => fit(&next_start_within(next, now, room), room),
            None => fit(end, room),
        },
        _ if before == 0 => fit(end.trim_start(), room),
        _ => fit(&text, before) + &end,
    }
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

/// What a task says that Nook queued by itself, and whose pull request was closed since.
fn closed_in_the_queue(overview: &Task) -> String {
    let number = { overview.pull_request.as_ref() }
        .map_or_else(String::new, |known| format!(" #{}", known.number));
    let then = if overview.is_left_in_the_queue() {
        "Nook could not drop the task"
    } else {
        "it starts only if no rule drops the task"
    };
    format!("PR{number} was closed, and {then}")
}

/// What a Passed task says about its pull request, or why it has none.
fn passed_reason(overview: &Task, now: SystemTime, names_pull_request: bool) -> String {
    if let Some(about) = overview.about_earlier() {
        return about;
    }
    let Some(open) = &overview.pull_request else {
        return match &overview.push_failed {
            Some(failed) => format!("no PR: {}", failed.detail),
            None => overview.reason.clone(),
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
pub(crate) fn has_other_commits(overview: &Task) -> bool {
    matches!(
        overview.pull_request_readiness(),
        Readiness::Open(open) if open.has_other_commits
    )
}

/// Whether the agent was to fix the Passed task and changed nothing.
fn changed_nothing(overview: &Task) -> bool {
    overview.previous_state == Some(TaskState::Running) && !overview.interactive
}

/// How far the agent, the gates, the user, and the pull request of a task are, as it is
/// drawn, with `between` after the mark of each.
pub(crate) fn steps(overview: &Task, look: Look, between: &str) -> [(String, Style); 4] {
    let theme = look.theme;
    let step = |mark: Mark, name: &str| {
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
    };
    let pull_request = match overview.pull_request_readiness() {
        Readiness::Merged => step(Mark::Still("✓"), "PR"),
        Readiness::NeedsYou(_) => step(Mark::Still("?"), "PR"),
        Readiness::Open(open) if open.waits() => step(Mark::Still("▸"), "PR"),
        Readiness::Open(open) if open.can_be_merged() => step(Mark::Still("✓"), "PR"),
        // A rule of GitHub or a commit that Nook did not push stops the merge.
        Readiness::Open(_) => (step(Mark::Still("·"), "PR").0, theme.fg(Hue::Yellow)),
        Readiness::NotPushed => step(Mark::Still("·"), "PR"),
    };
    let [agent, gates, you] = Standing::of(overview).steps;
    [
        step(agent, "agent"),
        step(gates, "gates"),
        step(you, "you"),
        pull_request,
    ]
}

/// The issue of the task and how often it ran, as the top line of its card shows them after
/// the number of the task. `has_room` says whether they fit, with the age at their right or
/// without it. The user looks for a task by its issue, so its number goes last. The word
/// `issue` goes before the run does, and the age after it. Without the run, the line is that
/// of a task that ran once. If Nook made the task because of the label of the issue, the word
/// is `sync`.
fn labels(overview: &Task, has_room: impl Fn(&[String], bool) -> bool) -> Vec<String> {
    let short = overview.issue.as_ref().map(|it| format!("#{}", it.number));
    let word = if overview.by_label { "sync" } else { "issue" };
    let long = short.as_ref().map(|short| format!("{word} {short}"));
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

/// How many columns of a card are for the name of its project at most, so that the issue has
/// room beside it, and the least that are worth to be shown of a name that is cut.
pub(crate) const PROJECT_NAME: usize = 16;
const SHORTEST_PROJECT_NAME: usize = 5;

/// `number` with the name of the project after it, if that has `room` columns.
fn with_project(number: String, project: &str, room: usize) -> String {
    let room = room.saturating_sub(width(&number) + 3).min(PROJECT_NAME);
    let name = fit(project, room);
    if name == fit(project, usize::MAX) || room >= SHORTEST_PROJECT_NAME {
        format!("{number} · {name}")
    } else {
        number
    }
}

/// Draws the card of `overview` into `area`, which is as wide as it is told
/// and as tall as [`CARD_HEIGHT`]. It names the `project` if the board has several.
pub(crate) fn draw(
    ui: &mut Ui<'_>,
    area: Rect,
    (overview, project): (&Task, Option<&str>),
    chosen: bool,
    relations: Relations,
    now: Now<'_>,
) {
    if area.width < 6 {
        return;
    }
    let theme = ui.theme();
    let dim = theme.fg(Hue::Dim);
    let Standing { mark, hue, .. } = Standing::of(overview);
    let (border, line) = match overview.state {
        _ if chosen => (&THICK, theme.edge(hue)),
        TaskState::Failed | TaskState::Error => (&THIN, theme.fg(hue)),
        _ => (&THIN, theme.fg(Hue::Line)),
    };
    ui.row_ground(area, chosen);
    ui.canvas.frame(area, border, line);
    let inside = area.inset().inset();

    // The top: the mark, the number, the issue, the run, and the age on the right. A task
    // before or after the selected one says that there, and the labels make room for it.
    let number = overview.id.to_string();
    let number = fit(&number, usize::from(inside.width).saturating_sub(4));
    let side = relations.side;
    let (age, age_style) = match side {
        Some(side) => (format!(" {} ", side.word()), theme.bold(Hue::Blue)),
        None => (format!(" {} ", age(overview.state_since, now.at)), dim),
    };
    // The mark, and a line before the age and after it.
    let room = usize::from(inside.width).saturating_sub(6 + width(&age));
    let number = match project {
        Some(project) => with_project(number, project, room),
        None => number,
    };
    // There is a line between any two of them.
    let has_room = |labels: &[String], with_age: bool| {
        let labels: u16 = labels.iter().map(|label| 3 + columns(label)).sum();
        let age = if with_age { 1 + columns(&age) } else { 0 };
        4 + columns(&number) + labels + age < inside.width
    };
    let labels = labels(overview, |labels, with_age| {
        has_room(labels, with_age || side.is_some())
    });
    let mut top = inside.row(0);
    // The line of the border stays where nothing is put.
    let mark = format!(" {} ", ui.look.motion.symbol(mark));
    ui.canvas.put(top.x, top.y, &mark, theme.bold(hue));
    top.take_left(3);
    ui.put_next(&mut top, &number, dim);
    for label in &labels {
        ui.canvas.put(top.x, top.y, " ", dim);
        top.take_left(2);
        let label = format!(" {label}");
        // Only the label of the issue has its number.
        ui.put_linked(&mut top, &label, dim, Numbered::issue_of(overview).as_ref());
    }
    if has_room(&labels, false) {
        ui.canvas.put(top.x, top.y, " ", dim);
    }
    if has_room(&labels, true) {
        let x = area.right() - 2 - columns(&age);
        ui.canvas.put(x, top.y, &age, age_style);
    }

    let is_wide = area.width >= WIDTH_FOR_STEPS;
    // The number of the pull request is in the steps if they have room for it, and then
    // only there.
    let number = overview.pull_request.as_ref();
    let number = number.map(|open| format!(" #{}", open.number));
    let room = area.width.saturating_sub(WIDTH_FOR_STEPS);
    let number = number.filter(|number| is_wide && columns(number) <= room);
    // The notes are beside the steps if both have room, or else in their place: the reason
    // says too how far the task is.
    let notes = relations.notes(overview);
    let beside = number.as_deref().map_or(0, columns);
    let has_both = |[full, _]: &[String; 2]| beside + columns(full) + 2 <= room;
    let has_steps = is_wide && notes.as_ref().is_none_or(has_both);
    let number = number.filter(|_| has_steps);
    let [title_style, reason_style] = text_styles(theme, overview, chosen);
    ui.put(inside.row(1), title(overview), title_style);
    let reason = fit_reason(overview, now, inside.width.into(), number.is_none());
    let to = Numbered::in_reason(overview).filter(|_| number.is_none());
    ui.put_linked(&mut inside.row(2), &reason, reason_style, to.as_ref());

    let mut row = area.inset().row(3);
    if has_steps {
        let mut steps = steps(overview, ui.look, "");
        if let Some(number) = &number {
            steps[3].0.push_str(number);
        }
        // Only the last step can have a number.
        let to = Numbered::pull_request_of(overview);
        for (step, style) in steps {
            ui.canvas.put(row.x, row.y, " ", style);
            row.take_left(1);
            ui.put_linked(&mut row, &step, style, to.as_ref());
        }
        ui.canvas.put(row.x, row.y, " ", dim);
        row.take_left(2);
    }
    if let Some([full, short]) = notes {
        let room = usize::from(row.width.saturating_sub(2));
        // The narrowest column has room for `urgent 2 wait`.
        let tight = short.replace(" · ", " ");
        let mut ways = [&full, &short].into_iter();
        let said = ways.find(|way| width(way) <= room).unwrap_or(&tight);
        ui.canvas.put(row.x, row.y, " ", dim);
        row.take_left(1);
        ui.put_next(&mut row, &fit(said, room), dim);
        ui.canvas.put(row.x, row.y, " ", dim);
    }
}

#[cfg(test)]
mod tests {
    use nook_core::dependency::{Blocker, BlockerStatus, Holder};
    use nook_core::event::{PullRequest, PushFailed, StartFailed};
    use nook_core::issue::Issue;
    use nook_core::issue::known::IssueRef;
    use nook_core::next_start::StartReason;
    use nook_core::task::{BeforeResume, Task, TaskId, TaskState};
    use nook_core::transition::{Trigger, transitions};

    use nook_core::pull_request::{
        Mergeability, PullRequestCheckOutcome, PullRequestState, PullRequestStatus, ReviewVerdict,
        Rules,
    };
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    use super::{CARD_HEIGHT, Standing, draw, fit_reason, reason, title, waits_on_pull_request};
    use crate::app::Group;
    use crate::fixtures::*;
    use crate::motion::{Mark, Motion};
    use crate::parts::Look;
    use crate::relations::Relations;
    use crate::text::width;
    use crate::theme::{Depth, Hue, Scheme, Theme};

    #[test]
    fn a_task_that_runs_says_how_long_it_is_quiet() {
        let said = |overview, seconds| reason(&quiet_for(overview, seconds), here());
        let agent = || task(1, TaskState::Running, "ready", 600);
        let talk = || Task {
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
        assert_eq!(Standing::of(&quiet).mark, Mark::Runs);
        assert_eq!(Standing::of(&quiet).hue, Hue::Mauve);
        assert_eq!(Standing::of(&quiet).group, Some(Group::Working));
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
        let fitted = |room| fit_reason(&gate, here(), room, true);
        assert_eq!(fitted(35), "gate 2 of 4: integration · quiet 4m");
        assert_eq!(fitted(34), "gate 2 of 4: integrati… · quiet 4m");
        assert_eq!(fitted(23), "gate 2 of 4… · quiet 4m");
        assert_eq!(fitted(22), "quiet 4m");
        let agent = quiet_for(task(1, TaskState::Running, "ready", 600), 240);
        let fitted = |room| fit_reason(&agent, here(), room, true);
        assert_eq!(fitted(26), "the agent works · quiet 4m");
        assert_eq!(fitted(25), "the agent wor… · quiet 4m");
        assert_eq!(fitted(16), "quiet 4m");
        for (language, name) in LANGUAGES {
            let gate = quiet_for(verifying(1, (2, 4, name), 600), 240);
            for room in 0..60 {
                let text = fit_reason(&gate, here(), room, true);
                assert!(width(&text) <= room, "{language}, {room}: {text}");
                let is_whole = text.ends_with("quiet 4m");
                assert_eq!(is_whole, room >= 8, "{language}, {room}: {text}");
            }
        }
    }

    #[test]
    fn a_task_whose_agent_waits_needs_the_user_and_says_so() {
        let overview = waits_for_the_user(1);
        assert_eq!(overview.state, TaskState::Running);
        assert_eq!(Standing::of(&overview).group, Some(Group::NeedsYou));
        assert_eq!(Standing::of(&overview).mark, Mark::Still("?"));
        assert_eq!(Standing::of(&overview).hue, Hue::Yellow);
        assert_eq!(Standing::of(&overview).hue, Hue::Yellow);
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
            let overview = Task {
                note: Some("the docs are wrong".to_owned()),
                ..task(7, state, text, 1)
            };
            reason(&overview, here())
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
        assert_eq!(reason(&without, here()), "exit code 1");
    }

    #[test]
    fn a_failed_task_does_not_need_the_user_as_long_as_nook_retries_it() {
        let planned = failed_with_retries(0, None);
        assert_eq!(Standing::of(&planned).group, Some(Group::Queued));
        assert_eq!(Standing::of(&planned).mark, Mark::Still("✗"));
        assert_eq!(steps(&planned), "✓agent ✗gates ·you ·PR");
        assert_eq!(reason(&planned, here()), "test: exit code 1 · retry in 40s");
        assert_eq!(fit_reason(&planned, here(), 14, true), "retry in 40s");
        let error = Task {
            state: TaskState::Error,
            ..planned.clone()
        };
        assert_eq!(Standing::of(&error).group, Some(Group::Queued));

        for left in [
            failed_with_retries(2, None),
            failed_with_retries(1, Some("test")),
        ] {
            assert_eq!(Standing::of(&left).group, Some(Group::NeedsYou));
            assert_eq!(steps(&left), "✓agent ✗gates ?you ·PR");
            assert_eq!(reason(&left, here()), "test: exit code 1");
        }

        let not_started = Task {
            start_failed: Some(StartFailed {
                why: StartReason::AutoRetry,
                detail: "no agent".to_owned(),
            }),
            ..planned
        };
        assert_eq!(Standing::of(&not_started).group, Some(Group::NeedsYou));
        assert_eq!(
            reason(&not_started, here()),
            "no retry yet: no agent · test: exit code 1"
        );
    }

    #[test]
    fn a_queued_task_whose_pull_request_was_closed_says_whether_it_still_starts() {
        let [held, refused] = queued_and_closed();
        assert_eq!(
            reason(&held, here()),
            "PR #40 was closed, and it starts only if no rule drops the task"
        );
        assert_eq!(Standing::of(&held).group, Some(Group::Queued));
        assert_eq!(steps(&held), "·agent ·gates ·you ·PR");
        assert_eq!(
            reason(&refused, here()),
            "PR #40 was closed, and Nook could not drop the task"
        );
        assert_eq!(Standing::of(&refused).group, Some(Group::NeedsYou));
        assert_eq!(Standing::of(&refused).mark, Mark::Still("?"));
        assert_eq!(steps(&refused), "·agent ·gates ?you ·PR");
        // A person queued this one.
        let queued = Task {
            retries: failed_with_retries(0, None).retries,
            ..held
        };
        assert_eq!(reason(&queued, here()), "waits for a slot");
    }

    #[test]
    fn the_title_is_the_first_line_of_the_prompt_that_is_not_empty_else_the_branch() {
        let with = |prompt: Option<&str>| Task {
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
        let reason_of = |state| reason(&task(1, state, "recorded", 1), here());

        assert_eq!(reason_of(TaskState::Preparing), "setup");
        assert_eq!(reason_of(TaskState::Running), "the agent works");
        assert_eq!(
            reason(&verifying(1, (2, 4, "lint"), 1), here()),
            "gate 2 of 4: lint"
        );
        assert_eq!(
            reason(&task(1, TaskState::Verifying, "recorded", 1), here()),
            "verifying"
        );
    }

    #[test]
    fn a_task_that_waits_for_others_says_which_and_where_they_are() {
        let held = |id, state| Holder {
            task: TaskId::new(id).unwrap(),
            state,
        };
        let waiting = Task {
            held_back_by: vec![held(12, TaskState::NeedsReview), held(3, TaskState::Failed)],
            ..task(21, TaskState::Waiting, "recorded", 1)
        };

        let said = "waits for task 12 (needs review), task 3 (failed)";
        assert_eq!(reason(&waiting, here()), said);
        assert_eq!(Standing::of(&waiting).mark, Mark::Still("·"));
        assert_eq!(steps(&waiting), "·agent ·gates ·you ·PR");
        let fitted = |room| fit_reason(&waiting, here(), room, true);
        assert_eq!(fitted(49), "task 12 needs review · task 3 failed");
        assert_eq!(fitted(14), "task 12 needs…");
        // The user has to act on those, not on this one.
        assert_eq!(Standing::of(&waiting).group, Some(Group::Queued));
        assert_eq!(Standing::of(&waiting).hue, Hue::Dim);
    }

    #[test]
    fn a_task_that_waits_for_room_says_what_is_free_now_and_in_little_room_only_that() {
        let no_room = Some(Box::new(full_disk()));
        let mut queued = task(2, TaskState::Queued, "waiting for space on the disk", 1);
        // There is room again, and a slot or something else is what it waits for now.
        assert_eq!(reason(&queued, here()), "waiting for its turn");
        assert_eq!(
            fit_reason(&queued, here(), 60, true),
            "waiting for its turn"
        );
        queued.no_room.clone_from(&no_room);
        let said = "the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB";
        assert_eq!(reason(&queued, here()), said);
        let fitted = |room| fit_reason(&queued, here(), room, true);
        assert_eq!(fitted(said.len()), said);
        assert_eq!(fitted(said.len() - 1), "3.1 GB free on ~/.nook");
        assert_eq!(fitted(16), "3.1 GB free on …");

        // The tasks that it also waits for come first, and nothing about the disk is mixed in.
        let same_files = Task {
            no_room,
            ..same_files(2, 1)
        };
        let fitted = |room| fit_reason(&same_files, here(), room, true);
        assert_eq!(fitted(60), "task 1 runs and may change the same files");
        assert!(fitted(20).starts_with("task 1 runs"));
    }

    #[test]
    fn a_conflict_that_the_user_has_to_solve_comes_before_an_issue_that_is_open() {
        let blocked = Task {
            blocked_by: vec![blocker(9, BlockerStatus::Open)],
            ..conflicted(4)
        };
        let said = "the changes of task 2 and task 3 conflict in src/lib.rs";
        assert_eq!(fit_reason(&blocked, here(), 60, true), said);
        assert_eq!(Standing::of(&blocked).group, Some(Group::NeedsYou));
    }

    #[test]
    fn a_task_behind_a_dropped_one_needs_the_user_also_through_another() {
        let first = stuck(2, (1, TaskState::Dropped));
        let second = stuck(3, (2, TaskState::Waiting));

        assert_eq!(reason(&first, here()), "waits for task 1 (dropped)");
        let said = "waits for task 2 (waiting), stuck behind task 1 (dropped)";
        assert_eq!(reason(&second, here()), said);
        // A card has little room, so the task that was dropped comes first there.
        let fitted = |stuck, room| fit_reason(stuck, here(), room, true);
        assert_eq!(fitted(&first, 36), "task 1 was dropped");
        assert_eq!(fitted(&second, 36), "task 1 was dropped · after task 2");
        for stuck in [first, second] {
            assert_eq!(Standing::of(&stuck).group, Some(Group::NeedsYou));
            assert_eq!(Standing::of(&stuck).mark, Mark::Still("?"));
        }
    }

    #[test]
    fn a_task_whose_blocker_is_not_planned_needs_the_user_and_one_with_an_open_one_does_not() {
        let waiting = |status| Task {
            blocked_by: vec![Blocker {
                issue: IssueRef {
                    repository: None,
                    number: 5,
                },
                status,
            }],
            ..task(21, TaskState::Waiting, "recorded", 1)
        };
        for (status, says, group) in [
            (BlockerStatus::Open, "#5 (open)", Group::Queued),
            (
                BlockerStatus::NotPlanned,
                "#5 (closed as not planned)",
                Group::NeedsYou,
            ),
        ] {
            let waiting = waiting(status);
            assert_eq!(reason(&waiting, here()), format!("waits for {says}"));
            assert_eq!(Standing::of(&waiting).group, Some(group));
        }
    }

    #[test]
    fn a_task_whose_gate_waits_stands_still_and_says_for_which_task() {
        let near = waiting(21, "mutants", None, 1);
        assert_eq!(reason(&near, here()), "mutants waits for task 19");
        assert_eq!(Standing::of(&near).mark, Mark::Still("·"));
        assert_eq!(steps(&near), "✓agent ·gates ·you ·PR");

        let elsewhere = waiting(21, "mutants", Some("web"), 1);
        let said = reason(&elsewhere, here());
        assert_eq!(said, "mutants waits for task 19 of web");
    }

    #[test]
    fn the_name_of_a_gate_that_waits_is_cut_before_the_task_that_it_waits_for() {
        let fitted = |of, room| fit_reason(&waiting(21, "mutants", of, 1), here(), room, true);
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
                let text = fit_reason(&waiting(21, name, None, 1), here(), room, true);
                assert!(width(&text) <= room, "{language}, {room}: {text}");
                let is_whole = text.ends_with("waits for task 19");
                assert_eq!(is_whole, room >= 17, "{language}, {room}: {text}");
            }
        }
        let hostile = waiting(21, "a\u{1b}[31m\u{202e}b", None, 1);
        let text = fit_reason(&hostile, here(), 60, true);
        assert_eq!(text, r"a\u{1b}[31m\u{202e}b waits for task 19");
        let other = task(1, TaskState::Error, "agent: exit code 1", 1);
        assert_eq!(fit_reason(&other, here(), 8, true), "agent: …");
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
            assert_eq!(reason(&task(1, state, "recorded", 1), here()), "recorded");
        }
    }

    #[test]
    fn a_task_that_could_not_be_pushed_says_why_and_stays_ready() {
        let failed = PushFailed {
            commit: "1a7e".to_owned(),
            detail: "no remote".to_owned(),
            in_update: false,
        };
        for (open, says) in [
            (None, "no PR: no remote"),
            (
                Some(pull_request(1)),
                "PR #40 lacks the last commit: no remote",
            ),
        ] {
            let overview = Task {
                commit: Some("1a7e".to_owned()),
                pull_request: open,
                push_failed: Some(failed.clone()),
                ..task(1, TaskState::Passed, "recorded", 1)
            };
            assert_eq!(reason(&overview, here()), says);
            assert_eq!(Standing::of(&overview).group, Some(Group::Ready));
        }
    }

    #[test]
    fn a_task_that_could_not_be_updated_after_a_merge_needs_the_user() {
        let overview = Task {
            push_failed: Some(PushFailed {
                commit: "c0de".to_owned(),
                detail: "git merge failed".to_owned(),
                in_update: true,
            }),
            ..task(1, TaskState::Passed, "recorded", 1)
        };
        assert_eq!(reason(&overview, here()), "no PR: git merge failed");
        assert_eq!(Standing::of(&overview).group, Some(Group::NeedsYou));
    }

    #[test]
    fn a_passed_task_names_its_pull_request_and_whether_that_has_the_last_commit() {
        // GitHub was not asked yet.
        for (commit, says, step) in [
            ("c0de", "PR #40 ▸ waits for GitHub", "▸PR"),
            ("1a7e", "PR #40 lacks the last commit", "·PR"),
        ] {
            let overview = Task {
                commit: Some(commit.to_owned()),
                pull_request: Some(pull_request(1)),
                ..task(1, TaskState::Passed, "recorded", 1)
            };
            assert_eq!(reason(&overview, here()), says);
            let steps = super::steps(&overview, still(Scheme::Plain), "");
            assert_eq!(steps[3].0, step);
        }
    }

    #[test]
    fn progress_shows_the_agent_the_gates_the_user_and_the_pull_request() {
        let progress = steps;
        let error = |previous| Task {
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
                steps(&Task {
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

    #[test]
    fn a_task_whose_conversation_is_gone_shows_how_far_it_was_before_the_resume() {
        use TaskState::{
            Dropped, Error, Failed, NeedsReview, Passed, Preparing, Running, Verifying,
        };
        let cases = [
            (Passed, Verifying, Some(true), "✓agent ✓gates ?you ·PR"),
            (Passed, NeedsReview, Some(false), "✓agent ✗gates ?you ·PR"),
            (NeedsReview, Verifying, Some(true), "✓agent ✓gates ?you ·PR"),
            (NeedsReview, Verifying, None, "✓agent -gates ?you ·PR"),
            (Failed, Verifying, Some(false), "✓agent ✗gates ?you ·PR"),
            (Failed, NeedsReview, Some(true), "✓agent ✓gates ✗you ·PR"),
            (Error, Preparing, None, "!agent ·gates ?you ·PR"),
            // The gates of an earlier run passed.
            (Error, Running, Some(true), "!agent ·gates ?you ·PR"),
            (Error, Verifying, None, "✓agent !gates ?you ·PR"),
            (Dropped, Passed, Some(true), "·agent ·gates ·you ·PR"),
            (Dropped, NeedsReview, Some(false), "·agent ·gates ·you ·PR"),
        ];
        for (state, previous, checks_passed, expected) in cases {
            let before = Task {
                previous_state: Some(previous),
                checks_passed,
                ..task(1, state, "before", 1)
            };
            // A Passed one is Failed now, so the user has to do something about it.
            if state != Passed {
                assert_eq!(steps(&before), expected, "{state} after {previous}");
            }
            for gone_in in [Preparing, Running] {
                let lost = Task {
                    state: Failed,
                    previous_state: Some(gone_in),
                    before_resume: Some(Box::new(BeforeResume {
                        state,
                        reason: before.reason.clone(),
                        previous_state: before.previous_state,
                    })),
                    ..before.clone()
                };
                let shown = steps(&lost);
                assert_eq!(shown, expected, "{state} after {previous}, {gone_in}");
            }
        }
        for (from, trigger, _) in transitions() {
            if [Trigger::Resume, Trigger::ResumeAtLimit].contains(&trigger) {
                let is_tested = cases.iter().any(|(state, ..)| Some(*state) == from);
                assert!(is_tested, "{from:?}");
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
    fn top(overview: &Task, w: u16, chosen: bool) -> String {
        let area = Rect::new(0, 0, w, CARD_HEIGHT);
        let mut buffer = Buffer::empty(area);
        draw_in(&mut buffer, still(Scheme::Plain), |ui| {
            let relations = Relations::default();
            draw(ui, area, (overview, None), chosen, relations, here());
        });
        (0..w).map(|x| buffer[(x, 0)].symbol()).collect()
    }

    /// The same for a card of `project` on the board of a group.
    fn top_in(overview: &Task, w: u16, project: &str) -> String {
        let area = Rect::new(0, 0, w, CARD_HEIGHT);
        let mut buffer = Buffer::empty(area);
        draw_in(&mut buffer, still(Scheme::Plain), |ui| {
            let relations = Relations::default();
            draw(
                ui,
                area,
                (overview, Some(project)),
                false,
                relations,
                here(),
            );
        });
        (0..w).map(|x| buffer[(x, 0)].symbol()).collect()
    }

    #[test]
    fn a_card_names_its_project_as_far_as_there_is_room() {
        for (w, project, says) in [
            (30, "app", "╭─ ▸ 4 · app ─────────── 3m ─╮"),
            // 16 columns at most.
            (
                40,
                "a-project-16-col",
                "╭─ ▸ 4 · a-project-16-col ──────── 3m ─╮",
            ),
            (
                40,
                "a-project-17-cols",
                "╭─ ▸ 4 · a-project-17-co… ──────── 3m ─╮",
            ),
            (23, "website", "╭─ ▸ 4 · webs… ── 3m ─╮"),
            (22, "website", "╭─ ▸ 4 ───────── 3m ─╮"),
            // A shorter name that fits is shown.
            (21, "app", "╭─ ▸ 4 · app ── 3m ─╮"),
            (20, "app", "╭─ ▸ 4 ─────── 3m ─╮"),
            // The second cell of a wide character is a blank here.
            (
                30,
                "検索結果の並べ替え",
                "╭─ ▸ 4 · 検 索 結 果 の … ─── 3m ─╮",
            ),
        ] {
            assert_eq!(top_in(&running(None), w, project), says, "{w} {project}");
        }
    }

    #[test]
    fn a_card_is_drawn_if_it_is_at_least_6_columns_wide() {
        for w in 0..=5 {
            assert_eq!(top(&running(Some(176)), w, false).trim(), "", "{w}");
        }
        assert_eq!(top(&running(Some(176)), 6, false), "╭─ ▸ ╮");
    }

    /// Task 4, which has been running for 3 minutes.
    fn running(issue: Option<u64>) -> Task {
        Task {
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
        let overview = Task {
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
        let overview = Task {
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
        let often = Task {
            runs: 12,
            ..overview
        };
        assert_eq!(top(&often, 24, false), "╭─ ▸ 4 ─ run 12 ── 3m ─╮");
        assert_eq!(top(&often, 23, false), "╭─ ▸ 4 ────────── 3m ─╮");
    }

    #[test]
    fn the_line_before_the_run_is_that_of_the_border() {
        let with = |issue| Task {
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
    fn steps(overview: &Task) -> String {
        let steps = super::steps(overview, still(Scheme::Plain), "");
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
            assert_eq!(overview.state, TaskState::Passed);
            assert_eq!(reason(&overview, here()), says);
            assert_eq!(Standing::of(&overview).mark, Mark::Still("?"), "{says}");
            assert_eq!(Standing::of(&overview).hue, Hue::Yellow, "{says}");
            assert!(waits_on_pull_request(&overview), "{says}");
            assert_eq!(
                Standing::of(&overview).group,
                Some(Group::NeedsYou),
                "{says}"
            );
            // The gates and the user stay as they were. Only the pull request asks.
            assert_eq!(steps(&overview), "✓agent ✓gates -you ?PR", "{says}");
            let styles = super::steps(&overview, look, "");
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

            assert_eq!(reason(&overview, here()), says);
            assert_eq!(Standing::of(&overview).mark, Mark::Still("✓"), "{says}");
            assert_eq!(Standing::of(&overview).hue, Hue::Green, "{says}");
            assert_eq!(Standing::of(&overview).group, Some(Group::Ready), "{says}");
            assert_eq!(steps(&overview), format!("✓agent ✓gates -you {step}"));
            let styles = super::steps(&overview, look, "");
            assert_eq!(styles[3].1, theme.fg(hue), "{says}");
        }
    }

    #[test]
    fn a_pull_request_without_a_mark_of_its_own_says_why_in_words() {
        let look = still(Scheme::Dark);
        let theme = look.theme;
        let none = Task {
            previous_state: Some(TaskState::Verifying),
            ..task(1, TaskState::Passed, "every check passed", 60)
        };
        let lacks = Task {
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
            assert_eq!(reason(overview, here()), says);
            let styles = super::steps(overview, look, "");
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
            let said = reason(&overview, here());
            assert_eq!(said, "PR #40 ▸ waits for GitHub");
            assert!(!said.contains("passed") && !said.contains('✓'), "{said}");
            assert_eq!(steps(&overview), "✓agent ✓gates -you ▸PR");
        }
    }

    #[test]
    fn what_github_said_about_an_older_commit_does_not_count() {
        let status = with_review(github(), "mika", ReviewVerdict::ChangesRequested, false);
        // The task has a commit that the pull request lacks.
        let overview = Task {
            commit: Some("1a7e".to_owned()),
            ..with_status(1, status, 60)
        };

        assert_eq!(reason(&overview, here()), "PR #40 lacks the last commit");
        assert_eq!(Standing::of(&overview).group, Some(Group::Ready));
        assert_eq!(steps(&overview), "✓agent ✓gates -you ·PR");
        // A pull request that is closed lacks the commit, but needs the user.
        let closed = Task {
            pull_request_status: Some(in_state(github(), PullRequestState::Closed)),
            ..overview
        };
        assert_eq!(Standing::of(&closed).group, Some(Group::NeedsYou));
    }

    #[test]
    fn a_task_that_waits_or_runs_is_grouped_by_its_state_alone() {
        let status = with_review(github(), "mika", ReviewVerdict::ChangesRequested, false);
        for (state, group) in [
            (TaskState::Waiting, Some(Group::Queued)),
            (TaskState::Queued, Some(Group::Queued)),
            (TaskState::Running, Some(Group::Working)),
            (TaskState::Verifying, Some(Group::Working)),
            (TaskState::Merged, None),
            (TaskState::Cleaned, None),
        ] {
            let overview = Task {
                state,
                reason: "recorded".to_owned(),
                ..with_status(1, status.clone(), 60)
            };

            assert_eq!(Standing::of(&overview).group, group, "{state}");
        }
    }

    #[test]
    fn a_card_says_how_long_ago_github_last_answered() {
        let read = |overview: &Task| reason(overview, here());
        let quiet = unreachable_for(with_status(1, github(), 60), 12 * 60 + 30);
        let asks = unreachable_for(
            with_status(
                2,
                with_review(github(), "mika", ReviewVerdict::ChangesRequested, false),
                60,
            ),
            3 * 3600,
        );
        let none = Task {
            pull_request: None,
            ..unreachable_for(task(3, TaskState::Passed, "every check passed", 60), 60)
        };

        // The last answer stays, and its mark with it.
        assert_eq!(read(&quiet), "PR #40 ✓ ready to merge, as of 12m ago");
        assert_eq!(steps(&quiet), "✓agent ✓gates -you ✓PR");
        assert_eq!(read(&asks), "PR #40 changes requested, as of 3h ago");
        assert_eq!(read(&none), "every check passed");
        assert_eq!(Standing::of(&quiet).group, Some(Group::Ready));
    }

    /// Every row of a card that is `w` cells wide.
    fn card(overview: &Task, w: u16) -> Vec<String> {
        card_with(overview, Relations::default(), w)
    }

    fn card_with(overview: &Task, relations: Relations, w: u16) -> Vec<String> {
        let area = Rect::new(0, 0, w, CARD_HEIGHT);
        let mut buffer = Buffer::empty(area);
        draw_in(&mut buffer, still(Scheme::Plain), |ui| {
            draw(ui, area, (overview, None), false, relations, here());
        });
        (0..CARD_HEIGHT)
            .map(|y| (0..w).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn the_notes_of_a_card_are_beside_its_steps_or_in_their_place() {
        let app = app(Scheme::Plain, related_tasks());
        let live = &app.spaces.shown().live;
        let of = |id: u64| live.task(TaskId::new(id).unwrap()).unwrap();
        let bottom = |overview: &Task, w| {
            let relations = Relations::of(overview, None, live);
            card_with(overview, relations, w).remove(3)
        };

        let runs = of(2);
        assert_eq!(
            bottom(runs, 44),
            "╰ ▸agent ·gates ·you ·PR ─ 2 wait for this ╯"
        );
        assert_eq!(
            bottom(runs, 43),
            "╰ 2 wait for this ────────────────────────╯"
        );
        let with_number = Task {
            pull_request: Some(pull_request(40)),
            ..runs.clone()
        };
        assert_eq!(
            bottom(&with_number, 48),
            "╰ ▸agent ·gates ·you ·PR #40 ─ 2 wait for this ╯"
        );
        assert_eq!(
            bottom(&with_number, 47),
            "╰ 2 wait for this ────────────────────────────╯"
        );

        let waits = of(3);
        assert_eq!(bottom(waits, 29), "╰ urgent · 1 waits for this ╯");
        assert_eq!(bottom(waits, 28), "╰ urgent · 1 waits ────────╯");
        assert_eq!(bottom(waits, 20), "╰ urgent · 1 waits ╯");
        assert_eq!(bottom(waits, 19), "╰ urgent 1 waits ─╯");
        assert_eq!(bottom(waits, 17), "╰ urgent 1 wai… ╯");
    }

    #[test]
    fn the_word_of_a_task_beside_the_selected_one_goes_before_its_issue_and_its_run() {
        let selected = task(1, TaskState::Running, "ready", 60);
        let overview = Task {
            issue: Some(crate::fixtures::issue(52)),
            runs: 3,
            ..waits_for(2, &[(1, TaskState::Running)], None)
        };
        let app = app(Scheme::Plain, vec![selected.clone(), overview.clone()]);
        let relations = Relations::of(&overview, Some(&selected), &app.spaces.shown().live);
        let top = |w| card_with(&overview, relations, w).remove(0);

        assert_eq!(top(38), "╭─ · 2 ─ issue #52 ─ run 3 ── after ─╮");
        assert_eq!(top(37), "╭─ · 2 ─ #52 ─ run 3 ─────── after ─╮");
        assert_eq!(top(31), "╭─ · 2 ─ issue #52 ─── after ─╮");
        assert_eq!(top(24), "╭─ · 2 ─ #52 ── after ─╮");
        assert_eq!(top(23), "╭─ · 2 ─────── after ─╮");
        assert_eq!(top(18), "╭─ · 2 ── after ─╮");
        assert_eq!(top(17), "╭─ · 2 ─────────╮");
    }

    #[test]
    fn the_bottom_line_says_how_far_the_task_is_and_which_pull_request_it_has() {
        let overview = Task {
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
            let overview = Task {
                commit: Some("1a7e".to_owned()),
                pull_request: Some(pull_request(1)),
                pull_request_status: Some(github()),
                ..task(1, state, "recorded", 60)
            };
            let rows = card(&overview, 40);
            assert!(rows[3].contains(" ·PR #40 "), "{}", rows[3]);
            assert_eq!(rows[2].trim_matches(['│', ' ']), says);
            let styles = super::steps(&overview, look, "");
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
            let text = fit_reason(&overview, here(), room, false);
            assert!(width(&text) <= room, "{room}: {text}");
            assert_eq!(text == "✓ ready to merge", room >= 16, "{room}: {text}");
        }
    }

    #[test]
    fn a_merged_task_is_off_the_board_and_has_every_step_done() {
        let merged = Task {
            previous_state: Some(TaskState::Passed),
            pull_request: Some(pull_request(9)),
            ..task(9, TaskState::Merged, "PR #38", 2 * 86400)
        };

        assert_eq!(Standing::of(&merged).group, None);
        assert_eq!(Standing::of(&merged).mark, Mark::Still("✓"));
        assert_eq!(Standing::of(&merged).hue, Hue::Mauve);
        assert_eq!(reason(&merged, here()), "PR #38");
        assert_eq!(steps(&merged), "✓agent ✓gates -you ✓PR");
    }
}
