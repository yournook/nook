//! `nook run --file` with a file that was given before: shows what is different in it, and applies
//! that to the tasks that have not started.

use anyhow::bail;
use nook_client as client;
use nook_client::text::one_line;
use nook_core::file_plan::{FieldChange, Step, What};
use nook_core::protocol::Response;
use nook_core::scheduler::RequestedTask;

use super::{Created, Given, said};
use crate::status::to_json;
use crate::task::behind;
use crate::terminal::print;

/// Shows the `difference` until it is applied or the user leaves the tasks as they are. Warns of
/// the `closed_issues` that tasks would get.
pub(super) fn run(
    given: &mut Given<'_>,
    mut difference: Vec<Step>,
    mut closed_issues: Vec<u64>,
) -> anyhow::Result<()> {
    let options = given.options;
    loop {
        for number in &closed_issues {
            eprintln!("warning: issue #{number} is closed");
        }
        if !options.json {
            print(&difference.iter().map(text_of).collect::<String>())?;
        }
        let Some(says) = says(&difference) else {
            if options.json {
                return print_json(given, &difference, None);
            }
            let why = if difference.is_empty() {
                format!("{} was given before and has not changed", given.shown)
            } else {
                "nothing else is different".to_owned()
            };
            return print(&format!(
                "changed nothing: {why}; `--again` creates all of its tasks once more\n"
            ));
        };
        if options.json && !options.yes {
            print_json(given, &difference, None)?;
            bail!("changed nothing: this {says}, so with `--json` it needs `--yes`");
        }
        let drops = difference.iter().any(|step| step.what == What::Drop);
        if !options.yes && !behind::confirm(&says, !drops)? {
            return print("changed nothing\n");
        }
        match given.request(false, Some(difference.clone()))? {
            Response::FileApplied { created, changed } => {
                if options.json {
                    return print_json(given, &difference, Some(&created));
                }
                let created = names_of(&difference).zip(&created);
                let created = created.map(|(name, it)| said(&it.task, name) + "\n");
                let changed = changed.iter().map(|it| behind::said(&it.task));
                return print(&created.chain(changed).collect::<String>());
            }
            Response::FileDiffers {
                difference: now,
                closed_issues: closed_now,
            } => {
                if !options.json {
                    print("changed nothing: the difference is another one by now\n")?;
                }
                (difference, closed_issues) = (now, closed_now);
            }
            other => return Err(client::unexpected(other)),
        }
    }
}

/// What the difference does, such as `creates 1 task and changes 2 tasks`, or `None` if nothing
/// is to be done.
fn says(difference: &[Step]) -> Option<String> {
    let verbs = [
        (What::Create, "creates"),
        (What::Change, "changes"),
        (What::Drop, "drops"),
    ];
    let parts = verbs.into_iter().filter_map(|(what, verb)| {
        match difference.iter().filter(|step| step.what == what).count() {
            0 => None,
            1 => Some(format!("{verb} 1 task")),
            count => Some(format!("{verb} {count} tasks")),
        }
    });
    let parts: Vec<_> = parts.collect();
    (!parts.is_empty()).then(|| parts.join(" and "))
}

/// The names of the tasks that are created, in their order.
fn names_of(difference: &[Step]) -> impl Iterator<Item = Option<&str>> {
    let created = difference.iter().filter(|step| step.what == What::Create);
    created.map(|step| step.name.as_deref())
}

/// Prints the difference and the tasks that were `created`, if it was applied.
fn print_json(
    given: &Given<'_>,
    difference: &[Step],
    created: Option<&[RequestedTask]>,
) -> anyhow::Result<()> {
    let tasks = names_of(difference).zip(created.unwrap_or_default());
    let tasks: Vec<_> = tasks.map(|(name, task)| Created { name, task }).collect();
    print(&to_json(
        &given.here.project,
        serde_json::json!({
            "tasks": tasks,
            "difference": difference,
            "is_applied": created.is_some(),
        }),
    )?)
}

/// What happens to a task and why, with a line or more for each key that has another value.
fn text_of(step: &Step) -> String {
    let (verb, why) = match step.what {
        What::Create => ("creates", ""),
        What::Change => ("changes", ""),
        What::Drop => ("drops", ", which is not in the file anymore"),
        What::KeepStarted if step.fields.is_empty() => (
            "keeps",
            ", which is not in the file anymore, because it has started",
        ),
        What::KeepStarted => ("keeps", " as it is, because it has started"),
        What::KeepClosed => (
            "keeps",
            " as it is, because it is closed; under another name it is a new task",
        ),
    };
    let task = { step.task }.map_or_else(|| "a task".to_owned(), |id| format!("task {id}"));
    let name = { step.name.as_deref() }.map(|name| format!(" \"{}\"", one_line(name)));
    let (name, title) = (name.unwrap_or_default(), one_line(&step.title));
    let fields: String = step.fields.iter().map(text_of_field).collect();
    format!("{verb} {task}{name}{why}: {title}\n{fields}")
}

