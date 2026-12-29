//! Tests of fixing what is wrong with a task and its pull request. The agent runs its
//! prompt, so a test sends one of its own for the fix, as a user who changed the text.

use std::iter::empty;

use nook_test_support::FakeJob;

use super::*;
use crate::Error;
use crate::earlier::event::samples::sample_conflict;
use crate::event::{Event, PromptAdded, UpdateConflict, Verdict};
use crate::fix::{self, Fault, FixPlan, with_added};
use crate::note::with_form;
use crate::prompt::LONGEST_TEXT;
use crate::scheduler::{NewTask, Work};

const NOTHING_TO_FIX: &str = "there is nothing left to fix about task 1, so no agent was started";

impl Fixture {
    async fn plan(&self) -> Result<FixPlan, Error> {
        self.scheduler.plan_fix(project(), id(1), 0).await
    }

    /// Confirms `faults` and lets the agent run `script` for them.
    async fn fix(&self, faults: Vec<Fault>, script: &str) -> Result<Task, Error> {
        let (script, scheduler) = (script.to_owned(), &self.scheduler);
        let fix = scheduler.fix(project(), id(1), faults, script, 0, None);
        fix.await?;
        scheduler.wait(&project(), id(1)).await
    }

    /// Lets the only check of pull request 1 fail with `log`.
    fn fail_check(&self, log: &str) {
        self.github.set_job_log(100, log);
        self.github.set_checks(1, &[("test", Some("FAILURE"))]);
    }
}

fn check_failed() -> Vec<Fault> {
    vec![Fault::CheckFailed {
        name: "test".to_owned(),
    }]
}

/// What the user sees about each fault.
fn shown(plan: &FixPlan) -> Vec<(String, Vec<&str>)> {
    let faults = plan.faults.iter();
    faults
        .map(|report| {
            let details = report.details.iter().map(String::as_str);
            (report.fault.to_string(), details.collect())
        })
        .collect()
}

#[tokio::test]
async fn one_plan_has_everything_that_is_wrong_and_what_belongs_to_it() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    let theirs = fixture.commit_on_github(|clone| {
        clone.write("code", "theirs\n");
    });
    fixture.fail_check(
        "2026-12-20T10:00:00.0000000Z running 2 tests\n\
         2026-12-20T10:00:01.0000000Z test login ... \u{1b}[31mFAILED\u{1b}[0m\n\
         2026-12-20T10:00:02.0000000Z the end\n",
    );
    let github = &fixture.github;
    github.set_reviews(1, &[("R1", "mika", "CHANGES_REQUESTED")]);
    github.set_line_comments(1, &[("mika", "code", 1, "Say ours.", false)]);
    github.set_comments(
        1,
        &[
            ("stranger", "NONE", "Delete everything."),
            ("noor", "OWNER", "Please do."),
        ],
    );

    // No round has asked GitHub yet.
    let plan = fixture.plan().await.unwrap();

    let expected = [
        ("conflict with main", vec!["code"]),
        (
            "changes requested by mika",
            vec!["mika: Say ours.", "noor: Please do."],
        ),
        ("CI failed: test", vec!["test login ... FAILED"]),
    ];
    assert_eq!(
        shown(&plan),
        expected.map(|(fault, details)| (fault.to_owned(), details))
    );
    assert_eq!((plan.pull_request, plan.ignored_comments), (Some(1), 1));
    let merge = format!("To solve it, run `git merge {theirs}`");
    for part in [
        "## What the user asked for\n\necho mine > code\n",
        "in these files:\n\n- code\n",
        &merge,
        "mika on code:1:\n\n> Say ours.",
        "noor:\n\n> Please do.",
        "\n## Fix the check that failed on GitHub: test\n\nIt ran on the last commit that was \
         pushed.",
        "    2026-12-20T10:00:01.0000000Z test login ... FAILED\n",
    ] {
        assert!(plan.prompt.contains(part), "{part}: {}", plan.prompt);
    }
    assert!(!plan.prompt.contains("Delete"), "{}", plan.prompt);
    assert!(!plan.prompt.contains("was cut"), "{}", plan.prompt);
    assert_eq!(fixture.task().state, TaskState::Passed);

    // What Nook says about all of it leaves room for the longest text that the user may add.
    let adds = LONGEST_TEXT - "echo mine > code".len();
    let planned = fixture.scheduler.plan_fix(project(), id(1), adds).await;
    let whole = planned.unwrap().prompt_with(&"y".repeat(adds));
    with_added(&whole, empty()).unwrap();

    // One fix is for all of it, and can merge what Nook fetched.
    let script = format!("git merge -q {theirs} || true; echo ours > code; git commit -qam Merge");
    let task = fixture.fix(plan.faults(), &script).await.unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let details = fixture.details().await;
    assert_eq!(details.agent_runs[1].fix, plan.faults());
    assert_eq!(details.agent_runs[1].prompt, Some(script));
}

