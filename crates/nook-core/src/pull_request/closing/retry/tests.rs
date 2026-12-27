use serde_json::{Value, json};

use super::{MAY_BE_DROPPED, ONLY_ONCE, Said, command, fields};
use crate::Error;
use crate::event::{Event, StateChanged};
use crate::pull_request::closing::samples::{
    closed_and_again, sample_label, sample_not_dropped, sample_retry,
};
use crate::pull_request::closing::tests::{after, changed, closed, closed as closed_task, retry};
use crate::pull_request::closing::{
    AppliedRule, CloseRule, ClosedInQueue, NotDropped, RetryComment, RuleReport, Unread, Verdict,
};
use crate::task::{Task, TaskState};
use crate::transition::Trigger;

#[test]
fn the_command_counts_only_at_the_beginning_and_the_rest_is_the_reason() {
    for (body, reason) in [
        ("/nook retry", Some("")),
        ("/nook retry\r\n", Some("")),
        ("/nook retry: ", Some("")),
        ("\n  /nook retry  Use a table \n", Some("Use a table")),
        ("/nook retry: Use a table", Some("Use a table")),
        (
            "/nook retry\r\n\r\nUse a table\r\nor a list",
            Some("Use a table\nor a list"),
        ),
        ("/nook retry\nred \u{1b}[31mtext", Some("red text")),
        // It is another word, a quote, an example, or in the text.
        ("/nook retrying is no use", None),
        ("/nook retry, please", None),
        ("/Nook Retry", None),
        ("/nook", None),
        ("> /nook retry", None),
        ("`/nook retry`", None),
        ("Write /nook retry to do it again", None),
        ("Sorry.\n/nook retry", None),
        ("    /nook retry", None),
        ("     /nook retry", None),
        ("\n\t/nook retry", None),
        ("\t /nook retry", None),
        ("  \t  /nook retry", None),
        ("\r    /nook retry", None),
        // The line before is empty.
        ("    \n   /nook retry", Some("")),
        ("\t\r\n/nook retry", Some("")),
        ("", None),
    ] {
        assert_eq!(command(body).as_deref(), reason, "{body:?}");
    }
}

/// The fake GitHub answers in full, whatever it is asked.
#[test]
fn the_question_asks_for_everything_that_is_read_from_the_answer() {
    let asked = fields(40);
    for part in [
        " said40: pullRequest(number: 40) { authorAssociation author { login } ",
        "itemTypes: [CLOSED_EVENT, ISSUE_COMMENT]",
        "pageInfo { hasPreviousPage }",
        "nodes { __typename ",
        "... on ClosedEvent { actor { __typename login } }",
        "id url body authorAssociation author { __typename login } lastEditedAt editor { login }",
    ] {
        assert!(asked.contains(part), "{part:?} is not in {asked:?}");
    }
    assert_eq!(asked.matches('{').count(), asked.matches('}').count());
}

fn close(kind: &str, login: &str) -> Value {
    json!({ "__typename": "ClosedEvent", "actor": { "__typename": kind, "login": login } })
}

/// The comment `id` by the member `mika` that nobody changed.
fn comment(id: &str, body: &str) -> Value {
    json!({
        "__typename": "IssueComment", "id": id, "url": format!("https://example.com/{id}"),
        "body": body, "authorAssociation": "MEMBER",
        "author": { "__typename": "User", "login": "mika" },
        "lastEditedAt": null, "editor": null,
    })
}

/// The same with other `fields`.
fn comment_with(fields: Value) -> Value {
    let mut comment = comment("1", "/nook retry");
    let Value::Object(fields) = fields else {
        panic!("these are no fields");
    };
    comment.as_object_mut().unwrap().extend(fields);
    comment
}

/// What `nodes` say about a pull request by `kim`, who is a `role`.
fn read(role: &str, has_more: bool, nodes: &[Value]) -> Result<Option<Verdict>, Error> {
    let said = json!({
        "authorAssociation": role,
        "author": { "login": "kim" },
        "timelineItems": { "pageInfo": { "hasPreviousPage": has_more }, "nodes": nodes },
    });
    serde_json::from_value::<Said>(said).unwrap().verdict(40)
}

