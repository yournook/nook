use std::time::SystemTime;

use nook_client::clock::Now;
use nook_client::text::{next_start, next_start_within, quiet, waits_for_you};
use nook_protocol::dependency;
use nook_protocol::hold;
use nook_protocol::judgment::first_cause;
use nook_protocol::note::NOTE_LEFT;
use nook_protocol::pull_request::{PullRequestStatus, Readiness, you_decide};
use nook_protocol::queue::Turn;
use nook_protocol::task::{Sign, Task, TaskState};
use nook_protocol::tokens::{in_short, tight};
use nook_words::{said_by_daemon, say};

use crate::by_hand;
use crate::canvas::{THICK, THIN};
use crate::motion::Mark;
use crate::parts::{Look, columns};
use crate::relations::{Relations, why_it_waits};
use crate::text::{fit, sentence, width};
use crate::theme::{Hue, Theme};
use crate::ui::{Area, Ui};

pub(crate) use nook_client::text::age;

use ratatui::layout::Rect;
use ratatui::style::Style;

pub(crate) const CARD_HEIGHT: u16 = 4;

/// A card shows how far its task is only if it is as wide as the steps and this.
const BESIDE_STEPS: u16 = 8;

pub(crate) fn mark(sign: Sign) -> Mark {
    Mark::Still(match sign {
        Sign::Runs => return Mark::Runs,
        Sign::Open => "·",
        Sign::Good => "✓",
        Sign::Bad => "✗",
        Sign::Broken => "!",
        Sign::Asks => "?",
        Sign::Without => "-",
    })
}

/// The three states of a task that works share one mark, and its card says which of them it is. A
/// conversation in which it is not the user's turn has a color of its own.
pub(crate) fn standing(overview: &Task) -> (Mark, Hue) {
    let sign = overview.progress().task;
    let hue = match overview.state {
        _ if sign == Sign::Asks => Hue::Yellow,
        TaskState::Running if overview.interactive => Hue::Mauve,
        TaskState::Preparing | TaskState::Running => Hue::Blue,
        TaskState::Verifying => Hue::Cyan,
        TaskState::Failed | TaskState::Error => Hue::Red,
        TaskState::Passed => Hue::Green,
        TaskState::Merged => Hue::Mauve,
        _ => Hue::Dim,
    };
    (mark(sign), hue)
}

pub(crate) fn text_styles(theme: Theme, overview: &Task, chosen: bool) -> [Style; 2] {
    let needs_you = overview.needs_person();
    let title = theme.marked(Hue::Text, chosen || needs_you);
    let reason = if needs_you {
        standing(overview).1
    } else {
        Hue::Dim
    };
    [title, theme.fg(reason)]
}

pub(crate) fn reason(overview: &Task, now: Now<'_>) -> String {
    let (text, end) = reason_and_end(overview, now, true);
    text + &end
}

/// `said` begins with the [`reason`] or with something before it. The name of a gate stays as it
/// is, and so does what the user wrote.
pub(crate) fn on_its_own(overview: &Task, said: &str) -> String {
    let is_from_the_user = match overview.state {
        TaskState::Passed => overview.previous_state == Some(TaskState::NeedsReview),
        TaskState::Dropped => !overview.by_label,
        _ => overview.rejection() == Some(overview.reason.as_str()),
    };
    let gate = overview.waiting_check.as_ref().map(|gate| &gate.name);
    let own = is_from_the_user.then_some(&overview.reason);

    let stays = |name: &String| said.starts_with(name.as_str()) && !said.ends_with("by the user");
    if gate.into_iter().chain(own).any(stays) {
        return said.to_owned();
    }
    match said.strip_prefix(NOTE) {
        Some(note) => say!("Note: {note}", note),
        None => sentence(said),
    }
}

const NOTE: &str = "note: ";

/// What the person wrote is in none of these sentences, so it stays as it is.
fn of_daemon(said: &str) -> String {
    said_by_daemon(said).into_owned()
}