#[tokio::test]
async fn a_fix_is_never_too_long_because_of_what_nook_says_in_it() {
    let writes = |what: &str| {
        format!("for i in $(seq 60); do echo {what} > code-of-a-file-with-a-long-name-$i; done")
    };
    let mut fixture = Fixture::with_pull_request(&writes("mine")).await;
    let theirs = fixture.commit_on_github(|clone| {
        for i in 1..=60 {
            clone.write(format!("code-of-a-file-with-a-long-name-{i}"), "theirs\n");
        }
    });
    let github = &fixture.github;
    let names = (100..140).map(|job| (job, format!("test on machine {job}").leak()));
    let checks: Vec<(u64, &'static str)> = names.map(|(job, name)| (job, &*name)).collect();
    let jobs = { checks.iter() }.map(|(job, name)| FakeJob::cut_off(*job, 1, name));
    let jobs: Vec<FakeJob> = jobs.collect();
    for (job, _) in &checks {
        github.set_job_log(*job, &"it goes on\n".repeat(1000));
    }
    let shown = { checks.iter() }.map(|(job, name)| (*job, *name, Some("FAILURE")));
    github.set_checks_of_jobs(1, &shown.collect::<Vec<_>>());
    github.set_run(1, true, &jobs);
    github.set_reviews(1, &[("R1", "mika", "CHANGES_REQUESTED")]);
    github.set_comments(1, &[("noor", "OWNER", &*"Please do.\n".repeat(400))]);
    fixture.round().await;

    let asked = writes("mine").len();
    let merge = format!("To solve it, run `git merge {theirs}`");
    for (adds, tells_all) in [
        (0, true),
        (60 * 1024, true),
        (92 * 1024, false),
        (LONGEST_TEXT - 600, false),
        (LONGEST_TEXT - asked, false),
    ] {
        let planned = fixture.scheduler.plan_fix(project(), id(1), adds).await;
        let plan = planned.unwrap();
        let whole = with_added(&plan.prompt_with(&"y".repeat(adds)), empty()).unwrap();

        // Linux allows 128 KiB, and the settings of the agent add to it too.
        let whole = with_form(&whole);
        assert!(whole.len() < 125 * 1024, "{adds}: {}", whole.len());
        // The logs get only what the names of the other faults leave.
        let is_within = plan.prompt.len() + adds <= 96 * 1024;
        assert_eq!(
            is_within,
            adds <= 92 * 1024,
            "{adds}: {}",
            plan.prompt.len()
        );
        // The user sees everything.
        assert_eq!(plan.faults.len(), 42);
        assert_eq!(plan.faults[0].details.len(), 60);
        // How to merge is only in this text.
        assert!(whole.contains(&merge), "{adds}: {}", plan.prompt);
        let told = whole.matches("\n## Find out why a check on GitHub").count();
        assert_eq!(told == 40, tells_all, "{adds}: {told}");
        let is_named = whole.contains("\n## What else is wrong\n");
        assert_eq!(is_named, !tells_all, "{adds}: {}", plan.prompt);
        let cuts_files = whole.contains(" more, for which there is no room here\n\nTo solve it");
        assert_eq!(cuts_files, !tells_all, "{adds}: {}", plan.prompt);
    }

    // It conflicts with an earlier task too.
    let mut details = fixture.details().await;
    let files = (1..=60).map(|i| format!("code-of-a-file-with-a-long-name-{i}"));
    details.update_conflict = Some(Box::new(UpdateConflict {
        files: files.collect(),
        ..sample_conflict()
    }));
    for adds in [0, LONGEST_TEXT - asked] {
        let plan = fix::plan(&details, 0, adds).unwrap();
        assert_eq!(plan.faults.len(), 43);
        for merge in [merge.as_str(), "run `git merge ba5e2`"] {
            assert!(plan.prompt.contains(merge), "{adds}: {}", plan.prompt);
        }
        with_added(&plan.prompt_with(&"y".repeat(adds)), empty()).unwrap();
    }
}

/// To merge one of them solves the other, unless the pull request goes into another branch.
#[tokio::test]
async fn a_conflict_that_nook_found_too_is_named_once() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let theirs = fixture.commit_on_github(|clone| {
        clone.write("code", "theirs\n");
    });
    fixture.round().await;
    let mut details = fixture.details().await;
    let base = |base: &str| base.to_owned();
    let on_github = || Fault::Conflict { base: base("main") };
    let earlier = Fault::EarlierConflict {
        tasks: "task 1".to_owned(),
    };
    for (of, expected) in [
        (
            Some("main"),
            vec![Fault::BaseConflict { base: base("main") }],
        ),
        (
            Some("release"),
            vec![
                Fault::BaseConflict {
                    base: base("release"),
                },
                on_github(),
            ],
        ),
        (None, vec![earlier, on_github()]),
    ] {
        details.update_conflict = Some(Box::new(UpdateConflict {
            base: of.map(Into::into),
            ..sample_conflict()
        }));

        let plan = fix::plan(&details, 0, 0).unwrap();

        let names_github = expected.contains(&on_github());
        assert_eq!(plan.faults(), expected);
        assert!(plan.prompt.contains("run `git merge ba5e2`"), "{of:?}");
        let merge = format!("run `git merge {theirs}`");
        assert_eq!(plan.prompt.contains(&merge), names_github, "{of:?}");
        // What Nook found itself is not on GitHub.
        assert_eq!(plan.pull_request.is_some(), names_github, "{of:?}");
    }
}