/// The ID and the reason of the comment that has the task done again.
fn again(nodes: &[Value]) -> Option<(String, Option<String>)> {
    match read("NONE", false, nodes).unwrap()? {
        Verdict::Again(rule) => {
            assert_eq!((rule.pull_request, rule.rule), (40, CloseRule::Retry));
            assert_eq!(rule.by.as_deref(), Some("mika"));
            let comment = *rule.comment.unwrap();
            assert_eq!(comment.url, format!("https://example.com/{}", comment.id));
            Some((comment.id, comment.reason))
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_newest_command_of_somebody_with_rights_since_the_last_close_counts() {
    let closed = || close("User", "noor");
    let one = || comment("1", "/nook retry one");
    let two = || comment("2", "/nook retry");
    let stranger = comment_with(json!({ "id": "3", "authorAssociation": "CONTRIBUTOR" }));
    let first = Some(("1".to_owned(), Some("one".to_owned())));
    let second = Some(("2".to_owned(), None));

    assert_eq!(again(&[closed()]), None);
    assert_eq!(again(&[one(), closed()]), None);
    assert_eq!(again(&[closed(), one(), closed()]), None);
    assert_eq!(again(&[closed(), stranger.clone()]), None);
    assert_eq!(again(&[closed(), one()]), first);
    assert_eq!(again(&[one(), closed(), two()]), second);
    assert_eq!(again(&[closed(), one(), two()]), second);
    // Neither what anybody else says nor a later word of theirs takes it back.
    assert_eq!(again(&[closed(), one(), stranger]), first);
    assert_eq!(again(&[closed(), one(), comment("4", "Thanks")]), first);
}

#[test]
fn a_person_decides_about_a_comment_or_a_close_that_nobody_can_be_sure_about() {
    let nobody = json!({ "__typename": "ClosedEvent", "actor": null });
    let noor = || close("User", "noor");
    let ghost = json!({ "author": null });
    let bot = json!({ "author": { "__typename": "Bot", "login": "helper" } });
    let by = |editor: Value| json!({ "lastEditedAt": "2026-01-01T00:00:00Z", "editor": editor });
    let by_another = by(json!({ "login": "noor" }));
    let plain = || comment_with(json!({}));
    for (closed, comment, why) in [
        (
            noor(),
            comment_with(ghost),
            "GitHub does not say who wrote the comment",
        ),
        (noor(), comment_with(bot), "helper is not a person"),
        (
            noor(),
            comment_with(by_another),
            "noor changed the comment afterwards",
        ),
        (
            noor(),
            comment_with(by(Value::Null)),
            "GitHub does not say who changed the comment afterwards",
        ),
        (
            nobody,
            plain(),
            "GitHub does not say who closed the pull request",
        ),
        (
            close("Bot", "stale"),
            plain(),
            "stale closed the pull request and is not a person",
        ),
        (
            close("User", "kim"),
            plain(),
            "kim closed the pull request and has no rights in the repository",
        ),
    ] {
        let verdict = read("NONE", false, &[closed, comment]).unwrap();
        let Some(Verdict::Ask(left)) = verdict else {
            panic!("{why}: {verdict:?}");
        };
        assert_eq!((left.why.as_str(), left.refused), (why, false));
        assert_eq!(left.rule.comment.as_ref().unwrap().id, "1");
        // Another comment helps only if this one was the reason.
        let task = after(&closed_task(TaskState::Passed), Event::NotDropped(left));
        assert_eq!(task.takes_a_comment(), !why.contains("closed"), "{why}");
    }

    // With a doubt about both, it is said what stays.
    let of_a_bot = comment_with(json!({ "author": { "__typename": "Bot", "login": "helper" } }));
    let both = read("NONE", false, &[close("Bot", "stale"), of_a_bot]).unwrap();
    let Some(Verdict::Ask(left)) = both else {
        panic!("a person has to decide");
    };
    assert!(left.about_close && left.why.starts_with("stale closed"));

    // Who wrote it changed it, and who opened the pull request has rights.
    let by_the_author = comment_with(by(json!({ "login": "mika" })));
    assert!(again(&[noor(), by_the_author]).is_some());
    let by_a_member = read("MEMBER", false, &[close("User", "kim"), plain()]);
    assert!(matches!(by_a_member, Ok(Some(Verdict::Again(_)))));
}

#[test]
fn a_part_of_the_comments_is_for_a_person_only_if_the_close_is_not_in_it() {
    let nodes = [close("User", "noor"), comment("1", "/nook retry")];
    let whole = read("NONE", true, &nodes).unwrap();
    assert!(matches!(whole, Some(Verdict::Again(_))), "{whole:?}");

    let Some(Verdict::Ask(left)) = read("NONE", true, &nodes[1..]).unwrap() else {
        panic!("a person has to decide");
    };
    assert_eq!(
        left.to_string(),
        "not done again: PR #40 was closed, and somebody may have written \"/nook retry\", but \
         there are more than 100 comments since then, and Nook reads only the last"
    );
    // The pull request is closed, so this is no whole answer.
    assert!(read("NONE", false, &nodes[1..]).is_err());
}

#[test]
fn what_a_comment_did_is_told_with_its_beginning_which_cannot_look_like_the_end() {
    let says = "PR #40 was closed, and mika wrote \"/nook retry";
    assert_eq!(sample_retry(None).to_string(), format!("{says}\""));
    let rule = sample_retry(Some("Use \"a table\"\nor a list"));
    assert_eq!(
        rule.to_string(),
        format!("{says} Use 'a table' or a list\"")
    );
    let nobody = AppliedRule {
        by: None,
        ..sample_retry(None)
    };
    assert!(nobody.to_string().contains("and somebody wrote"));

    let report = |not_dropped: Option<&str>| RuleReport {
        rule: sample_retry(None),
        at: std::time::UNIX_EPOCH,
        not_dropped: not_dropped.map(str::to_owned),
    };
    let done = format!("done again by a rule: {says}\"");
    assert_eq!(report(None).to_string(), done);
    let left = format!("not done again: {says}\", but it is too long");
    assert_eq!(report(Some("it is too long")).to_string(), left);
}

type Verdicts = Vec<Result<Verdict, Unread>>;

fn left(rule: AppliedRule, why: &str, refused: bool) -> NotDropped {
    NotDropped {
        rule,
        why: why.to_owned(),
        refused,
        about_close: false,
    }
}

fn again_for(reason: &str) -> Verdict {
    Verdict::Again(sample_retry(Some(reason)))
}

fn unread(issue: Option<u64>) -> Result<Verdict, Unread> {
    let error = Error::other("no access");
    Err(Unread { issue, error })
}

#[test]
fn the_task_is_done_again_only_if_no_rule_asks_for_a_drop_and_each_could_be_read() {
    let task = closed(TaskState::Passed);
    let next = |verdicts: Verdicts| task.next_rule(&verdicts);
    let retry = || again_for("a table");
    assert_eq!(next(vec![Ok(again_for("a table"))]), Some(retry()));
    assert_eq!(next(vec![unread(Some(52)), Ok(again_for("a table"))]), None);
    assert_eq!(next(vec![unread(None)]), None);

    let label = || Verdict::Drop(sample_label());
    assert_eq!(
        next(vec![Ok(label()), Ok(again_for("a table"))]),
        Some(label())
    );
    let label_only = vec![Ok(label()), unread(Some(52)), unread(None)];
    assert_eq!(next(label_only), Some(label()));

    // The person who has to decide about the drop also decides about this.
    let unclear = || Ok(Verdict::Ask(sample_not_dropped()));
    let first = next(vec![unclear(), Ok(again_for("a table"))]);
    assert_eq!(first, Some(Verdict::Ask(sample_not_dropped())));
    let told = after(&task, Event::NotDropped(sample_not_dropped()));
    let then = told.next_rule(&[unclear(), Ok(again_for("a table"))]);
    let ask = left(retry().rule().clone(), MAY_BE_DROPPED, false);
    assert_eq!(then, Some(Verdict::Ask(ask.clone())));
    let told = after(&told, Event::NotDropped(ask));
    assert_eq!(told.next_rule(&[unclear(), Ok(again_for("a table"))]), None);
    // Nothing asks for that drop anymore.
    assert_eq!(told.next_rule(&[Ok(again_for("a table"))]), Some(retry()));

    // A doubt about the comment does not wait for the issue.
    let doubt = Verdict::Ask(left(sample_retry(None), "nobody knows", false));
    assert_eq!(next(vec![unread(Some(52)), Ok(doubt.clone())]), Some(doubt));
}

#[test]
fn a_refused_drop_leaves_the_comment_to_a_person_also_without_the_label() {
    let refused = left(sample_label(), "it is locked", true);
    let task = after(&closed(TaskState::Passed), Event::NotDropped(refused));
    let ask = left(sample_retry(Some("a table")), MAY_BE_DROPPED, false);
    assert_eq!(
        task.next_rule(&[Ok(again_for("a table"))]),
        Some(Verdict::Ask(ask))
    );
}

#[test]
fn a_refused_comment_is_not_tried_again_but_another_text_is() {
    let failed = closed(TaskState::Failed);
    let refused = left(sample_retry(Some("long")), "it is too long", true);
    let task = after(&failed, Event::NotDropped(refused));
    assert_eq!(task.next_rule(&[Ok(again_for("long"))]), None);
    let shorter = again_for("short");
    assert_eq!(task.next_rule(&[Ok(shorter.clone())]), Some(shorter));
    assert!(task.takes_a_comment());

    // It is no refused drop, which would end what Nook does by itself.
    let queued = changed(&task, Trigger::AutoRetryAtLimit, Some(retry(false)));
    assert_eq!(queued.closed_in_queue(), Some(ClosedInQueue::Held));
}

/// `task` after `rule` had it done again in a slot, or waits for one.
fn done(task: &Task, trigger: Trigger, rule: AppliedRule) -> Task {
    let change = StateChanged::new(task.state, trigger, "why".to_owned()).unwrap();
    let mut change = change.with_retry(retry(false));
    change.rule = Some(Box::new(rule));
    after(task, Event::StateChanged(change))
}

/// `task`, whose agent ran and passed, and whose next pull request was closed too.
fn closed_again(task: &Task) -> Task {
    let ended = Task {
        state: TaskState::Passed,
        closing: closed(TaskState::Passed).closing,
        ..task.clone()
    };
    assert!(ended.waits_for_a_rule());
    ended
}

#[test]
fn it_works_only_once_for_a_task_and_a_comment_that_did_it_says_nothing_more() {
    let passed = closed(TaskState::Passed);
    let running = done(&passed, Trigger::Fix, sample_retry(None));
    assert_eq!(
        (running.closing.as_ref(), running.dropped_by.as_ref()),
        (None, None)
    );
    let ended = closed_again(&running);
    assert_eq!(
        ended.next_rule(&[Ok(again_for("changed afterwards"))]),
        None
    );
    assert!(passed.takes_a_comment() && !ended.takes_a_comment());

    let other = RetryComment {
        id: "IC_8".to_owned(),
        ..*sample_retry(None).comment.unwrap()
    };
    let other = AppliedRule {
        comment: Some(Box::new(other)),
        ..sample_retry(None)
    };
    let next = ended.next_rule(&[Ok(Verdict::Again(other.clone()))]);
    assert_eq!(
        next,
        Some(Verdict::Ask(left(other.clone(), ONLY_ONCE, false)))
    );

    // Runs of a person do not count, and do not give it back.
    let by_a_person = closed_again(&changed(&passed, Trigger::Fix, Some(retry(false))));
    assert!(by_a_person.takes_a_comment());
    let later = closed_again(&changed(&ended, Trigger::Fix, Some(retry(false))));
    assert!(!later.takes_a_comment());
    assert_eq!(later.next_rule(&[Ok(again_for("a table"))]), None);
}

#[test]
fn a_retry_that_waits_can_still_be_dropped_until_it_starts() {
    let queued = closed_and_again();
    assert_eq!(queued.state, TaskState::Queued);
    assert!(queued.waits_for_a_rule() && queued.is_queued_by_nook());
    assert_eq!(queued.queued_by(), None, "it was not planned");
    assert_eq!(queued.closed_in_queue(), Some(ClosedInQueue::Held));
    assert_eq!(queued.next_rule(&[Ok(again_for("again"))]), None);
    let label = Verdict::Drop(sample_label());
    assert_eq!(queued.next_rule(&[Ok(label.clone())]), Some(label));

    let waiting = changed(&queued, Trigger::DependencyOpen, None);
    assert_eq!(waiting.state, TaskState::Waiting);
    assert_eq!(waiting.closed_in_queue(), Some(ClosedInQueue::Held));
    let started = changed(&queued, Trigger::SlotFreed, None);
    assert_eq!(started.state, TaskState::Preparing);
    assert_eq!(started.closing, None);
    assert!(!started.is_queued_by_nook());

    // The next run in the queue is of a person.
    let ended = closed_again(&started);
    let by_a_person = changed(&ended, Trigger::FixAtLimit, Some(retry(false)));
    assert!(!by_a_person.is_queued_by_nook());
}

#[test]
fn only_a_task_that_the_agent_can_do_again_takes_a_comment() {
    assert!(closed(TaskState::Passed).takes_a_comment());
    assert!(closed(TaskState::Failed).takes_a_comment());
    for (state, is) in [
        (TaskState::NeedsReview, "because it is needs_review"),
        (TaskState::Error, "because it is error"),
    ] {
        let task = closed(state);
        let why = task.why_not_again().unwrap();
        assert!(why.contains(is), "{why}");
        assert!(!task.takes_a_comment());
    }
    let rejected = Task {
        previous_state: Some(TaskState::NeedsReview),
        ..closed(TaskState::Failed)
    };
    let why = rejected.why_not_again();
    assert_eq!(why.as_deref(), Some("a person rejected the task"));
    assert!(!rejected.takes_a_comment());

    let decided = Task {
        closing: None,
        ..closed(TaskState::Passed)
    };
    assert!(!decided.takes_a_comment());
    let talks = changed(&closed(TaskState::Passed), Trigger::Talk, Some(retry(true)));
    assert!(!talks.takes_a_comment());
    // Somebody has to decide about the drop first.
    let unclear = Event::NotDropped(sample_not_dropped());
    assert!(!after(&closed(TaskState::Passed), unclear).takes_a_comment());
}
