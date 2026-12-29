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
    assert_eq!(
        sections(&[part("a", AskedBy::Lead, Some(1))]),
        "\nasked by the lead, for run 1\n  a\n"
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