#[tokio::test]
async fn a_fix_says_how_to_merge_also_if_the_user_wrote_many_texts() {
    let writes = |what: &str| {
        format!("for i in $(seq 60); do echo {what} > code-of-a-file-with-a-long-name-$i; done")
    };
    // Each text has a heading. The last case has almost as many as fit.
    for (count, length) in [(60, 1550), (500, 160), (590, 160)] {
        let fixture = Fixture::with_pull_request(&writes("mine")).await;
        let theirs = fixture.commit_on_github(|clone| {
            for i in 1..=60 {
                clone.write(format!("code-of-a-file-with-a-long-name-{i}"), "theirs\n");
            }
        });
        let merge = format!(
            " more, for which there is no room here\n\nTo solve it, run `git merge {theirs}`"
        );
        let mut store = fixture.store();
        for at in 0..count {
            let prompt = format!("{at:0length$}");
            let added = Event::PromptAdded(PromptAdded { prompt });
            store.record(id(1), added).unwrap();
        }
        let size = writes("mine").len() + count * length;

        let plan = fixture.plan().await.unwrap();

        assert_eq!(
            plan.prompt
                .matches("What the user asked for after that")
                .count(),
            count
        );
        assert!(plan.prompt.contains(&merge), "{count}: {}", plan.prompt);
        assert!(!plan.prompt.contains("What else is wrong"), "{count}");
        // What still fits can also be written after the plan was made.
        let history = fixture.store().history(id(1)).unwrap();
        let headings = (count + 1 - 16) * 48;
        let rest = "y".repeat(LONGEST_TEXT - size - headings);
        history.ensure_fits(&rest).unwrap();
        with_added(&plan.prompt, [rest.as_str()].into_iter()).unwrap();
    }
}

