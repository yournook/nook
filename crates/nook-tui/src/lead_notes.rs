//! What there is to know about a lead beside its terminal: what `nook lead` says before and after it.

use nook_client::clock::Now;
use nook_client::lead::{change, did};
use nook_client::text::one_line;
use nook_core::protocol::{ClearedLead, Lead, LeadChange, LeadCopy, LeadDid, LeadKey, LeadTask};
use nook_core::ui_settings::Keys;

use crate::doc::LineKind;
use crate::form::sentence;
use crate::keys::{fill, goes_on};
use crate::lead_talk::{LeadTalk, Over, Phase};
use crate::machine::Machine;

/// How many digits of a commit are shown.
const SHORT: usize = 12;

type Line = (LineKind, String);

/// Everything there is to know about `lead`, with an empty line between its parts. What matters
/// most is first. `has_board` says whether its project or its group is still in Nook.
pub(crate) fn lines(
    lead: &LeadTalk,
    machine: &Machine,
    keys: &Keys,
    has_board: bool,
    clock: Now<'_>,
) -> Vec<Line> {
    let host = machine.host();
    let changes = |all: &[LeadChange]| -> Vec<Line> {
        // The last one is the news.
        let all = all.iter().rev();
        all.flat_map(|it| change(&lead.of, it, host.as_deref()))
            .map(|line| (LineKind::Waits, line))
            .collect()
    };
    let quiet = |text: &str| vec![(LineKind::Quiet, machine.commands_in(text))];
    let mut parts = vec![over(lead, machine, keys, has_board)];
    if let Some(why) = &lead.not_cleared {
        let said = "The daemon did not clear the conversation, or did not say so.".to_owned();
        parts.push(vec![
            (LineKind::Failure, said),
            (LineKind::Failure, sentence(why)),
        ]);
    }
    if let Some(problem) = &lead.problem {
        let why = format!("The daemon cannot say how the lead stands: {problem}");
        parts.push(vec![(LineKind::Failure, why)]);
    }
    if let Phase::Over(Over::Cleared(cleared)) = &lead.phase {
        let ClearedLead {
            said,
            changes: made,
            tasks: added,
            did,
            ..
        } = &**cleared;
        let mut all = lead.said.clone();
        all.extend(said.iter().filter(|it| !lead.said.contains(it)).cloned());
        parts.push(sentences(&all));
        parts.extend(by_itself(did, clock));
        parts.extend([changes(made), tasks(added)]);
    } else {
        parts.push(sentences(&lead.said));
        if let Some(now) = &lead.lead {
            parts.push(sentences(&now.plans));
            parts.push(still_runs(now));
            parts.extend(by_itself(&now.did, clock));
            parts.push(changes(&now.changes));
            parts.push(tasks(&now.tasks));
            parts.push(copies(now));
        }
    }
    parts.push(quiet(
        "The lead is given a copy of each project to read, without what is not committed and \
         without other branches. What it changes there is taken away, kept, and shown here.",
    ));
    parts.push(quiet(&format!(
        "{}, `{} list` lists its conversations.",
        place(&lead.of),
        command(&lead.of)
    )));
    parts.retain(|part| !part.is_empty());
    parts.join(&(LineKind::Plain, String::new()))
}

/// What a person has to know first, for the one row beside the terminal, and how much there is. A
/// program that still runs keeps the lead from everything else, and the rest can wait.
pub(crate) fn news(lead: &LeadTalk, machine: &Machine, clock: Now<'_>) -> Option<(String, usize)> {
    let host = machine.host();
    let now = lead.lead.as_ref();
    let changes = now.map_or(&[][..], |now| &now.changes);
    let plans = now.map_or(&[][..], |now| &now.plans);
    let runs = now.and_then(|now| now.still_runs.as_ref());
    let new = now.into_iter().flat_map(|now| &now.did);
    let new: Vec<_> = new.filter(|did| did.is_new).collect();
    let count = lead.said.len()
        + new.len()
        + plans.len()
        + changes.len()
        + usize::from(runs.is_some())
        + usize::from(lead.problem.is_some())
        + usize::from(lead.not_cleared.is_some());
    let taken_away = changes.last().and_then(|last| {
        let lines = change(&lead.of, last, host.as_deref());
        lines.into_iter().next()
    });
    let first = { lead.not_cleared.clone() }
        .or_else(|| lead.problem.clone())
        .or_else(|| runs.cloned())
        .or(taken_away)
        // It waits for an answer, and what is said is only to know.
        .or_else(|| plans.last().cloned())
        .or_else(|| new.last().map(|it| did(it, clock)))
        .or_else(|| lead.said.last().cloned())?;
    Some((one_line(&first), count))
}

/// The command that talks with the lead `of` a project or a group.
fn command(of: &LeadKey) -> String {
    match of {
        LeadKey::Project(_) => "nook lead".to_owned(),
        LeadKey::Group(id) => format!("nook lead --group {id}"),
    }
}

/// Where that command is about it.
fn place(of: &LeadKey) -> &'static str {
    match of {
        LeadKey::Project(_) => "In the directory of the project",
        LeadKey::Group(_) => "In any directory",
    }
}

