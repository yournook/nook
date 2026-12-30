use super::Issue;

fn issue(title: &str, body: &str) -> Issue {
    Issue {
        number: 52,
        url: "https://github.com/yournook/app/issues/52".to_owned(),
        title: title.to_owned(),
        body: body.to_owned(),
    }
}

fn text(title: &str, body: &str) -> String {
    issue(title, body).text()
}

#[test]
fn what_the_user_adds_is_a_paragraph_after_the_text() {
    let issue = issue("Fix it", "Now.\n");
    assert_eq!(issue.text_with(None), "Fix it\n\nNow.");
    let added = issue.text_with(Some("Keep it short."));
    assert_eq!(added, "Fix it\n\nNow.\n\nKeep it short.");
}

#[test]
fn a_cleaned_issue_cannot_control_a_terminal_and_has_a_title_of_one_line() {
    let raw = issue("Fix\n\u{1b}[31mit\tnow", "a\r\n\u{1b}]0;title\u{7}\tb\u{0}");
    assert_eq!(raw.cleaned(), issue("Fix it now", "a\n\tb"));
}

#[test]
fn the_text_is_the_title_and_the_body_if_there_is_one() {
    assert_eq!(text("Fix it", "Now.\n\nAll.\n"), "Fix it\n\nNow.\n\nAll.");
    assert_eq!(text("ログインを直す", " \n"), "ログインを直す");
}

#[test]
fn a_title_like_an_option_or_a_command_does_not_come_first() {
    assert_eq!(text("--help", ""), "Issue #52: --help");
    assert_eq!(text(" /clear", "now"), "Issue #52: /clear\n\nnow");
}