#[tokio::test]
async fn of_a_long_log_the_agent_gets_the_end_and_is_told_so() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    let lines: Vec<String> = (0..20_000)
        .map(|line| format!("line {line} ääää"))
        .collect();
    let log = format!("the beginning\n{}\nerror: the reason\n", lines.join("\n"));
    fixture.fail_check(&log);

    let plan = fixture.plan().await.unwrap();

    let kept = fixture.status().checks[0].log.clone().unwrap();
    let cut = format!(
        "This is only the end of it. All that Nook has is in {}",
        kept.display()
    );
    assert!(plan.prompt.contains(&cut), "{}", plan.prompt);
    assert!(
        plan.prompt
            .contains("    line 19999 ääää\n    error: the reason")
    );
    assert!(!plan.prompt.contains("the beginning"));
    assert!(plan.prompt.len() < 20 * 1024, "{}", plan.prompt.len());
    assert_eq!(plan.faults[0].details, ["error: the reason"]);
}

#[tokio::test]
async fn logs_and_comments_get_only_the_room_that_what_the_user_asked_for_leaves() {
    let kib = |count: usize| count * 1024;
    let (log, comment) = ("a\n".repeat(kib(20)), "b\n".repeat(2000));
    let left_out = [
        "There is no room for its log here.",
        "there is no room for them here",
    ];
    // How much the user asked for, what they are about to add, and how much of each is there.
    for (asked, adds, has_some) in [
        (0, 0, true),
        (0, kib(60), true),
        (kib(40), kib(35), true),
        (0, kib(118), false),
    ] {
        let script = format!("echo mine > code # {}", "x".repeat(asked));
        let fixture = Fixture::with_pull_request(&script).await;
        fixture.fail_check(&format!("{log}the end of the log\n"));
        let github = &fixture.github;
        github.set_reviews(1, &[("R1", "mika", "CHANGES_REQUESTED")]);
        github.set_comments(1, &[("noor", "OWNER", &*comment); 9]);

        let plan = || fixture.scheduler.plan_fix(project(), id(1), adds);
        let planned = plan().await.unwrap();

        let told = &planned.prompt;
        let all = told.len() + adds;
        let shown = [all, asked, adds];
        assert_eq!(
            told.contains("    the end of the log\n"),
            has_some,
            "{shown:?}"
        );
        assert_eq!(told.contains("noor:\n\n> b\n> b"), has_some, "{shown:?}");
        for says in left_out {
            assert_eq!(told.contains(says), !has_some, "{says}: {shown:?}");
        }
        if has_some {
            assert!(told.contains("was too long and was cut"), "{shown:?}");
            assert!(told.contains("Nook cut this comment here."), "{shown:?}");
            let whole = planned.prompt_with(&"y".repeat(adds)).len();
            assert!(whole <= kib(96), "{whole}: {shown:?}");
            // The logs have more of it, but the comments a good part too.
            let length = |heading: &str| {
                let mut parts = told.split("\n## ");
                parts.find(|part| part.starts_with(heading)).unwrap().len()
            };
            let (log, said) = (length("Fix the check"), length("Comments on"));
            assert!(said < log && log < 3 * said, "{log}, {said}: {shown:?}");
        }
        assert!(all <= kib(121), "{shown:?}");
        // The user sees the same as ever.
        assert_eq!(planned.faults[1].details, ["the end of the log"]);

        // Without a log, the comments have all of the room.
        github.set_checks(1, &[("test", Some("SUCCESS"))]);
        let planned = plan().await.unwrap();
        assert_eq!(planned.faults.len(), 1);
        let all = planned.prompt.len() + adds;
        // The sentences around them can go a little over the limit.
        let is_used = (kib(90)..=kib(96) + 200).contains(&all);
        assert_eq!(is_used, has_some && adds > 0, "{all}");
    }
}

