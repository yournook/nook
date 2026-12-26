//! What a task was asked besides the prompts of its runs, and the order in which all of it was
//! added.

use nook_core::requests::AskedPart;
use nook_core::status::{AgentReport, TaskDetails};

use super::{Line, all_lines, blank, quiet};
use crate::doc::LineKind;

/// Whether `part` is what the user wrote when they started `run`. It is with that run then.
fn is_prompt_of(part: &AskedPart, run: &AgentReport) -> bool {
    part.run == Some(run.run) && run.prompt.as_ref() == Some(&part.text)
}

/// What was asked last, if it is not the prompt of a run: it was added for an automatic retry.
pub(super) fn added_last(details: &TaskDetails) -> Option<&str> {
    let last = details.asked.last()?;
    let has_run = { details.agent_runs.iter() }.any(|run| is_prompt_of(last, run));
    (!has_run).then_some(last.text.as_str())
}

/// What the next automatic retry is told, which is above the runs, with an empty row after it.
pub(super) fn for_the_next_run(asked: &[AskedPart]) -> Vec<Line> {
    let waits = asked.iter().filter(|part| part.run.is_none());
    let mut lines = Vec::new();
    for part in waits {
        lines.push((LineKind::File, format!("from {}", part.origin())));
        lines.extend(all_lines(LineKind::Plain, &part.text));
        lines.push(blank());
    }
    lines
}

/// What was added for `run` before it began, unless its prompt has it: that of a fix does, and
/// that of an automatic retry is empty.
pub(super) fn added_for(asked: &[AskedPart], run: &AgentReport) -> Vec<Line> {
    let prompt = run.prompt.as_deref().unwrap_or_default();
    let of_run =
        |part: &&AskedPart| part.run == Some(run.run) && !prompt.contains(part.text.trim());
    let mut lines = Vec::new();
    for part in asked.iter().filter(of_run) {
        lines.push(quiet("The user added for this run:"));
        lines.extend(all_lines(LineKind::Plain, &part.text));
    }
    lines
}

/// One row for each part, in the order in which it was added, if there is more than one.
pub(super) fn in_order(asked: &[AskedPart]) -> Vec<Line> {
    if asked.len() < 2 {
        return Vec::new();
    }
    let mut lines = vec![
        blank(),
        (LineKind::File, "in the order it was asked".to_owned()),
    ];
    for (number, part) in (1..).zip(asked) {
        let first = part.text.trim_start().lines().next().unwrap_or_default();
        let row = format!("{number}  {}: {first}", part.origin());
        lines.push((LineKind::Plain, row));
    }
    lines
}

#[cfg(test)]
mod tests {
    use nook_core::requests::{AskedBy, AskedPart};
    use nook_core::status::TaskDetails;
    use nook_core::task::TaskState;

    use crate::asked::{lines, name};
    use crate::fixtures::*;

    fn details(asked: &[(&str, AskedBy, Option<u32>)], prompts: &[Option<&str>]) -> TaskDetails {
        let part = |&(text, by, run): &(&str, AskedBy, Option<u32>)| AskedPart {
            text: text.to_owned(),
            by,
            run,
        };
        let runs = (1..).zip(prompts).map(|(run, prompt)| match prompt {
            Some(prompt) => agent_run(run, "claude", prompt, prompt),
            None => resumed_run(run, None),
        });
        let overview = task(1, TaskState::Failed, "test: exit code 1", 60);
        let mut details = asked_in(results(&overview), runs.collect()).details;
        details.asked = asked.iter().map(part).collect();
        details
    }

    fn shown(details: &TaskDetails) -> String {
        let lines = lines(details, false)
            .into_iter()
            .map(|(_, line)| line + "\n");
        lines.collect()
    }

    #[test]
    fn what_waits_for_the_next_retry_is_above_the_runs_and_names_the_task() {
        let asked = [
            ("Fix a", AskedBy::Issue, Some(1)),
            ("\nKeep b\nand c\n", AskedBy::User, None),
        ];
        let details = details(&asked, &[Some("Fix a")]);
        let shown = shown(&details);

        assert_eq!(name(&details), "Keep b");
        let top = "from the user, for the next run\n\nKeep b\nand c\n\n";
        assert!(shown.starts_with(top), "{shown}");
        let order = "\n\nin the order it was asked\n\
                     1  the issue, for run 1: Fix a\n\
                     2  the user, for the next run: Keep b\n";
        assert!(shown.ends_with(order), "{shown}");
    }

    #[test]
    fn what_was_added_for_an_automatic_retry_is_with_its_run() {
        let asked = [
            ("Fix a", AskedBy::User, Some(1)),
            ("Keep b", AskedBy::User, Some(2)),
        ];
        let details = details(&asked, &[Some("Fix a"), None]);
        let shown = shown(&details);

        assert_eq!(name(&details), "Keep b");
        let added = "\nThe user added for this run:\nKeep b\n";
        assert_eq!(shown.matches(added).count(), 1, "{shown}");
        assert!(shown.find(added) < shown.find("\nrun 1 "), "{shown}");
        assert!(!shown.contains("without a text"), "{shown}");
        assert!(!shown.contains("next run"), "{shown}");
    }

    #[test]
    fn a_fix_names_the_task_until_something_is_added_for_the_next_retry() {
        let mut asked = vec![
            ("Fix a", AskedBy::User, Some(1)),
            ("Keep b", AskedBy::User, Some(2)),
        ];
        let named = |asked: &[_]| {
            let mut details = details(asked, &[Some("Fix a"), None]);
            let fix = fix_run(3, "claude", "Fix what is wrong", "Fix what is wrong");
            details.agent_runs.push(fix);
            name(&details)
        };
        assert_eq!(named(&asked), "fix: CI failed: test, conflict with main");
        asked.push(("Keep c", AskedBy::User, None));
        assert_eq!(named(&asked), "Keep c");
    }

    #[test]
    fn a_text_that_an_earlier_run_had_too_can_be_what_was_asked_last() {
        let (a, b) = (Some("Fix a"), Some("Fix b"));
        let mut asked = vec![
            ("Fix a", AskedBy::User, Some(1)),
            ("Fix b", AskedBy::User, Some(2)),
        ];
        // A retry without a text of its own has the first one again, which adds no part.
        assert_eq!(name(&details(&asked, &[a, b, a])), "Fix a");
        assert_eq!(name(&details(&asked, &[a, b])), "Fix b");
        asked.push(("Fix a", AskedBy::User, None));
        assert_eq!(name(&details(&asked, &[a, b])), "Fix a");
    }

    #[test]
    fn a_prompt_of_a_run_is_shown_once_and_one_part_needs_no_order() {
        let one = details(&[("Fix a", AskedBy::User, Some(1))], &[Some("Fix a")]);
        assert_eq!(shown(&one), "Fix a\n");

        let asked = [
            ("Fix a", AskedBy::User, Some(1)),
            ("Fix b\nnow", AskedBy::User, Some(2)),
        ];
        let two = details(&asked, &[Some("Fix a"), Some("Fix b\nnow")]);
        assert_eq!(name(&two), "Fix b");
        let shown = shown(&two);
        assert!(!shown.contains("The user added"), "{shown}");
        assert_eq!(shown.matches("Fix b\nnow\n").count(), 1, "{shown}");
        assert!(
            shown.contains("\n2  the user, for run 2: Fix b\n"),
            "{shown}"
        );
    }
}
