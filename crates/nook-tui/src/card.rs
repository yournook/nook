//! What a task looks like: its mark, its age, its title, its reason and how
//! far it is, and the card that draws them.

use std::time::SystemTime;

use nook_client::clock::Now;
pub(crate) use nook_client::text::age;
use nook_client::text::{WAITS_FOR_YOU, next_start, next_start_within, quiet};
use nook_core::conflicts::TaskConflicts;
use nook_core::dependency;
use nook_core::hold;
use nook_core::note::NOTE_LEFT;
use nook_core::pull_request::{ClosedInQueue, Readiness};
use nook_core::queue::Turn;
use nook_core::task::{Task, TaskState};
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::Group;
use crate::by_hand;
use crate::canvas::{THICK, THIN};
use crate::motion::Mark;
use crate::number::Numbered;
use crate::parts::{Look, columns};
use crate::relations::{Relations, why_it_waits};
use crate::retry_stop::{HELD, is_held};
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
    let (text, end) = reason_of_state(overview, now, names_pull_request);
    // First, because everything else is about the commit from before.
    let new = by_hand::note(overview);
    (
        new.map_or(text.clone(), |new| format!("{new} · {text}")),
        end,
    )
}

fn reason_of_state(overview: &Task, now: Now<'_>, names_pull_request: bool) -> (String, String) {
    let quiet = || {
        let quiet = quiet(overview.activity, now.at);
        quiet.map_or_else(String::new, |quiet| format!(" · {quiet}"))
    };
    if let Some(closed) = closed_in_queue(overview) {
        return (why_closed(overview, closed), String::new());
    }
    let text = match overview.state {
        TaskState::Preparing => "setup".to_owned(),
        TaskState::Running if overview.waits_for_user() => WAITS_FOR_YOU.to_owned(),
        TaskState::Running if overview.interactive => {
            return ("talking with you".to_owned(), quiet());
        }
        TaskState::Running => {
            let text = overview.solves_conflict_with().map_or_else(
                || "the agent works".to_owned(),
                |it| format!("the agent solves the conflict with {}", it.whose()),
            );
            return (text, quiet());
        }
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
            let next = if is_held(overview) {
                Some(HELD.to_owned())
            } else {
                overview.next_start().map(|next| next_start(next, now))
            };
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
        TaskState::Queued if is_held(overview) => HELD.to_owned(),
        // Known now, while the reason is from when it was queued.
        TaskState::Queued => same_files(overview)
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
///
/// What the task conflicts with is there too. It comes after whatever a person has to act on. If
/// nobody has to and there is no room for both, it has the line for itself.
pub(crate) fn fit_reason(
    overview: &Task,
    now: Now<'_>,
    room: usize,
    names_pull_request: bool,
) -> String {
    let own = |room| fit_own_reason(overview, now, room, names_pull_request);
    let known = overview.conflicts.as_deref();
    let Some(hint) = known.and_then(TaskConflicts::hint) else {
        return own(room);
    };
    let whole = own(usize::MAX);
    // GitHub can have found the same.
    if whole.contains(&hint) {
        return own(room);
    }
    let is_last = overview.needs_person() || by_hand::note(overview).is_some();
    let both = if is_last {
        format!("{whole} · {hint}")
    } else {
        format!("{hint} · {whole}")
    };
    if width(&both) <= room {
        both
    } else if is_last {
        own(room)
    } else if width(&hint) <= room {
        hint
    } else {
        // Which task it is says more than the words before it.
        fit(&hint.replacen(" with ", ": ", 1), room)
    }
}

/// The same without the conflicts.
fn fit_own_reason(overview: &Task, now: Now<'_>, room: usize, names_pull_request: bool) -> String {
    let (mut text, end) = match overview.state {
        TaskState::Waiting
            if closed_in_queue(overview).is_none() && overview.open_conflict().is_none() =>
        {
            (why_it_waits(overview), String::new())
        }
        _ => reason_and_end(overview, now, names_pull_request),
    };
    if let Some(no_room) = &overview.no_room
        && width(&text) > room
    {
        // More can follow, such as what a closed pull request means.
        text = text.replacen(&no_room.reason, &no_room.short, 1);
    }
    let before = room.saturating_sub(width(&end));
    let is_cut = width(&text) > before;
    match end.strip_prefix(" · ") {
        Some(end) if is_cut && before < SHORTEST_BEFORE_QUIET => {
            match overview.next_start().filter(|_| !is_held(overview)) {
                Some(next) => fit(&next_start_within(next, now, room), room),
                None => fit(end, room),
            }
        }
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

/// What the closed pull request of a task means for its start, if that is what a person has to
/// read about it. Something else that needs them comes before a rule that may drop it.
pub(crate) fn closed_in_queue(overview: &Task) -> Option<ClosedInQueue> {
    { overview.closed_in_queue() }
        .filter(|closed| *closed == ClosedInQueue::Refused || !overview.needs_person())
}

/// What a task says that Nook lets wait by itself, and whose pull request was `closed` since.
fn why_closed(overview: &Task, closed: ClosedInQueue) -> String {
    let number = { overview.pull_request.as_ref() }
        .map_or_else(String::new, |known| format!(" #{}", known.number));
    let then = match closed {
        ClosedInQueue::Held => "it starts only if no rule drops the task",
        ClosedInQueue::Refused => "Nook could not drop the task",
    };
    let why = format!("PR{number} was closed, and {then}");
    let waits_too = match (closed, overview.state) {
        (ClosedInQueue::Refused, _) => None,
        (ClosedInQueue::Held, TaskState::Waiting) => Some(why_it_waits(overview)),
        (ClosedInQueue::Held, _) => what_holds_it_too(overview),
    };
    waits_too.map_or_else(|| why.clone(), |waits| format!("{waits} · {why}"))
}

/// What holds back a queued task now, as far as the app knows. The recorded reason can be over: it
/// is from when the task was queued, and one that a rule may drop does not start as soon as it can.
fn what_holds_it_too(overview: &Task) -> Option<String> {
    let queue = overview.queue_hold.as_ref().map(ToString::to_string);
    let no_room = || Some(overview.no_room.as_ref()?.reason.clone());
    queue.or_else(no_room).or_else(|| same_files(overview))
}

/// Which tasks that run may change the same files, if some do.
fn same_files(overview: &Task) -> Option<String> {
    let hold = overview.turn.as_deref().and_then(Turn::same_files_hold);
    hold.map(|hold| hold.to_string())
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
    if let Some(as_of) = as_of(overview, now) {
        text = format!("{text}, {as_of}");
    }
    text
}

/// How old what is known about the pull request is, if GitHub cannot be asked now.
pub(crate) fn as_of(overview: &Task, now: SystemTime) -> Option<String> {
    let unreachable = overview.pull_request_unreachable.as_ref()?;
    let ago = age(unreachable.last_answer, now);
    Some(format!("as of {ago} ago"))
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
mod tests;