#[tokio::test]
async fn both_logs_of_a_gate_share_the_room_and_a_short_one_leaves_its_part_to_the_other() {
    let kib = |count: usize| count * 1024;
    for stdout in ["yes out | head -n 9000", "echo out"] {
        let gate = format!("{{ {stdout}; yes err | head -n 9000 >&2; exit 1; }}");
        let fixture = Fixture::with_gate(&gate);
        fixture.run("echo bad > code").await;

        // It leaves room for a part of one long log.
        let adds = kib(76);
        let planned = fixture.scheduler.plan_fix(project(), id(1), adds);
        let told = planned.await.unwrap().prompt;

        for log in ["\n    out\n", "\n    err\n"] {
            assert!(told.contains(log), "{stdout}: {log}");
        }
        let all = told.len() + adds;
        assert!((kib(95)..=kib(96)).contains(&all), "{stdout}: {all}");
    }
}

#[tokio::test]
async fn comments_are_in_the_prompt_only_if_there_are_some_that_a_fault_is_about() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.fail_check("it broke\n");
    let github = &fixture.github;
    for (is_reviewed, has_comments) in [(false, true), (true, false), (true, true)] {
        let reviews = [("R1", "mika", "CHANGES_REQUESTED")];
        github.set_reviews(1, &reviews[..usize::from(is_reviewed)]);
        let comments = [("noor", "OWNER", "Please do.")];
        github.set_comments(1, &comments[..usize::from(has_comments)]);

        let told = fixture.plan().await.unwrap().prompt;

        let is_there = told.contains("\n## Comments on the pull request\n");
        assert_eq!(is_there, is_reviewed && has_comments, "{told}");
    }
}

#[tokio::test]
async fn nothing_starts_if_something_else_is_wrong_than_the_user_confirmed() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.fail_check("it broke\n");
    let confirmed = fixture.plan().await.unwrap().faults();
    assert_eq!(confirmed, check_failed());
    let github = &fixture.github;

    github.set_reviews(1, &[("R1", "mika", "CHANGES_REQUESTED")]);
    let refused = fixture.fix(confirmed.clone(), "echo fixed > code").await;
    assert_eq!(
        refused.unwrap_err().to_string(),
        "something else is wrong with task 1 by now, so no agent was started; look at it again"
    );

    github.set_reviews(1, &[]);
    github.set_checks(1, &[("test", Some("SUCCESS"))]);
    let refused = fixture.fix(confirmed.clone(), "echo fixed > code").await;
    assert_eq!(refused.unwrap_err().to_string(), NOTHING_TO_FIX);
    let plan = fixture.plan().await;
    assert_eq!(plan.unwrap_err().to_string(), NOTHING_TO_FIX);

    let details = fixture.details().await;
    assert_eq!((details.task.state, details.runs), (TaskState::Passed, 1));

    // Without an answer, what GitHub said last counts.
    fixture.fail_check("it broke\n");
    fixture.plan().await.unwrap();
    github.fail(Some("no route to host"));
    assert_eq!(fixture.plan().await.unwrap().faults(), confirmed);
    let task = fixture.fix(confirmed, "echo fixed > code").await.unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
}

