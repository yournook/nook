//! What the agent of a task did in each run, as the details show it.
//!
//! Each operation that Nook refused is an item of its own, from the events of the task. All
//! operations of a run are the text of one item, which is read only when it is chosen, so that
//! a long list costs nothing before.

use nook_client::text::one_line;
use nook_protocol::operation::log::Line;
use nook_protocol::operation::{Answer, Refusal};
use nook_protocol::status::{AgentReport, OperationsLog, OperationsSource, TaskDetails};
use nook_protocol::task::TaskState;

use super::{Item, ItemId, Section, Show, Tone, of_run, section};
use crate::doc::LineKind;
use crate::motion::Mark;
use crate::reader::Source;
use crate::text::sentence;

/// What is in front of an operation that Nook refused.
pub(crate) const REFUSED: &str = "✗";

/// The most characters of a row, so that a row is never split into two lines of a text.
const MOST_SHOWN: usize = 1000;

/// What is said above each list.
const CANNOT_SEE: &str = "The agent said this before each operation. nook cannot see what a \
                          script does that the agent started.";

/// The operations of every run whose agent has started, the last run first.
pub(super) fn operations(details: &TaskDetails) -> Option<Section> {
    let runs = details.agent_runs.iter().rev();
    let runs: Vec<_> = runs
        .filter(|run| run.operations.source != OperationsSource::NotStarted)
        .collect();
    let refused = runs.iter().flat_map(|run| refused(details, run));
    let lists = runs.iter().map(|run| list(details, run));
    let items: Vec<Item> = refused.chain(lists).collect();
    (!items.is_empty()).then(|| section(&heading(&runs), Tone::Busy, items))
}

/// The list of a run, if Nook heard of its operations.
fn known(run: &AgentReport) -> Option<&OperationsLog> {
    let log = run.operations.log.as_ref();
    log.filter(|_| run.operations.source == OperationsSource::Hook)
}

/// How many operations Nook refused in `runs`, and how many others there were, as far as
/// that is known.
fn heading(runs: &[&AgentReport]) -> String {
    let refused: u32 = runs.iter().map(|run| run.operations.refused).sum();
    let logs: Vec<_> = runs.iter().filter_map(|run| known(run)).collect();
    let total: usize = logs.iter().map(|log| log.total).sum();
    let in_logs = runs.iter().filter(|run| known(run).is_some());
    let refused_in_logs: usize = in_logs.map(|run| run.operations.refused as usize).sum();
    let others = total.saturating_sub(refused_in_logs);
    let is_whole = logs.len() == runs.len() && logs.iter().all(|log| !log.is_cut);
    // They are short, because the column is narrow and cuts what does not fit.
    let counts = match (refused, logs.is_empty()) {
        (0, true) => "not known".to_owned(),
        (_, true) => format!("{refused} refused, ? others"),
        (_, false) if !is_whole => format!("{refused} refused, {others}+ others"),
        (_, false) if others == 1 => format!("{refused} refused, 1 other"),
        (_, false) => format!("{refused} refused, {others} others"),
    };
    format!("What the agent did  {counts}")
}

/// An item for each of the last operations that Nook refused in `run`.
fn refused(details: &TaskDetails, run: &AgentReport) -> Vec<Item> {
    let operations = &run.operations;
    let earlier = (operations.refused as usize).saturating_sub(operations.last_refused.len());
    let of = |name: &str| of_run(details, name, run.run);
    let right = sentence(of("").trim());
    let items = operations.last_refused.iter().zip(earlier..);
    let mut items: Vec<Item> = items
        .map(|(refused, at)| {
            let (kind, about) = refused.operation.describe();
            let what = sentence(&format!("{kind}  {}", one_line(&about)));
            let Refusal { reason, instead } = &refused.refusal;
            // Each is one line, so that no command can look like a reason.
            let lines = vec![
                (LineKind::Failure, what.clone()),
                (LineKind::Plain, String::new()),
                (LineKind::Plain, sentence(&one_line(reason))),
                (LineKind::Plain, String::new()),
                (
                    LineKind::Quiet,
                    format!("The agent was told: {}", one_line(instead)),
                ),
            ];
            // The row has little room, and the rule is after what every reason begins with.
            let short = reason.split_once("because ").map_or(&**reason, |it| it.1);
            Item {
                mark: Some((Mark::Still(REFUSED), Tone::Bad)),
                right: right.clone(),
                about: Some(sentence(short)),
                title: of("Refused by nook"),
                ..Item::new(ItemId::Refused(run.run, at), what, Show::Styled(lines))
            }
        })
        .collect();
    if earlier > 0 {
        let text = format!(
            "nook refused {earlier} more before these. They are in the list of every operation, \
             marked with {REFUSED}, unless the logs were deleted.\n"
        );
        items.push(Item {
            is_dim: true,
            right,
            ..Item::new(
                ItemId::RefusedEarlier(run.run),
                format!("{earlier} more before these"),
                Show::Text(text),
            )
        });
    }
    items
}

