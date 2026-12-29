use nook_core::event::{AgentExtended, AgentNote, NoteIssue};
use nook_core::pull_request::{
    Checks, Mergeability, Open, Problem, PullRequestState, PullRequestStatus, Readiness, Rules,
};
use std::slice;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_core::activity::Activity;
use nook_core::conflicts::{Comes, ConflictWith, TaskConflicts};
use nook_core::during::{GatesDuring, HearsGates};
use nook_core::queue::Priority;
use nook_core::requests::{AskedBy, AskedPart};
use nook_core::status::{AgentReport, Operations, OperationsLog, TaskReport};
use nook_core::task::{TaskId, TaskState};

use nook_client::ssh::Host;
use nook_core::issue::known::{IssueSync, LeftOut};
use nook_core::paths::NookDir;

use serde_json::{Value, json};

use nook_core::event::StartFailed;
use nook_core::limit_wait::NoResume;
use nook_core::next_start::{NextStart, StartReason, StartReport};
use nook_core::retry::auto::AutoRetryReport;
use nook_core::retry_stop::RetryStop;
use nook_core::stop::{Stop, StoppedBy};

use nook_client::Address;
use nook_client::clock::{Now, TimeZone};

use super::{
    CloseRule, DropRule, activity, after_limit, agent_sections, conflicts_with, issues_text,
    not_started, operations, pull_request_line, retries, rows, short_reason, stops_text,
};

/// docs/terminal-ui/conflicts.md
#[test]
fn the_conflicts_name_the_command_for_the_daemon_that_was_asked() {
    let nook = NookDir::new("/home/me/.nook");
    let there: Address = Host::new("build", &nook).unwrap().into();
    let with = ConflictWith {
        base: "main".to_owned(),
        task: None,
        files: vec!["src/api.rs".to_owned()],
        more_files: 0,
        comes: Comes::Now,
        turned: None,
    };
    let mut known = TaskConflicts {
        looked_at: Some(UNIX_EPOCH),
        not_known: None,
        with: vec![with],
    };
    let id = TaskId::new(3).unwrap();
    let expected = "\nconflicts with main\n  src/api.rs\n\
                    `nook --host build task fix 3` lets the agent of this task solve it.\n";
    assert_eq!(conflicts_with(&there, id, &known), expected);
    known.with.clear();
    assert_eq!(conflicts_with(&there, id, &known), "");
}

#[test]
fn a_task_says_that_it_waits_or_how_long_it_is_quiet() {
    let printed = UNIX_EPOCH + Duration::from_hours(1);
    let now = printed + Duration::from_mins(4);
    let task = |last_output, waits_for_user| TaskReport {
        id: TaskId::new(1).expect("the ID is valid"),
        branch: "nook/1".to_owned(),
        state: TaskState::Running,
        reason: "ready".to_owned(),
        waiting_check: None,
        held_back_by: Vec::new(),
        blocked_by: Vec::new(),
        about_earlier: None,
        priority: Priority::Normal,
        turn: None,
        activity: Some(Activity {
            last_output: Some(last_output),
            last_operation: None,
            waits_for_user,
        }),
        starts: Box::default(),
        from_file: None,
        by_hand: None,
        needs_you: None,
    };
    let lines = |task: &TaskReport| {
        let rows = rows(&[task], now);
        let row = rows.lines().nth(1).expect("the task has a row").to_owned();
        (row, activity(task, now))
    };
    let expected = |reason: &str, activity: Option<&str>| {
        let row = format!("1   running  nook/1  {reason}");
        (row, activity.map(str::to_owned))
    };

    assert_eq!(lines(&task(now, false)), expected("ready", None));
    assert_eq!(
        lines(&task(printed, false)),
        expected("ready · quiet 4m", Some("quiet 4m"))
    );
    assert_eq!(
        lines(&task(now, true)),
        expected("waits for you", Some("waits for you"))
    );
    assert_eq!(
        lines(&task(printed, true)),
        expected("waits for you", Some("waits for you · quiet 4m"))
    );
}