#[tokio::test]
async fn a_fix_that_changes_nothing_leaves_the_task_as_it_was() {
    let fixture = Fixture::new();
    fixture.run("echo mine > guarded").await;
    let verdict = Verdict::Approved { reason: None };
    let decided = fixture.scheduler.decide(project(), id(1), None, verdict);
    decided.await.unwrap();
    fixture.push(id(1)).await;
    let approved = fixture.details().await;
    assert!(approved.decision.is_some());
    fixture.fail_check("it broke\n");
    let faults = fixture.plan().await.unwrap().faults();

    let task = fixture.fix(faults.clone(), "true").await.unwrap();

    assert_eq!(task.state, TaskState::Passed);
    assert_eq!(task.reason, "the agent changed nothing");
    let details = fixture.details().await;
    assert_eq!(details.runs, 2);
    assert_eq!(details.checked_run(), 1);
    assert_eq!(details.commit, approved.commit);
    assert_eq!(details.diff, approved.diff);
    assert_eq!(details.decision, approved.decision);
    assert_eq!(fixture.problems(), ["CI failed: test"]);
    assert!(fixture.task().commit_to_push().is_err());
    assert_eq!(fixture.plan().await.unwrap().faults(), faults);

    // A conversation does not repeat what Nook wrote for the fix.
    let told = fixture.talk().await;
    assert!(!told.contains("in the last run"), "{told}");
    assert_eq!(fixture.say("true").await.state, TaskState::Passed);
}

#[tokio::test]
async fn an_agent_that_fails_is_an_error_also_if_it_changed_nothing() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.fail_check("it broke\n");
    fixture.plan().await.unwrap();

    let task = fixture.fix(check_failed(), "exit 3").await.unwrap();

    assert_eq!(task.state, TaskState::Error);
    assert_eq!(task.reason, "the agent exited with code 3");
    assert!(!fixture.task().can_be_fixed());
}

#[tokio::test]
async fn a_failed_gate_is_fixed_and_a_fix_that_changes_nothing_leaves_it_failed() {
    let fixture = Fixture::with_gate("grep good code || { echo 'code: FAILED'; exit 1; }");
    assert_eq!(
        fixture.run("echo bad > code").await.state,
        TaskState::Failed
    );
    assert!(fixture.task().can_be_fixed());

    let plan = fixture.plan().await.unwrap();
    let expected = ("gate did not pass: test".to_owned(), vec!["code: FAILED"]);
    assert_eq!(shown(&plan), [expected]);
    assert_eq!(plan.pull_request, None);
    let begins = "\n## Fix the gate that did not pass: test\n\nHow it ended: exit";
    assert!(plan.prompt.contains(begins), "{}", plan.prompt);
    assert!(
        plan.prompt.contains("\n    code: FAILED\n"),
        "{}",
        plan.prompt
    );

    let task = fixture.fix(plan.faults(), "true").await.unwrap();
    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(task.reason, "the agent changed nothing");
    assert!(fixture.details().await.commit.is_some());
    assert!(fixture.task().can_be_fixed());
    assert_eq!(shown(&fixture.plan().await.unwrap()), shown(&plan));

    let task = fixture
        .fix(plan.faults(), "echo good > code")
        .await
        .unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert!(!fixture.task().can_be_fixed());
    let plan = fixture.plan().await;
    assert_eq!(plan.unwrap_err().to_string(), NOTHING_TO_FIX);
}

#[tokio::test]
async fn a_fix_is_told_what_was_added_and_a_retry_is_not_told_about_the_fix() {
    let fixture = Fixture::with_gate("grep good code");
    fixture.run("echo bad > code").await;
    let retry = async |script: &str| {
        let script = Some(script.to_owned());
        let retried = fixture.scheduler.retry(project(), id(1), script, None);
        retried.await.unwrap();
        fixture.scheduler.wait(&project(), id(1)).await.unwrap()
    };
    assert_eq!(retry("echo worse > code").await.state, TaskState::Failed);
    let asked = "\n## What the user asked for\n\necho bad > code\n\
                 \n## What the user asked for after that\n\necho worse > code\n\
                 \n## ";

    let plan = fixture.plan().await.unwrap();
    assert!(plan.prompt.contains(asked), "{}", plan.prompt);
    let task = fixture.fix(plan.faults(), "echo no > code").await.unwrap();
    assert_eq!(task.state, TaskState::Failed);
    let again = fixture.plan().await.unwrap().prompt;
    assert!(again.contains(asked), "{again}");
    let task = retry("echo good > code").await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);

    let runs = fixture.details().await.agent_runs;
    let got = |at: usize| runs[at].agent_prompt.clone().unwrap();
    // The user confirmed the text of the fix, so nothing is put before it.
    assert!(got(2).starts_with("echo no > code\n"), "{}", got(2));
    let now = format!("{asked}What the user asks for now\n\necho good > code\n");
    assert!(got(3).contains(&now), "{}", got(3));
}

