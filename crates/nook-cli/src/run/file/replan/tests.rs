use nook_core::records::task::TaskId;
use nook_core::service::file_plan::Key;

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