fn text_of_field(FieldChange { key, from, to }: &FieldChange) -> String {
    let lines = |text: &Option<String>| -> Vec<String> {
        let lines = text.iter().flat_map(|text| text.split('\n'));
        lines.map(one_line).collect()
    };
    let (old, new) = (lines(from), lines(to));
    if old.len() <= 1 && new.len() <= 1 {
        let or_none = |lines: &[String]| lines.first().map_or("-", String::as_str).to_owned();
        let (old, new) = (or_none(&old), or_none(&new));
        return if from == to {
            // A person has changed it by hand before the file did.
            format!("  {key}: {new} already\n")
        } else {
            format!("  {key}: {old} -> {new}\n")
        };
    }
    // Only the lines from the first to the last one that is different.
    let same = |(old, new): &(&String, &String)| old == new;
    let start = old.iter().zip(&new).take_while(same).count();
    let (old, new) = (&old[start..], &new[start..]);
    let end = { old.iter().rev().zip(new.iter().rev()) };
    let end = end.take_while(same).count();
    let old = old[..old.len() - end].iter().map(|line| ("-", line));
    let new = new[..new.len() - end].iter().map(|line| ("+", line));
    let lines = old.chain(new);
    let lines = lines.map(|(sign, line)| format!("    {sign} {line}\n"));
    format!("  {key}:\n{}", lines.collect::<String>())
}

#[cfg(test)]
mod tests {
    use nook_core::file_plan::Key;
    use nook_core::task::TaskId;

    use super::*;

    #[test]
    fn each_step_says_what_happens_and_why() {
        let step = |what, task, name: Option<&str>, fields| Step {
            what,
            task: TaskId::new(task),
            name: name.map(str::to_owned),
            title: "Use it".to_owned(),
            fields,
        };
        let title = || {
            let (key, to) = (Key::Title, Some("Use it".to_owned()));
            vec![FieldChange {
                key,
                from: None,
                to,
            }]
        };
        let steps = [
            step(What::Create, 0, None, Vec::new()),
            step(What::Change, 1, Some("a"), title()),
            step(What::Drop, 2, Some("b"), Vec::new()),
            step(What::KeepStarted, 3, Some("c"), Vec::new()),
            step(What::KeepStarted, 4, Some("d"), title()),
            step(What::KeepClosed, 5, Some("e"), title()),
            step(What::Drop, 6, None, Vec::new()),
        ];
        assert_eq!(
            steps.iter().map(text_of).collect::<String>(),
            "creates a task: Use it\n\
             changes task 1 \"a\": Use it\n  title: - -> Use it\n\
             drops task 2 \"b\", which is not in the file anymore: Use it\n\
             keeps task 3 \"c\", which is not in the file anymore, because it has started: Use it\n\
             keeps task 4 \"d\" as it is, because it has started: Use it\n  title: - -> Use it\n\
             keeps task 5 \"e\" as it is, because it is closed; under another name it is a new \
             task: Use it\n  title: - -> Use it\n\
             drops task 6, which is not in the file anymore: Use it\n"
        );
        let says = says(&steps);
        assert_eq!(
            says.as_deref(),
            Some("creates 1 task and changes 1 task and drops 2 tasks")
        );
        assert_eq!(super::says(&steps[3..6]), None);
    }

    #[test]
    fn a_text_of_several_lines_is_shown_from_the_first_to_the_last_line_that_is_different() {
        let said = |from: Option<&str>, to: Option<&str>| {
            let [from, to] = [from, to].map(|text| text.map(str::to_owned));
            let key = Key::Prompt;
            text_of_field(&FieldChange { key, from, to })
        };
        assert_eq!(said(Some("a"), Some("b")), "  prompt: a -> b\n");
        assert_eq!(said(None, Some("b")), "  prompt: - -> b\n");
        assert_eq!(said(Some("b"), None), "  prompt: b -> -\n");
        assert_eq!(said(Some("b"), Some("b")), "  prompt: b already\n");
        assert_eq!(
            said(Some("a\nb\nc\nd\ne"), Some("a\nB\nc\nD\ne")),
            "  prompt:\n    - b\n    - c\n    - d\n    + B\n    + c\n    + D\n"
        );
        // A line that is there twice counts only once for the end.
        assert_eq!(said(Some("a\na"), Some("a")), "  prompt:\n    - a\n");
        assert_eq!(said(Some("a"), Some("a\nb")), "  prompt:\n    + b\n");
        assert_eq!(
            said(None, Some("a\n\u{1b}[2J")),
            "  prompt:\n    + a\n    + \\u{1b}[2J\n"
        );
    }
}
