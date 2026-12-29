//! What a person reads about the conflicts of a task with other tasks and with the base branch.
//!
//! Titles, paths, and what Git said come from outside, so each is cleaned here.

use nook_core::conflicts::{Comes, ConflictWith, OtherTask, TaskConflicts};
use nook_core::taken_in::Turned;
use nook_core::task::{TaskId, TaskState};
use nook_core::text::one_line;

/// How much there is, for a list: `1 task`, `main`, `main and 2 tasks`, or `not known`. `None` if
/// there is nothing to say.
#[must_use]
pub fn count(known: &TaskConflicts) -> Option<String> {
    let base = known.with.iter().find(|with| with.task.is_none());
    let base = base.map(|with| one_line(&with.base));
    let tasks = match known.with.iter().filter(|with| with.task.is_some()).count() {
        0 => None,
        1 => Some("1 task".to_owned()),
        several => Some(format!("{several} tasks")),
    };
    let said: Vec<_> = [base, tasks].into_iter().flatten().collect();
    if said.is_empty() {
        return known.not_known.as_ref().map(|_| "not known".to_owned());
    }
    Some(said.join(" and "))
}

/// Each conflict with its files and what becomes of it, and why Nook does not know all of them, if
/// it does not. Empty if there is nothing to say. `fix` is how a person starts a fix here, such as
/// with a key.
#[must_use]
pub fn describe(known: &TaskConflicts, fix: &str) -> String {
    let with = known.with.iter().map(|with| describe_one(with, fix));
    let not_known = known.not_known.as_ref().map(|why| {
        let what = if known.with.is_empty() {
            "conflicts not known"
        } else {
            "not known if there are more"
        };
        format!("{what}: {}", one_line(why))
    });
    let parts: Vec<_> = with.chain(not_known).collect();
    parts.join("\n\n")
}

fn describe_one(with: &ConflictWith, fix: &str) -> String {
    let base = one_line(&with.base);
    let what = with.task.as_ref().map_or_else(|| base.clone(), name);
    let mut lines = vec![format!("conflicts with {what}")];
    lines.extend(
        with.files
            .iter()
            .map(|file| format!("  {}", one_line(file))),
    );
    if with.more_files > 0 {
        lines.push(format!("  and {} more", with.more_files));
    }
    let other = with.task.as_ref().map(|other| other.id);
    let turned = other.zip(with.turned);
    let mut last = match with.comes {
        // Only one that was taken in has this, and the task comes after it already.
        Comes::AfterAnotherRun if let Some(other) = other => format!(
            "This task comes after {other} now, but its branch does not have those changes yet. A fix \
             can solve it once the gates of this run or of the next one have ended."
        ),
        Comes::AfterAMerge if let Some((other, _)) = turned => {
            format!("This task was approved without the changes of {other}.")
        }
        Comes::AfterAMerge => format!(
            "Nothing to do now. The one that is merged later gets the conflict with {base} then. \
             Before its gates, Nook can ask its agent once to solve that. Later, a fix does it."
        ),
        Comes::AfterTheAgent => format!(
            "Nothing to do now. If Nook takes {base} in before the gates, the conflict comes then, \
             and Nook can ask the agent once to solve it. Otherwise it comes with the pull request."
        ),
        Comes::BeingSolved => "Nothing to do now. The agent of this task solves it.".to_owned(),
        Comes::AfterAnotherRun => format!(
            "Nothing takes in {base} now. The conflict comes after the next run of the agent or \
             with the pull request, and a fix can solve it then."
        ),
        Comes::TakenIn => {
            let id = other.map_or_default(|other| other.to_string());
            format!("Taken in before the gates. This task comes after {id} now.")
        }
        Comes::Now => format!("{fix} lets the agent of this task solve it."),
    };
    if let Some((other, turned)) = turned {
        last += &changed_its_mind(other, turned, with.comes);
    }
    lines.push(last);
    lines.join("\n")
}

/// What has changed about the task `id`, which was taken in, and what a person can do. It follows what
/// is said about the conflict with it, which `comes` then.
fn changed_its_mind(id: TaskId, turned: Turned, comes: Comes) -> String {
    let (since, without) = match turned {
        Turned::Dropped => (
            format!("{id} was dropped since. Retry it."),
            "Without that, this",
        ),
        // Nothing leads back from there.
        Turned::Cleaned => (
            format!("{id} was cleaned since, so Nook does not follow its pull request anymore."),
            "This",
        ),
        Turned::Closed => (
            format!("the pull request of {id} was closed since. Open that again or replace it."),
            "Without that, this",
        ),
        Turned::AutoMergeOff => (
            format!(
                "the pull request of {id} does not merge by itself anymore. Merge it yourself."
            ),
            "Without that, this",
        ),
        Turned::NewCommits => {
            let solved = match comes {
                Comes::TakenIn | Comes::AfterAMerge => "",
                _ => "this conflict is solved, ",
            };
            return format!(
                " But {id} has other commits since. Once {solved}Nook has them and {id} has passed, an \
                 update of this task brings them in."
            );
        }
    };
    let shows = if comes == Comes::TakenIn {
        format!(" and shows the changes of {id} too. They stay in this branch.")
    } else {
        ".".to_owned()
    };
    format!(" But {since} {without} task can only have a pull request that is opened early{shows}")
}

/// The other task with its title, and in brackets its state and its pull request.
fn name(other: &OtherTask) -> String {
    let state = match other.state {
        TaskState::Preparing | TaskState::Running => "working".to_owned(),
        TaskState::Verifying => "the gates run".to_owned(),
        state => state.as_str().replace('_', " "),
    };
    let mut state = match (other.pull_request, other.state) {
        (None, _) => state,
        // That it passed goes without saying.
        (Some(number), TaskState::Passed) => format!("PR #{number}"),
        (Some(number), _) => format!("{state}, PR #{number}"),
    };
    if other.merges_by_itself {
        state += ", merges by itself";
    }
    format!("{} · {} ({state})", other.id, one_line(&other.title))
}

#[cfg(test)]
mod tests;