#[test]
fn a_failed_task_says_when_it_is_retried_or_why_it_is_not() {
    let now = an_hour();
    let task = |starts| ended(TaskState::Failed, "lint failed", starts);
    let report = |same_gate: Option<&str>| AutoRetryReport {
        had: 1,
        left: 1,
        same_gate: same_gate.map(str::to_owned),
    };
    let planned = task(StartReport {
        auto_retries: Some(report(None)),
        next_start: Some(NextStart {
            at: now.at + Duration::from_secs(40),
            why: StartReason::AutoRetry,
        }),
        ..StartReport::default()
    });
    assert_eq!(short_reason(&planned, now), "lint failed · retry in 40s");
    assert_eq!(
        retries(&planned, now).as_deref(),
        Some("1 of 2, retry in 40s")
    );

    let failed = task(StartReport {
        auto_retries: Some(report(Some("lint"))),
        start_failed: Some(StartFailed {
            why: StartReason::AutoRetry,
            detail: "no\nagent".to_owned(),
        }),
        ..StartReport::default()
    });
    assert_eq!(
        short_reason(&failed, now),
        "lint failed · no retry yet: no agent"
    );
    assert_eq!(
        retries(&failed, now).as_deref(),
        Some("1 of 2, no more because \"lint\" failed twice in a row")
    );
    assert_eq!(
        not_started(&failed).as_deref(),
        Some("no retry yet: no\nagent")
    );
    assert_eq!(not_started(&planned), None);
    assert_eq!(retries(&task(StartReport::default()), now), None);
    assert_eq!(after_limit(&planned, now), None);
}

#[test]
fn a_task_whose_retry_is_held_says_that_and_what_to_do() {
    let now = an_hour();
    let starts = StartReport {
        auto_retries: Some(AutoRetryReport {
            had: 1,
            left: 1,
            same_gate: None,
        }),
        next_start: Some(NextStart {
            at: now.at,
            why: StartReason::AutoRetry,
        }),
        retry_stop: Some(RetryStop {
            task: TaskId::new(3).expect("the ID is valid"),
            at: now.at,
        }),
        ..StartReport::default()
    };
    let what_to_do = "1 of 2, but the automatic retries of the project are stopped, `nook project \
                      allow-retries` allows them again, `nook task retry 1` retries only this task";
    let failed = ended(TaskState::Failed, "lint failed", starts.clone());
    let says = "lint failed · the automatic retries of the project are stopped";
    assert_eq!(short_reason(&failed, now), says);
    assert_eq!(retries(&failed, now).as_deref(), Some(what_to_do));

    let starts = StartReport {
        next_start: None,
        ..starts
    };
    let says = "waiting because the automatic retries of the project are stopped";
    let queued = ended(TaskState::Queued, says, starts);
    assert_eq!(short_reason(&queued, now), says);
    assert_eq!(retries(&queued, now).as_deref(), Some(what_to_do));
}

#[test]
fn the_list_begins_with_what_is_stopped_and_how_to_end_it_for_the_daemon_that_was_asked() {
    let at = SystemTime::now() - Duration::from_secs(200);
    let stop = Stop {
        by: StoppedBy::User,
        reason: None,
        at,
    };
    let retry_stop = RetryStop {
        task: TaskId::new(3).expect("the ID is valid"),
        at,
    };
    let nook = NookDir::new("/home/me/.nook");
    let there = Host::new("build", &nook).unwrap().into();
    let local = Address::Local(nook);
    let project = "the project is stopped\nstopped 3m ago, `nook project start` starts \
                   it again\n\n";
    let retries = "nook stopped the automatic retries: 5 failed in a row, the last one in task 3\n\
                   stopped 3m ago, `nook project allow-retries` allows them again\n\n";
    assert_eq!(stops_text(&local, None, None), "");
    assert_eq!(stops_text(&local, Some(&stop), None), project);
    assert_eq!(stops_text(&local, None, Some(retry_stop)), retries);
    let both = stops_text(&local, Some(&stop), Some(retry_stop));
    assert_eq!(both, format!("{project}{retries}"));
    let how = "`nook --host build project allow-retries` allows them again\n\n";
    let there = stops_text(&there, None, Some(retry_stop));
    assert!(there.ends_with(how), "{there}");
}