/// A card leaves out the number of the pull request where its steps show it. The second part is
/// what says the most in little room, such as ` · quiet 4m`.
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
    if overview.is_left_in_the_queue() {
        return (you_decide().to_owned(), String::new());
    }
    let text = match overview.state {
        TaskState::Preparing => say!("setup").to_owned(),
        TaskState::Running if overview.waits_for_user() => waits_for_you().to_owned(),
        TaskState::Running if overview.interactive => {
            return (say!("talking with you").to_owned(), quiet());
        }
        TaskState::Running => {
            let text = overview.solves_conflict_with().map_or_else(
                || say!("the agent works").to_owned(),
                |it| {
                    say!(
                        "the agent solves the conflict with {tasks}",
                        tasks = it.whose()
                    )
                },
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
                let text = say!(
                    "gate {number} of {total}: {gate}",
                    number = check.number,
                    total = check.total,
                    gate = check.name
                );
                return (text, quiet());
            }
            (None, None) => TaskState::Verifying.words().to_owned(),
        },
        TaskState::NeedsReview => return first_and_others(overview),
        // Why it stopped comes first. The details have the note.
        TaskState::Failed | TaskState::Error => {
            let note = overview.note.as_ref().map(|_| say!("note").to_owned());
            let not_started = overview.start_failed.as_ref().map(ToString::to_string);
            let no_resume = overview.no_resume().map(|why| why.to_string());
            let reason = Some(match overview.rejection() {
                // Otherwise, it was rejected before its conversation was lost.
                Some(written) if written == overview.reason => written.to_owned(),
                _ => of_daemon(&overview.reason),
            });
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
        // Known now, while the reason is from when it was queued.
        TaskState::Queued => same_files(overview)
            .or_else(|| Some(of_daemon(&overview.no_room.as_ref()?.reason)))
            .unwrap_or_else(|| of_daemon(&hold::without_lack(&overview.reason))),
        TaskState::Cleaned | TaskState::Dropped | TaskState::Merged => of_daemon(&overview.reason),
        TaskState::Passed => passed_reason(overview, now.at, names_pull_request),
    };
    (text, String::new())
}

/// In cells. Less than `gate 2 of 4…` before how long it has been quiet says nothing, so it goes.
const SHORTEST_BEFORE_QUIET: usize = 12;

/// The name of a gate is cut first, and what is at the end last. What a task waits for is said in
/// fewer words.
pub(crate) fn fit_reason(
    overview: &Task,
    now: Now<'_>,
    room: usize,
    names_pull_request: bool,
) -> String {
    let (mut text, end) = match overview.state {
        TaskState::Waiting
            if !overview.is_left_in_the_queue() && overview.open_conflict().is_none() =>
        {
            (why_it_waits(overview), String::new())
        }
        _ => reason_and_end(overview, now, names_pull_request),
    };
    if let Some(no_room) = &overview.no_room
        && width(&text) > room
    {
        text = text.replacen(&of_daemon(&no_room.reason), &of_daemon(&no_room.short), 1);
    }
    text = on_its_own(overview, &text);
    let before = room.saturating_sub(width(&end));
    let is_cut = width(&text) > before;
    match end.strip_prefix(" · ") {
        Some(end) if is_cut && before < SHORTEST_BEFORE_QUIET => match overview.next_start() {
            Some(next) => fit(&sentence(&next_start_within(next, now, room)), room),
            None => fit(&sentence(end), room),
        },
        // The first cause says more than how many others there are.
        None if is_cut && before < SHORTEST_BEFORE_QUIET && end.starts_with(" +") => {
            fit(&text, room)
        }
        _ if before == 0 => fit(&sentence(end.trim_start()), room),
        _ => fit(&text, before) + &end,
    }
}

/// How many others there are is said as ` +2`. A note goes before the first cause, wherever it is
/// among them.
fn first_and_others(overview: &Task) -> (String, String) {
    let (first, mut others) = first_cause(&overview.reason);
    let text = match &overview.note {
        None => of_daemon(first),
        Some(note) if first.starts_with(NOTE_LEFT) => format!("{NOTE}{note}"),
        Some(note) => {
            others -= usize::from(others > 0 && overview.reason.contains(NOTE_LEFT));
            format!("{NOTE}{note} · {}", of_daemon(first))
        }
    };
    let others = (others > 0).then(|| format!(" +{others}"));
    (text, others.unwrap_or_default())
}

