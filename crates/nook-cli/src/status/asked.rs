//! What a task was asked, part by part, in the details of `nook status`.

use std::fmt::Write as _;

use nook_core::requests::{AskedBy, AskedPart};
use nook_core::status::AgentReport;

use super::indented;

/// Whether `asked` is only what the user wrote for the first run, which is with that run.
fn is_only_the_first(asked: &[AskedPart]) -> bool {
    matches!(asked, [one] if one.by == AskedBy::User && one.run == Some(1))
}

/// Each part, with who wrote it and for which run, in the order in which it was added.
pub(super) fn sections(asked: &[AskedPart]) -> String {
    let mut text = String::new();
    if is_only_the_first(asked) {
        return text;
    }
    for part in asked {
        let _ = write!(
            text,
            "\nasked by {}\n{}",
            part.origin(),
            indented(&part.text)
        );
    }
    text
}

/// Whether [`sections`] has the prompt of `run`, so that it is not shown twice.
pub(super) fn has_prompt_of(asked: &[AskedPart], run: &AgentReport) -> bool {
    let is_that =
        |part: &AskedPart| part.run == Some(run.run) && Some(&part.text) == run.prompt.as_ref();
    !is_only_the_first(asked) && asked.iter().any(is_that)
}

#[cfg(test)]
mod tests {
    use nook_core::requests::{AskedBy, AskedPart};

    use super::sections;

    fn part(text: &str, by: AskedBy, run: Option<u32>) -> AskedPart {
        AskedPart {
            text: text.to_owned(),
            by,
            run,
        }
    }

    #[test]
    fn each_part_is_there_in_order_unless_it_is_only_the_prompt_of_the_first_run() {
        assert_eq!(sections(&[]), "");
        assert_eq!(sections(&[part("a", AskedBy::User, Some(1))]), "");
        assert_eq!(
            sections(&[part("a", AskedBy::Issue, Some(1))]),
            "\nasked by the issue, for run 1\n  a\n"
        );
        // The task began as a conversation without a prompt.
        assert_eq!(
            sections(&[part("a", AskedBy::User, Some(2))]),
            "\nasked by the user, for run 2\n  a\n"
        );
        let two = [
            part("a", AskedBy::User, Some(1)),
            part("b\nc", AskedBy::User, None),
        ];
        assert_eq!(
            sections(&two),
            "\nasked by the user, for run 1\n  a\n\
             \nasked by the user, for the next run\n  b\n  c\n"
        );
    }
}