#[test]
fn a_task_that_stopped_at_a_limit_says_when_it_is_resumed_or_why_it_is_not() {
    let now = an_hour();
    let task = |starts| ended(TaskState::Error, "usage limit", starts);
    let resumed = task(StartReport {
        auto_retries: Some(AutoRetryReport {
            had: 0,
            left: 2,
            same_gate: None,
        }),
        next_start: Some(NextStart {
            at: now.at + Duration::from_mins(65),
            why: StartReason::LimitOver,
        }),
        ..StartReport::default()
    });
    assert_eq!(
        short_reason(&resumed, now),
        "usage limit · resumes at 02:05"
    );
    assert_eq!(
        after_limit(&resumed, now).as_deref(),
        Some("resumes at 02:05, `nook task no-resume 1` prevents that")
    );
    // It is no retry.
    assert_eq!(retries(&resumed, now).as_deref(), Some("0 of 2"));

    let waits = task(StartReport {
        no_resume: Some(NoResume::TimeUnknown),
        ..StartReport::default()
    });
    let why = "no resume by itself: the end of the limit is not known";
    assert_eq!(short_reason(&waits, now), format!("usage limit · {why}"));
    assert_eq!(after_limit(&waits, now).as_deref(), Some(why));

    // It was due and did not start. A person can still end the tries.
    let failed = |why| {
        let detail = "the worktree is gone".to_owned();
        let failed = task(StartReport {
            start_failed: Some(StartFailed { why, detail }),
            ..StartReport::default()
        });
        after_limit(&failed, now)
    };
    let tries = "nook tries again to resume it, `nook task no-resume 1` prevents that";
    assert_eq!(failed(StartReason::LimitOver).as_deref(), Some(tries));
    assert_eq!(failed(StartReason::AutoRetry), None);
}

fn an_hour() -> Now<'static> {
    static UTC: TimeZone = TimeZone::UTC;
    Now {
        at: UNIX_EPOCH + Duration::from_hours(1),
        zone: &UTC,
    }
}

/// The task 1, which has stopped.
pub(crate) fn ended(state: TaskState, reason: &str, starts: StartReport) -> TaskReport {
    TaskReport {
        id: TaskId::new(1).expect("the ID is valid"),
        branch: "nook/1".to_owned(),
        state,
        reason: reason.to_owned(),
        waiting_check: None,
        held_back_by: Vec::new(),
        blocked_by: Vec::new(),
        about_earlier: None,
        priority: Priority::Normal,
        turn: None,
        activity: None,
        starts: Box::new(starts),
        from_file: None,
        by_hand: None,
        needs_you: None,
    }
}

#[test]
fn the_text_about_the_issues_says_when_they_were_read_and_which_have_no_task() {
    let read = UNIX_EPOCH + Duration::from_hours(1);
    let with = |last_read, problem: Option<&str>, no_tasks: Option<&str>, left_out: Vec<_>| {
        let issues = IssueSync {
            no_tasks: no_tasks.map(str::to_owned),
            circles: { left_out.iter() }
                .take(1)
                .map(|_| "#7 needs #12 needs #7".to_owned())
                .collect(),
            repository: None,
            label: "nook".to_owned(),
            last_read,
            problem: problem.map(str::to_owned),
            left_out,
        };
        issues_text(&issues, read + Duration::from_mins(4))
    };
    let text = |last_read, problem, left_out| with(last_read, problem, None, left_out);
    assert_eq!(
        with(Some(read), None, Some("Git is\ntoo old"), Vec::new()),
        "issues labeled \"nook\": read 4m ago\n  no issue gets a task: Git is too old\n"
    );
    assert_eq!(
        text(Some(read), Some("no\nanswer"), Vec::new()),
        "issues labeled \"nook\": read 4m ago, no answer\n"
    );
    assert_eq!(
        text(None, Some("no answer"), Vec::new()),
        "issues labeled \"nook\": not read yet, no answer\n"
    );
    let left_out = |number, title: &str| LeftOut {
        number,
        title: title.to_owned(),
        reason: "it is blocked by #4".to_owned(),
        needs_agreement: false,
    };
    assert_eq!(
        text(
            Some(read),
            None,
            vec![left_out(7, "Fix it"), left_out(12, "Go")]
        ),
        "issues labeled \"nook\": read 4m ago\n  \
         in a circle: #7 needs #12 needs #7; what their tasks wait for stays as it was\n  \
         #7   Fix it  no task: it is blocked by #4\n  \
         #12  Go      no task: it is blocked by #4\n"
    );
}