fn same_files(overview: &Task) -> Option<String> {
    let hold = overview.turn.as_deref().and_then(Turn::same_files_hold);
    hold.map(|hold| hold.to_string())
}

fn passed_reason(overview: &Task, now: SystemTime, names_pull_request: bool) -> String {
    if let Some(about) = overview.about_earlier() {
        return about;
    }
    let Some(open) = &overview.pull_request else {
        return match &overview.push_failed {
            Some(failed) => say!("no PR: {why}", why = failed.told()),
            None => of_daemon(&overview.reason),
        };
    };
    let name = if names_pull_request {
        say!("PR #{number}", number = open.number)
    } else {
        say!("PR").to_owned()
    };
    let mut text = match overview.pull_request_readiness() {
        Readiness::NeedsYou(problems) if changed_nothing(overview) => {
            say!(
                "the agent changed nothing, {name} {problem}",
                name,
                problem = problems[0]
            )
        }
        Readiness::NeedsYou(problems) => {
            say!("{name} {state}", as "of a pull request", name, state = problems[0])
        }
        Readiness::Open(how) if names_pull_request => {
            say!("{name} {state}", as "of a pull request", name, state = how)
        }
        Readiness::Open(how) => how.to_string(),
        Readiness::NotPushed | Readiness::Merged => {
            let why = overview.push_failed.as_ref();
            let status = overview.pull_request_status.as_ref();
            match why {
                Some(failed) => say!(
                    "{name} lacks the last commit: {why}",
                    name,
                    why = failed.told()
                ),
                None if status.is_some_and(PullRequestStatus::is_in_merge_queue) => {
                    say!(
                        "{name} lacks the last commit and is in the merge queue",
                        name
                    )
                }
                None => say!("{name} lacks the last commit", name),
            }
        }
    };
    if let Some(as_of) = as_of(overview, now) {
        text = format!("{text}, {as_of}");
    }
    text
}

/// `None` unless GitHub cannot be asked now.
pub(crate) fn as_of(overview: &Task, now: SystemTime) -> Option<String> {
    let unreachable = overview.pull_request_unreachable.as_ref()?;
    let ago = age(unreachable.last_answer, now);
    Some(say!("as of {ago} ago", ago))
}

/// It has commits that Nook did not push and does not merge, and nothing else is wrong.
pub(crate) fn has_other_commits(overview: &Task) -> bool {
    matches!(
        overview.pull_request_readiness(),
        Readiness::Open(open) if open.has_other_commits
    )
}

fn changed_nothing(overview: &Task) -> bool {
    overview.previous_state == Some(TaskState::Running) && !overview.interactive
}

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
    let progress = overview.progress();
    [
        step(mark(progress.agent), say!("Agent", as "a step of a task")),
        step(mark(progress.gates), say!("Gates", as "a step of a task")),
        step(
            mark(progress.person),
            say!("You", as "the step of the person"),
        ),
        pull_request,
    ]
}