/// Whether the agent of `run` works now.
fn is_running(details: &TaskDetails, run: &AgentReport) -> bool {
    details.task.state == TaskState::Running && run.run == details.runs
}

/// The item with every operation of `run`, or with the reason why there is none to show.
fn list(details: &TaskDetails, run: &AgentReport) -> Item {
    let is_running = is_running(details, run);
    let nothing = |text: &str, why: String| {
        let id = ItemId::Operations(run.run);
        Item::new(id, of_run(details, text, run.run), Show::Text(why))
    };
    let agent = one_line(&run.agent);
    match (run.operations.source, &run.operations.log) {
        (OperationsSource::NoKind, _) => nothing(
            "Not known, it has no kind",
            format!(
                "nook does not know what the agent {agent} did, because it has no `kind` in \
                 nook.toml. nook can ask only an agent whose kind it knows.\n"
            ),
        ),
        (OperationsSource::NoHook, _) => nothing(
            "Not known, its kind cannot tell",
            format!(
                "nook does not know what the agent {agent} did, because agents of its kind \
                 cannot report their operations.\n"
            ),
        ),
        (OperationsSource::Unheard, _) => nothing(
            "Not known, its hooks did not run",
            format!(
                "nook does not know what the agent {agent} did, because it did not run its \
                 hooks. nook could not have refused anything either.\n"
            ),
        ),
        (OperationsSource::NotStarted | OperationsSource::Hook, None) => nothing(
            "The list is not there",
            "There is no list of the operations. The logs of the task were deleted, or the \
             agent could not be started.\n"
                .to_owned(),
        ),
        (_, Some(log)) if log.total == 0 && !is_running => nothing(
            "It reported no operation",
            format!(
                "The agent {agent} reported no operation. nook cannot tell whether it did \
                 nothing.\n"
            ),
        ),
        (_, Some(log)) => {
            let at_least = if log.is_cut { "At least " } else { "" };
            Item {
                right: format!("{at_least}{}", log.total),
                note: Some(CANNOT_SEE.to_owned()),
                grows: is_running,
                ..Item::new(
                    ItemId::Operations(run.run),
                    of_run(details, "Every operation", run.run),
                    Show::Read(Source::Operations { run: run.run }),
                )
            }
        }
    }
}

/// The run whose operations are counted again and again, because the agent works.
pub(super) fn growing(details: &TaskDetails) -> Option<u32> {
    let run = details.agent_runs.last()?;
    known(run).filter(|_| is_running(details, run))?;
    Some(run.run)
}

/// Takes in how many operations the agent of `run` has done now, and whether there were more.
pub(super) fn count(details: &mut TaskDetails, run: u32, (total, is_cut): (usize, bool)) {
    let mut runs = details.agent_runs.iter_mut();
    let report = runs.find(|report| report.run == run);
    if let Some(log) = report.and_then(|report| report.operations.log.as_mut()) {
        (log.total, log.is_cut) = (total, is_cut);
    }
}

/// A row for each operation in `lines`, which are whole lines of the file. A line that cannot
/// be read is left out, as everywhere.
pub(crate) fn rows(lines: &[u8]) -> Vec<u8> {
    let mut rows = String::new();
    for line in lines.split(|&byte| byte == b'\n') {
        let row = match Line::read(line) {
            Some(Line::Operation(logged)) => {
                let mark = match logged.answer {
                    Answer::Allow => " ",
                    Answer::Refuse(_) => REFUSED,
                };
                let (kind, about) = logged.operation.describe();
                format!("{mark} {:<8}  {}", sentence(kind), one_line(&about))
            }
            Some(Line::Cut { .. }) => "  There were more, but the list was full.".to_owned(),
            Some(Line::Ended { .. }) | None => continue,
        };
        match row.char_indices().nth(MOST_SHOWN) {
            Some((end, _)) => rows.extend([&row[..end], "…"]),
            None => rows.push_str(&row),
        }
        rows.push('\n');
    }
    rows.into_bytes()
}

#[cfg(test)]
mod tests;