#[test]
fn a_note_says_which_run_left_it_if_there_are_several() {
    let left = |run, is_cut| AgentReport {
        run,
        agent: "claude".to_owned(),
        account: None,
        has_account: false,
        repositories: None,
        repositories_changed: None,
        resumed: false,
        prompt: None,
        agent_prompt: None,
        added: AgentExtended::default(),
        fix: Vec::new(),
        last_message: None,
        note: Some(AgentNote {
            text: "look".to_owned(),
            is_cut,
            is_complete: true,
            before_sent_back: false,
        }),
        issue: None,
        session: None,
        operations: Operations::default(),
        gates_during: None,
    };

    let only = agent_sections(&[left(1, false)], &[]);
    assert_eq!(only, "\nnote of the agent\n  look\n");

    let both = agent_sections(&[left(1, false), left(2, true)], &[]);
    let notes = "\nnote of the agent of run 1\n  look\n\
         \nnote of the agent of run 2\n  look\n  (cut here, the last message has more)\n";
    assert!(both.ends_with(notes), "{both}");

    let opened = AgentReport {
        issue: Some(NoteIssue {
            number: 61,
            url: "https://github.com/yournook/app/issues/61".to_owned(),
        }),
        ..left(1, false)
    };
    assert_eq!(
        agent_sections(&[opened], &[]),
        "\nnote of the agent  issue #61 https://github.com/yournook/app/issues/61\n  look\n"
    );
}

#[test]
fn the_account_of_each_run_that_has_started_is_named_if_one_is_not_the_default() {
    let work = json!({ "id": "0000000a", "name": "work" });
    let run = |number: u32, account: Value, has_account: bool| -> AgentReport {
        serde_json::from_value(json!({
            "run": number,
            "agent": "claude",
            "account": account,
            "has_account": has_account,
            "repositories": null,
            "repositories_changed": null,
            "resumed": false,
            "prompt": null,
            "agent_prompt": null,
            "added": AgentExtended::default(),
            "fix": [],
            "last_message": null,
            "note": null,
            "issue": null,
            "session": null,
            "operations": Operations::default(),
            "gates_during": null,
        }))
        .unwrap()
    };
    let default = run(1, Value::Null, true);
    let of_work = run(2, work, true);
    let queued = run(3, Value::Null, false);

    let several = agent_sections(&[default.clone(), of_work.clone(), queued], &[]);
    assert!(several.contains("claude  account default\n"), "{several}");
    assert!(several.contains("claude  account work\n"), "{several}");
    assert_eq!(several.matches("account").count(), 2, "{several}");
    let only = agent_sections(&[of_work], &[]);
    assert!(only.contains("claude  account work\n"), "{only}");
    let unnamed = agent_sections(&[default.clone(), default], &[]);
    assert!(!unnamed.contains("account"), "{unnamed}");
}

#[test]
fn what_nook_added_to_the_start_of_an_agent_is_shown_without_control_characters() {
    let run = AgentReport {
        run: 1,
        agent: "claude".to_owned(),
        account: None,
        has_account: false,
        repositories: None,
        repositories_changed: None,
        resumed: false,
        prompt: Some("Fix it".to_owned()),
        agent_prompt: None,
        added: AgentExtended {
            args: vec!["--settings".to_owned(), "a\u{1b}[2J".to_owned()],
            variables: vec!["AGENT_CONFIG".to_owned()],
            sandbox: None,
        },
        fix: Vec::new(),
        last_message: None,
        note: None,
        issue: None,
        session: None,
        operations: Operations::default(),
        gates_during: None,
    };
    let part = |by| AskedPart {
        text: "Fix it".to_owned(),
        by,
        run: Some(1),
    };
    let rest = "\nadded by Nook for the agent\n  no sandbox\n  --settings\n  a\\u{1b}[2J\n  \
                the variable AGENT_CONFIG\n";
    // The prompt is there once, with its run or as a part.
    assert_eq!(
        agent_sections(slice::from_ref(&run), &[part(AskedBy::User)]),
        format!("\nprompt\n  Fix it\n{rest}")
    );
    assert_eq!(
        agent_sections(slice::from_ref(&run), &[part(AskedBy::Issue)]),
        format!("\nasked by the issue, for run 1\n  Fix it\n{rest}")
    );
    let later = AskedPart {
        run: Some(2),
        ..part(AskedBy::Issue)
    };
    assert_eq!(
        agent_sections(&[run], &[later]),
        format!("\nasked by the issue, for run 2\n  Fix it\n\nprompt\n  Fix it\n{rest}")
    );
}