/// The parts of the top line of a card that fit. The user looks for a task by its issue, so its
/// number goes last. The word `issue` goes before the run does, and the age after it. If Nook made
/// the task because of the label of the issue, the word is `sync`.
fn labels(overview: &Task, has_room: impl Fn(&[String], bool) -> bool) -> Vec<String> {
    let short = overview.issue.as_ref().map(|it| format!("#{}", it.number));
    let long = overview.issue.as_ref().map(|it| {
        if overview.by_label {
            say!("Sync #{number}", number = it.number)
        } else {
            say!("Issue #{number}", number = it.number)
        }
    });
    let run = (overview.runs > 1).then(|| say!("run {run}", run = overview.runs));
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

/// The last label of the top line, in the longest way that fits. Everything else there comes
/// before it. `None` if nobody knows how many it used.
fn tokens(overview: &Task, has_room: impl Fn(&str) -> bool) -> Option<String> {
    let used = overview.tokens.sum()?;
    let ways = [in_short(&used), tight(&used)];
    ways.into_iter().flatten().find(|way| has_room(way))
}

/// In columns: the most for the name of a project, so that the issue has room beside it, and the
/// least that are worth to be shown of a name that is cut.
pub(crate) const PROJECT_NAME: usize = 16;
const SHORTEST_PROJECT_NAME: usize = 5;

fn with_project(number: String, project: &str, room: usize) -> String {
    let room = room.saturating_sub(width(&number) + 3).min(PROJECT_NAME);
    let name = fit(project, room);
    if name == fit(project, usize::MAX) || room >= SHORTEST_PROJECT_NAME {
        format!("{number} · {name}")
    } else {
        number
    }
}

/// The notes begin with a small letter, because they can follow something else.
fn sentence_of_issue(said: &str) -> String {
    let (small, capital) = (say!("issue:"), say!("Issue:"));
    said.replacen(small, capital, 1)
}

/// `area` is as tall as [`CARD_HEIGHT`]. The card names the `project` if the board has several.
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
    let (mark, hue) = standing(overview);
    let (border, line) = match overview.state {
        _ if chosen => (&THICK, theme.edge(hue)),
        TaskState::Failed | TaskState::Error => (&THIN, theme.fg(hue)),
        _ => (&THIN, theme.fg(Hue::Line)),
    };
    ui.row_ground(area, chosen);
    ui.canvas.frame(area, border, line);
    let inside = area.inset().inset();

    // A task before or after the selected one says that in the top line, and the labels make room
    // for it.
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
    let mut labels = labels(overview, |labels, with_age| {
        has_room(labels, with_age || side.is_some())
    });
    let used = tokens(overview, |used| {
        has_room(&[&labels[..], &[used.to_owned()]].concat(), true)
    });
    labels.extend(used);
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
        ui.put_next(&mut top, &label, dim);
    }
    if has_room(&labels, false) {
        ui.canvas.put(top.x, top.y, " ", dim);
    }
    if has_room(&labels, true) {
        let x = area.right() - 2 - columns(&age);
        ui.canvas.put(x, top.y, &age, age_style);
    }

    let mut steps = steps(overview, ui.look, "");
    let widths = steps.iter().map(|(step, _)| columns(step));
    let for_steps = widths.sum::<u16>() + BESIDE_STEPS;
    let is_wide = area.width >= for_steps;
    // The number of the pull request is only in the steps if they have room for it.
    let number = overview.pull_request.as_ref();
    let number = number.map(|open| format!(" #{}", open.number));
    let room = area.width.saturating_sub(for_steps);
    let number = number.filter(|number| is_wide && columns(number) <= room);
    // The notes are beside the steps if both have room, or else in their place: the reason
    // says too how far the task is.
    let notes = relations.notes(overview);
    let beside = number.as_deref().map_or(0, columns);
    let has_both = |[full, _]: &[String; 2]| beside + columns(full) + 2 <= room;
    let has_steps = is_wide && notes.as_ref().is_none_or(has_both);
    let number = number.filter(|_| has_steps);
    let [title_style, reason_style] = text_styles(theme, overview, chosen);
    ui.put(inside.row(1), &overview.title(), title_style);
    let reason = fit_reason(overview, now, inside.width.into(), number.is_none());
    ui.put(inside.row(2), &reason, reason_style);

    let mut row = area.inset().row(3);
    if has_steps {
        if let Some(number) = &number {
            steps[3].0.push_str(number);
        }
        for (step, style) in steps {
            ui.canvas.put(row.x, row.y, " ", style);
            row.take_left(1);
            ui.put_next(&mut row, &step, style);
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
        let said = sentence_of_issue(said);
        ui.canvas.put(row.x, row.y, " ", dim);
        row.take_left(1);
        ui.put_next(&mut row, &fit(&said, room), dim);
        ui.canvas.put(row.x, row.y, " ", dim);
    }
}

#[cfg(test)]
mod tests;