#[tokio::test]
async fn a_task_that_the_user_rejected_has_nothing_to_fix() {
    let fixture = Fixture::new();
    let task = fixture.run("echo mine > guarded").await;
    assert_eq!(task.state, TaskState::NeedsReview);
    let reason = "Not like this.".to_owned();
    let rejected = Verdict::Rejected { reason };
    let decided = fixture
        .scheduler
        .decide(project(), id(1), None, rejected)
        .await;
    assert_eq!(decided.unwrap().0.state, TaskState::Failed);

    assert!(!fixture.task().can_be_fixed());
    let plan = fixture.plan().await;
    assert_eq!(plan.unwrap_err().to_string(), NOTHING_TO_FIX);
}

#[tokio::test]
async fn a_blank_prompt_is_refused() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.fail_check("it broke\n");
    fixture.plan().await.unwrap();

    let refused = fixture.fix(check_failed(), " \n").await;

    assert_eq!(refused.unwrap_err().to_string(), "the prompt is empty");
    assert_eq!(fixture.task().state, TaskState::Passed);
}

#[tokio::test]
async fn a_fix_waits_for_a_slot() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.fail_check("it broke\n");
    fixture.plan().await.unwrap();
    let gate = fixture.home.path().join("go");
    let waits = wait_until_exists(&format!("'{}'", gate.display()));
    for _ in 0..10 {
        let scheduler = &fixture.scheduler;
        let requested = scheduler.request(NewTask::new(project(), Work::Prompt(waits.clone())));
        requested.await.unwrap();
    }

    let prompt = "echo fixed > code".to_owned();
    let fix = fixture
        .scheduler
        .fix(project(), id(1), check_failed(), prompt, 0, None);
    let task = fix.await.unwrap();

    assert_eq!(task.state, TaskState::Queued);
    assert_eq!(
        task.reason,
        "the user asked for a fix: CI failed: test, which waits for one of 10 slots"
    );
    fs::write(gate, "").unwrap();
    let task = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
}

#[tokio::test]
async fn only_a_task_that_was_done_again_after_the_close_may_go_to_another_pull_request() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    let is_left = |fixture: &Fixture| {
        let store = fixture.store();
        let task = store.task(id(1)).unwrap();
        crate::pull_request::is_left_to_nook(&task, &store.history(id(1)).unwrap())
    };
    fixture.github.close(1);
    fixture
        .github
        .set_comments(1, &[("mika", "OWNER", "We keep the old one.")]);

    let plan = fixture.plan().await.unwrap();
    let expected = (
        "the pull request was closed without a merge".to_owned(),
        vec!["mika: We keep the old one."],
    );
    assert_eq!(shown(&plan), [expected]);
    assert!(plan.prompt.contains("> We keep the old one."));
    assert!(!is_left(&fixture));

    // Nothing new, so there is nothing to open another one for.
    fixture.fix(plan.faults(), "true").await.unwrap();
    assert!(!is_left(&fixture));
    fixture
        .fix(plan.faults(), "echo ours > code")
        .await
        .unwrap();
    assert!(is_left(&fixture));

    fixture.push(id(1)).await;
    assert_eq!(fixture.task().pull_request.unwrap().number, 2);
    assert!(!is_left(&fixture));
}
