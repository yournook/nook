//! All operations of a run are the text of one item, which is read only when it is chosen, so that
//! a long list costs nothing before.

use nook_client::text::one_line;
use nook_protocol::operation::log::Line;
use nook_protocol::operation::{Answer, Refusal};
use nook_protocol::status::{AgentReport, OperationsLog, OperationsSource, TaskDetails};
use nook_protocol::task::TaskState;
use nook_words::{said_by_daemon, say};

use super::{Item, ItemId, Section, Show, Tone, of_run, section};
use crate::doc::LineKind;
use crate::motion::Mark;
use crate::reader::Source;
use crate::text::sentence;

pub(crate) const REFUSED: &str = "✗";

/// In characters, so that a row is never split into two lines of a text.
const MOST_SHOWN: usize = 1000;

fn cannot_see() -> &'static str {
    say!(
        "The agent said this before each operation. nook cannot see what a script does that the agent started."
    )
}

/// The last run comes first.
pub(super) fn operations(details: &TaskDetails) -> Option<Section> {
    let runs = details.agent_runs.iter().rev();
    let runs: Vec<_> = runs
        .filter(|run| run.operations.source != OperationsSource::NotStarted)
        .collect();
    let refused = runs.iter().flat_map(|run| refused(details, run));
    let lists = runs.iter().map(|run| list(details, run));
    let items: Vec<Item> = refused.chain(lists).collect();
    (!items.is_empty()).then(|| section(&heading_of(&runs), Tone::Busy, items))
}

fn known(run: &AgentReport) -> Option<&OperationsLog> {
    let log = run.operations.log.as_ref();
    log.filter(|_| run.operations.source == OperationsSource::Hook)
}

/// Says how many others there were as far as that is known.
fn heading_of(runs: &[&AgentReport]) -> String {
    let refused: u32 = runs.iter().map(|run| run.operations.refused).sum();
    let logs: Vec<_> = runs.iter().filter_map(|run| known(run)).collect();
    let total: usize = logs.iter().map(|log| log.total).sum();
    let in_logs = runs.iter().filter(|run| known(run).is_some());
    let refused_in_logs: usize = in_logs.map(|run| run.operations.refused as usize).sum();
    let others = total.saturating_sub(refused_in_logs);
    let is_whole = logs.len() == runs.len() && logs.iter().all(|log| !log.is_cut);
    // They are short, because the column is narrow and cuts what does not fit.
    let counts = match (refused, logs.is_empty()) {
        (0, true) => say!("not known").to_owned(),
        (_, true) => say!("{refused} refused, ? others", refused),
        (_, false) if !is_whole => say!("{refused} refused, {others}+ others", refused, others),
        (_, false) => say!(
            one "{refused} refused, {count} other",
            many "{refused} refused, {count} others",
            count = others,
            refused
        ),
    };
    super::heading(say!("What the agent did"), Some(counts))
}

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
                (
                    LineKind::Plain,
                    sentence(&one_line(&said_by_daemon(reason))),
                ),
                (LineKind::Plain, String::new()),
                (
                    LineKind::Quiet,
                    say!("The agent was told: {told}", told = one_line(instead)),
                ),
            ];
            // The rule is after what every reason begins with.
            let said = said_by_daemon(reason);
            let short = said.split_once("because ").map_or(&*said, |it| it.1);
            Item {
                mark: Some((Mark::Still(REFUSED), Tone::Bad)),
                right: right.clone(),
                about: Some(sentence(short)),
                title: of(say!("Refused by nook")),
                ..Item::new(ItemId::Refused(run.run, at), what, Show::Styled(lines))
            }
        })
        .collect();
    if earlier > 0 {
        let text = say!(
            "nook refused {count} more before these. They are in the list of every operation, marked with {mark}, unless the logs were deleted.",
            count = earlier,
            mark = REFUSED
        ) + "\n";
        items.push(Item {
            is_dim: true,
            right,
            ..Item::new(
                ItemId::RefusedEarlier(run.run),
                say!("{count} more before these", count = earlier),
                Show::Text(text),
            )
        });
    }
    items
}

fn is_running(details: &TaskDetails, run: &AgentReport) -> bool {
    details.task.state == TaskState::Running && run.run == details.runs
}

fn list(details: &TaskDetails, run: &AgentReport) -> Item {
    let is_running = is_running(details, run);
    let nothing = |text: &str, why: String| {
        let id = ItemId::Operations(run.run);
        Item::new(id, of_run(details, text, run.run), Show::Text(why))
    };
    let agent = one_line(&run.agent);
    match (run.operations.source, &run.operations.log) {
        (OperationsSource::NoKind, _) => nothing(
            say!("Not known, it has no kind"),
            say!("nook does not know what the agent {agent} did, because it has no `kind` in nook.toml. nook can ask only an agent whose kind it knows.", agent) + "\n",
        ),
        (OperationsSource::NoHook, _) => nothing(
            say!("Not known, its kind cannot tell"),
            say!("nook does not know what the agent {agent} did, because agents of its kind cannot report their operations.", agent) + "\n",
        ),
        (OperationsSource::Unheard, _) => nothing(
            say!("Not known, its hooks did not run"),
            say!("nook does not know what the agent {agent} did, because it did not run its hooks. nook could not have refused anything either.", agent) + "\n",
        ),
        (OperationsSource::NotStarted | OperationsSource::Hook, None) => nothing(
            say!("The list is not there"),
            say!("There is no list of the operations. The logs of the task were deleted, or the agent could not be started.").to_owned() + "\n",
        ),
        (_, Some(log)) if log.total == 0 && !is_running => nothing(
            say!("It reported no operation"),
            say!("The agent {agent} reported no operation. nook cannot tell whether it did nothing.", agent) + "\n",
        ),
        (_, Some(log)) => {
            let total = log.total;
            Item {
                right: if log.is_cut {
                    say!("At least {count}", count = total)
                } else {
                    total.to_string()
                },
                note: Some(cannot_see().to_owned()),
                grows: is_running,
                ..Item::new(
                    ItemId::Operations(run.run),
                    of_run(details, say!("Every operation"), run.run),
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

pub(super) fn count(details: &mut TaskDetails, run: u32, (total, is_cut): (usize, bool)) {
    let mut runs = details.agent_runs.iter_mut();
    let report = runs.find(|report| report.run == run);
    if let Some(log) = report.and_then(|report| report.operations.log.as_mut()) {
        (log.total, log.is_cut) = (total, is_cut);
    }
}

/// `lines` are whole lines of the file. A line that cannot be read is left out, as everywhere.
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
            Some(Line::Cut { .. }) => {
                format!("  {}", say!("There were more, but the list was full."))
            }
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
