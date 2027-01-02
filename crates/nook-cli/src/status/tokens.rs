//! What the agents used, in the words of the protocol.

use nook_core::records::status::{AgentReport, TaskReport};
use nook_protocol::tokens::{Tokens, amount, cost};

use super::section;

/// For the list: empty if no agent has started. `None` if nothing is known about any of `tasks`.
pub(super) fn column(tasks: &[&TaskReport]) -> Option<Vec<String>> {
    let totals = tasks.iter().map(|task| Some(task.tokens.as_ref()?.total));
    let totals: Vec<_> = totals.collect();
    let is_known = totals.iter().flatten().any(|total| total.count().is_some());
    let cells = { totals.into_iter() }.map(|total| total.map_or_default(amount));
    is_known.then(|| cells.collect())
}

/// One row for each run whose agent started, with what it was started for, and then the sum. Nothing
/// if no agent told anything.
pub(super) fn sections(task: &TaskReport, runs: &[AgentReport]) -> String {
    let Some(sum) = task.tokens.as_deref().filter(|sum| !sum.is_unknown()) else {
        return String::new();
    };
    let header = [
        "RUN",
        "FOR",
        "CONVERSATION",
        "TOTAL",
        "INPUT",
        "CACHE READ",
        "CACHE WRITTEN",
        "OUTPUT",
        "REASONING",
        "COST",
    ];
    let of_runs: Vec<_> = { runs.iter() }
        .filter_map(|run| {
            let name = [
                &*run.run.to_string(),
                run.purpose.words(),
                run.conversation(),
            ];
            Some(row(name, run.tokens.as_ref()?))
        })
        .collect();
    let several = of_runs.len() > 1;
    let all = several.then(|| row(["all", "", ""], sum));
    let rows: Vec<_> = [header.map(str::to_owned)]
        .into_iter()
        .chain(of_runs)
        .chain(all)
        .collect();
    section("tokens", &rows)
}

fn row([run, purpose, conversation]: [&str; 3], tokens: &Tokens) -> [String; 10] {
    let Tokens {
        total,
        input,
        // As in the terminal UI, `unknown` in a column about the cache says it.
        input_has_cache: _,
        cache_read,
        cache_written,
        output,
        reasoning,
        cost_micro_usd,
    } = *tokens;
    [
        run.to_owned(),
        purpose.to_owned(),
        conversation.to_owned(),
        amount(total),
        amount(input),
        amount(cache_read),
        amount(cache_written),
        amount(output),
        amount(reasoning),
        // Most agents tell none, so that is nothing to point out.
        { cost_micro_usd.count() }.map_or_else(|| "-".to_owned(), |_| cost(cost_micro_usd)),
    ]
}

#[cfg(test)]
mod tests;