#[test]
fn the_gates_that_sent_an_agent_back_are_shown_without_control_characters() {
    let gates = GatesDuring {
        hears: HearsGates::Yes,
        sent_back: vec![vec!["a\u{1b}[2J".to_owned()], vec!["fmt".to_owned()]],
        no_result: Vec::new(),
    };
    let run = AgentReport {
        run: 1,
        agent: "claude".to_owned(),
        account: None,
        has_account: false,
        repositories: None,
        repositories_changed: None,
        prompt: None,
        agent_prompt: None,
        resumed: false,
        added: AgentExtended::default(),
        fix: Vec::new(),
        last_message: None,
        note: None,
        issue: None,
        session: None,
        operations: Operations::default(),
        gates_during: Some(gates),
    };
    assert_eq!(
        agent_sections(&[run], &[]),
        "\ngates before the agent ended\n  sent back 2 times by a\\u{1b}[2J; fmt\n"
    );
}

#[test]
fn the_number_of_operations_says_what_is_not_known() {
    let counted = |total: Option<(usize, bool)>, refused| {
        let log = total.map(|(total, is_cut)| OperationsLog {
            total,
            is_cut,
            file: "agent.operations".into(),
        });
        operations(&Operations {
            refused,
            log,
            ..Operations::default()
        })
    };
    assert_eq!(counted(None, 0), None);
    assert_eq!(counted(None, 2).as_deref(), Some("2 refused"));
    assert_eq!(counted(Some((0, false)), 0).as_deref(), Some("0"));
    assert_eq!(
        counted(Some((12, true)), 1).as_deref(),
        Some("at least 12, 1 refused")
    );
}

#[test]
fn only_the_rules_whose_drop_was_refused_are_named_with_what_drops_the_task_instead() {
    let nook = NookDir::new("/home/me/.nook");
    let there = Host::new("build", &nook).unwrap().into();
    let shown = |refused: [bool; 2]| {
        let rules = [CloseRule::Label, CloseRule::IssueNotPlanned { issue: 7 }];
        let rules = rules.into_iter().zip(refused);
        let rules: Vec<_> = rules
            .map(|(rule, refused)| DropRule { rule, refused })
            .collect();
        super::refused(&there, &rules, TaskId::new(3).unwrap())
    };
    let refused_for = |what: &str| {
        Some(format!(
            "Nook does not try again to drop the task for {what}, but `nook --host build \
             task drop 3` drops it"
        ))
    };
    assert_eq!(shown([false, false]), None);
    let label = "the label \"nook: wontfix\"";
    assert_eq!(shown([true, false]), refused_for(label));
    assert_eq!(shown([false, true]), refused_for("issue #7"));
    let both = format!("{label} or issue #7");
    assert_eq!(shown([true, true]), refused_for(&both));

    let retry = DropRule {
        rule: CloseRule::Retry,
        refused: true,
    };
    let refused = super::refused(&there, &[retry], TaskId::new(3).unwrap());
    assert_eq!(refused, None, "it drops nothing");
}

#[test]
fn the_line_about_github_says_what_the_card_says() {
    let status = PullRequestStatus {
        state: PullRequestState::Open,
        commit: "c0de".to_owned(),
        base: "main".into(),
        base_commit: None,
        mergeability: Mergeability::Clean,
        checks: Vec::new(),
        reviews: Vec::new(),
        comments: Vec::new(),
        has_more: false,
        is_draft: true,
        auto_merge: None,
        rules: Rules::Met,
        checks_registered: true,
    };
    let open = Readiness::Open(Open {
        has_other_commits: false,
        checks: Checks::Passed,
        stops: vec!["draft".to_owned()],
    });
    assert_eq!(
        pull_request_line(&status, &[], &open),
        "✓ checks passed, draft"
    );
    let main = "main".into();
    let problems = [
        Problem::Conflict(&main),
        Problem::ChecksFailed(vec!["test"]),
    ];
    assert_eq!(
        pull_request_line(&status, &problems, &Readiness::NeedsYou(problems.to_vec())),
        "conflicts with main, CI failed: test"
    );
    // A task that works again has the pull request of an earlier run.
    assert_eq!(
        pull_request_line(&status, &[], &Readiness::NotPushed),
        "open"
    );
    let merged = PullRequestStatus {
        state: PullRequestState::Merged,
        ..status
    };
    assert_eq!(
        pull_request_line(&merged, &[], &Readiness::Merged),
        "merged"
    );
}