/// How a person gets all of the conversation `number` with the lead `of` a project or a group.
pub(crate) fn prints(of: &LeadKey, number: u32) -> String {
    let (place, command) = (place(of), command(of));
    format!("{place}, `{command} log {number}` prints what was on its screen.")
}

/// Why the lead cannot be talked to now, and what helps.
fn over(lead: &LeadTalk, machine: &Machine, keys: &Keys, has_board: bool) -> Vec<Line> {
    let Phase::Over(why) = &lead.phase else {
        return Vec::new();
    };
    let conversation = lead.lead.as_ref().map(|it| it.conversation);
    let is_kept = |number: u32| {
        let label = one_line(&lead.label);
        if has_board {
            let opens = fill(keys, "<board.closed> lists it and <closed.open> opens it.");
            return format!("On the board of {label}, {opens}");
        }
        // No command prints it then.
        let folder = match &lead.of {
            LeadKey::Project(name) => format!("projects/{name}"),
            LeadKey::Group(id) => format!("groups/{id}"),
        };
        format!(
            "{label} is not in Nook anymore. What was on its screen is kept in the directory of \
             Nook, in leads/{folder}/conversations/{number}."
        )
    };
    let key = goes_on(keys);
    let lines = match why {
        // Its commands and paths are those of the other machine already.
        Over::Refused(why) => {
            return vec![
                (LineKind::Failure, "The lead did not start.".to_owned()),
                (LineKind::Failure, sentence(why)),
                (LineKind::Plain, format!("{key} tries again.")),
            ];
        }
        Over::Ended => {
            let mut lines = vec![(
                LineKind::Waits,
                format!("The program of the lead has ended. {key} starts it again."),
            )];
            lines.extend(conversation.map(|it| (LineKind::Plain, prints(&lead.of, it))));
            lines
        }
        Over::Replaced => {
            let before = conversation.unwrap_or_default();
            let why = match &lead.of {
                LeadKey::Project(_) => "somebody cleared it",
                LeadKey::Group(_) => "somebody cleared it or a project left the group",
            };
            vec![
                (
                    LineKind::Waits,
                    format!("Conversation {before} is over, for example because {why}."),
                ),
                (LineKind::Plain, is_kept(before)),
                (
                    LineKind::Plain,
                    format!("{key} goes to the next one, and begins it if nobody has."),
                ),
            ]
        }
        Over::Cleared(cleared) => {
            let number = cleared.conversation;
            vec![
                (
                    LineKind::Added,
                    format!("Conversation {number} is cleared."),
                ),
                (LineKind::Plain, is_kept(number)),
                (LineKind::Plain, format!("{key} begins a new one.")),
            ]
        }
    };
    let commands = |(kind, line): Line| (kind, machine.commands_in(&line));
    lines.into_iter().map(commands).collect()
}

fn sentences(said: &[String]) -> Vec<Line> {
    let lines = said.iter().map(|it| (LineKind::Waits, one_line(it)));
    lines.collect()
}

fn still_runs(lead: &Lead) -> Vec<Line> {
    let what = lead.still_runs.iter();
    what.map(|what| {
        let what = one_line(what);
        let text = format!(
            "Nook could not stop the program of the lead, and {what}. The next start tries that \
             again, and starts the lead only once it is over."
        );
        (LineKind::Failure, text)
    })
    .collect()
}

/// What the lead did without being asked, the newest first: what the person has not seen yet, and the
/// rest.
fn by_itself(all: &[LeadDid], now: Now<'_>) -> [Vec<Line>; 2] {
    let part = |is_new, title: &str, kind| {
        let of_it = all.iter().rev().filter(|it| it.is_new == is_new);
        let mut lines: Vec<Line> = of_it.map(|it| (kind, did(it, now))).collect();
        if !lines.is_empty() {
            lines.insert(0, (LineKind::Plain, title.to_owned()));
        }
        lines
    };
    [
        part(
            true,
            "The lead did this by itself since you looked last:",
            LineKind::Waits,
        ),
        part(false, "It did this by itself before:", LineKind::Added),
    ]
}

/// The tasks that the lead has made, the newest first.
fn tasks(all: &[LeadTask]) -> Vec<Line> {
    let lines = all.iter().rev().map(|it| (LineKind::Added, it.line()));
    lines.collect()
}

/// What the lead was given to read.
fn copies(lead: &Lead) -> Vec<Line> {
    let mut lines = vec![(
        LineKind::Plain,
        format!(
            "This is conversation {}, with {}.",
            lead.conversation,
            one_line(&lead.agent)
        ),
    )];
    for copy in &lead.copies {
        let (label, branch) = (one_line(&copy.label), one_line(&copy.branch));
        lines.push(match short(copy) {
            Some(commit) => (
                LineKind::Plain,
                format!("It reads {label}: {branch} at {commit}"),
            ),
            None => (LineKind::Waits, format!("It cannot read {label} now.")),
        });
        lines.extend({ copy.why.iter() }.map(|why| (LineKind::Waits, one_line(why))));
    }
    lines
}

fn short(copy: &LeadCopy) -> Option<&str> {
    let commit = copy.commit.as_deref()?;
    Some(commit.get(..SHORT).unwrap_or(commit))
}

#[cfg(test)]
mod tests;
