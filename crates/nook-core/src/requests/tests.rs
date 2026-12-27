use super::{AskedBy, AskedPart, Requests};

fn requests(first: Option<&str>, later: &[Option<&str>]) -> Requests {
    let mut requests = Requests::new(first.map(str::to_owned));
    for prompt in later {
        requests.add(*prompt);
    }
    requests
}

#[test]
fn a_new_text_comes_last_after_everything_that_was_asked_before() {
    let requests = requests(Some("Fix it\n\n## Tasks\n"), &[Some("b"), Some("c\n")]);
    assert_eq!(
        requests.text("c\n"),
        "The user runs this task again and adds to what they asked for. The oldest part is \
         first, and what they ask for now is at the end. If two parts disagree, the later \
         one counts.\n\
         \n## What the user asked for\n\nFix it\n\n## Tasks\n\
         \n## What the user asked for after that\n\nb\n\
         \n## What the user asks for now\n\nc"
    );
}

#[test]
fn the_first_request_alone_is_unchanged() {
    assert_eq!(requests(Some("a\n"), &[]).text("a\n"), "a\n");
    // A retry without a text after one that had one.
    let again = requests(Some("a\n"), &[Some("b"), Some("a\n")]);
    assert_eq!(again.text("a\n"), "a\n");
    // An agent that did not have the others has to be told them.
    let whole = again.whole("a\n");
    assert!(whole.contains("\n## What the user asked for after that\n\nb\n"));
    assert!(whole.ends_with("\n## What the user asks for now\n\na"));
    assert_eq!(requests(Some("a\n"), &[]).whole("a\n"), "a\n");
}

#[test]
fn the_only_request_needs_no_heading_also_if_the_task_began_without_one() {
    assert_eq!(requests(None, &[Some("b\n")]).text("b\n"), "b\n");
    let two = requests(None, &[None, Some("b"), Some("c")]).text("c");
    assert!(two.contains("\n## What the user asked for after that\n\nb\n"));
    assert!(two.ends_with("\n## What the user asks for now\n\nc"));
}

#[test]
fn a_task_that_began_without_a_prompt_has_no_first_one_that_stands_for_all() {
    let part = |text: &str, run| AskedPart {
        text: text.to_owned(),
        by: AskedBy::User,
        run: Some(run),
    };
    let requests = Requests::of(&[part("go on", 2), part("b", 3)]);
    // The words of the second run again. The agent must not lose what came between.
    let told = requests.text("go on");
    assert!(told.contains("\n\nb\n"), "{told}");
    assert!(told.ends_with("\n## What the user asks for now\n\ngo on"));
}

#[test]
fn a_text_that_a_run_only_repeats_is_there_once() {
    // The third run has no text of its own, and the others are conversations.
    let runs = [Some("b"), Some("b"), Some("a"), Some("a"), Some("c")];
    assert_eq!(
        requests(Some("a"), &runs),
        requests(Some("a"), &[Some("b"), Some("c")])
    );
    // The same words for another retry are still what the user asks for now.
    let words = requests(Some("a"), &[Some("go on"), Some("go on")]).text("go on");
    assert_eq!(words.matches("go on").count(), 1);
    let after_another = requests(Some("a"), &[Some("go on"), Some("b"), Some("go on")]);
    assert_eq!(after_another.text("go on").matches("go on").count(), 2);
}
