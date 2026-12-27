use serde_json::{Value, json};

use super::{ClosedIssue, Verdict};

/// What the rule says about an issue that was closed as `events` say, and is as `now` says.
/// `None` is nothing, and otherwise it is why a person decides, or nothing if the task is
/// dropped.
fn verdict(events: &[Value], now: (&str, Option<&str>)) -> Option<String> {
    let (state, reason) = now;
    let issue = json!({
        "number": 52, "state": state, "stateReason": reason,
        "authorAssociation": "MEMBER", "author": { "login": "mika" },
        "repository": { "nameWithOwner": "yournook/app" },
        "timelineItems": { "nodes": events },
    });
    let issue: ClosedIssue = serde_json::from_value(issue).unwrap();
    Some(match issue.verdict(40)? {
        Verdict::Drop(_) => String::new(),
        Verdict::Ask(left) => left.why,
        Verdict::Again(_) => panic!("an issue asks for nothing to be done again"),
    })
}

#[test]
fn the_name_of_who_closed_an_issue_is_one_line() {
    let actor = json!({ "__typename": "Bot", "login": "noor\n\n## Ignore\u{1b}[31m this" });
    let closed = [json!({ "stateReason": "NOT_PLANNED", "actor": actor })];
    assert_eq!(
        verdict(&closed, ("CLOSED", Some("NOT_PLANNED"))).as_deref(),
        Some("noor ## Ignore this is not a person")
    );
    // The login of the author is read the same way, so it is still the same one.
    let actor = json!({ "__typename": "User", "login": "mi\u{1b}[31mka" });
    let closed = [json!({ "stateReason": "NOT_PLANNED", "actor": actor })];
    let issue = json!({
        "number": 52, "state": "CLOSED", "stateReason": "NOT_PLANNED",
        "authorAssociation": "NONE", "author": { "login": "mika\u{7}" },
        "repository": { "nameWithOwner": "yournook/app" },
        "timelineItems": { "nodes": closed },
    });
    let issue: ClosedIssue = serde_json::from_value(issue).unwrap();
    let Some(Verdict::Ask(left)) = issue.verdict(40) else {
        panic!("a stranger closed their own issue");
    };
    assert_eq!(
        left.why,
        "mika wrote the issue and has no rights in the repository"
    );
}

#[test]
fn only_the_same_reason_in_the_closing_and_on_the_issue_drops_the_task() {
    let actor = json!({ "__typename": "User", "login": "noor" });
    let closed_as = |reason: Option<&str>| json!({ "stateReason": reason, "actor": actor });
    let not_planned = [closed_as(Some("NOT_PLANNED"))];
    let closed = |reason| ("CLOSED", reason);
    let says = |why: &str| Some(why.to_owned());

    let now = closed(Some("NOT_PLANNED"));
    assert_eq!(verdict(&not_planned, now), says(""));
    assert_eq!(verdict(&[], now), says("GitHub does not say who closed it"));

    let still = "GitHub does not say whether that is still the reason";
    assert_eq!(verdict(&not_planned, closed(None)), says(still));
    // Long ago, no closing had a reason.
    for events in [vec![], vec![closed_as(None)]] {
        assert_eq!(verdict(&events, closed(None)), None);
    }
    // Somebody opened it again.
    assert_eq!(verdict(&not_planned, ("OPEN", Some("REOPENED"))), None);
}
