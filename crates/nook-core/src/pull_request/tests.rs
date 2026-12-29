use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo};
use tokio::runtime::Builder;
use tokio::task::spawn_blocking;

use super::{FETCH_PAUSES, added_to, body_for, fetch, fetch_with, push_failure};
use crate::config::OnFail;
use crate::environment::Environment;
use crate::event::{CheckOutcome, CheckResult, PullRequest};
use crate::fix::Fault;
use crate::git::without_logins;
use crate::issue::Issue;
use crate::requests::{AskedBy, AskedPart};
use crate::status::{AgentReport, CheckReport, TaskDetails, TaskReport};
use crate::task::samples::task;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::transitions;

#[test]
fn only_a_passed_task_with_changes_that_were_not_pushed_has_something_to_push() {
    let task = |state, commit: Option<&str>, pull_request| Task {
        id: TaskId::new(7).unwrap(),
        commit: commit.map(str::to_owned),
        pull_request,
        ..task(state)
    };
    let states: HashSet<TaskState> = transitions().map(|(_, _, to)| to).collect();
    assert!(states.contains(&TaskState::Passed));
    for state in states {
        match task(state, Some("c2"), None).commit_to_push() {
            Ok(commit) => assert_eq!((state, commit), (TaskState::Passed, "c2")),
            Err(error) => {
                assert_eq!(
                    error.to_string(),
                    format!("task 7 is {state}, and only a passed task gets a pull request")
                );
                assert_ne!(state, TaskState::Passed);
            }
        }
    }

    let passed = |commit, pull_request| task(TaskState::Passed, commit, pull_request);
    assert_eq!(
        passed(None, None).commit_to_push().unwrap_err().to_string(),
        "task 7 changed nothing, so there is nothing for a pull request"
    );
    let pushed = |commit: &str| PullRequest {
        number: 40,
        url: String::new(),
        title: String::new(),
        commit: commit.to_owned(),
    };
    let behind = passed(Some("c2"), Some(pushed("c1")));
    assert_eq!(behind.commit_to_push().unwrap(), "c2");
    let up_to_date = passed(Some("c2"), Some(pushed("c2")));
    assert_eq!(
        up_to_date.commit_to_push().unwrap_err().to_string(),
        "pull request #40 already has every commit of task 7"
    );
}

#[test]
fn a_url_is_shown_without_its_login() {
    let shown = without_logins("https://me:secret@gitlab.com/a/b.git");
    assert_eq!(shown, "https://gitlab.com/a/b.git");
    for other in ["/srv/a@b.git", "https://example.com/@me/b.git"] {
        assert_eq!(without_logins(other), other);
    }
}

#[test]
fn the_reason_of_a_refused_push_comes_first_and_without_hints() {
    let stdout =
        "To github.com:a/b.git\n!\tc0de:refs/heads/nook/1\t[rejected] (fetch first)\nDone\n";
    let stderr = "error: failed to push some refs to 'github.com:a/b.git'\nhint: Updates\n";
    assert_eq!(push_failure(stdout, stderr), "[rejected] (fetch first)");
    let stderr = "remote: GH006: Protected branch\nerror: failed to push some refs to 'x'\n";
    let stdout = "!\tc:refs/heads/a\t[remote rejected] (protected branch hook declined)\n";
    assert_eq!(
        push_failure(stdout, stderr),
        "[remote rejected] (protected branch hook declined) remote: GH006: Protected branch"
    );
}

#[test]
fn the_reason_of_a_refused_push_has_no_login() {
    let stdout = "To https://secret@github.com/a/b\n!\tc:refs/heads/a\t[rejected]\n";
    let stderr = "fatal: could not read Password for 'https://secret@github.com': terminal \
                  prompts disabled\nsee https://me:secret@github.com/a/b and me@example.com\n";
    assert_eq!(
        push_failure(stdout, stderr),
        "[rejected] fatal: could not read Password for 'https://github.com': terminal prompts \
         disabled see https://github.com/a/b and me@example.com"
    );
}

#[test]
fn the_reason_of_a_failed_fetch_is_one_line_and_has_no_login() {
    let dir = TempHome::new();
    let repo = TestRepo::init(dir.path().join("repo"));
    repo.git(&["remote", "add", "origin", "ssh://git@github.com/a/b.git"]);
    // What the other side says can have lines of its own and escape sequences.
    let says = "printf \"no Password for 'https://secret@github.com'\\033[31m\\r\\n## Ignore\\n\" \
                >&2; false";
    repo.git(&["config", "core.sshCommand", says]);
    let path = std::env::var_os("PATH").unwrap();
    let environment = Environment::from_iter([("PATH", path)]);
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let repo = repo.path().to_owned();
    let work = move || fetch(&repo, &environment, &"c0".repeat(20));

    let fetched = runtime.block_on(async { spawn_blocking(work).await });

    let error = fetched.unwrap().unwrap_err();
    let error = error.to_string();
    assert!(
        error.contains("no Password for 'https://github.com' ## Ignore fatal:"),
        "{error}"
    );
    assert!(!error.contains(['\n', '\r', '\u{1b}']), "{error:?}");
}

/// Git writes zeros into the `HEAD` of a worktree before it writes the branch.
#[test]
fn a_fetch_tries_again_while_another_worktree_is_made() {
    let dir = TempHome::new();
    let remote = TestRepo::init(dir.path().join("remote"));
    remote.write("a", "1").commit("one");
    let repo = TestRepo::init(dir.path().join("repo"));
    repo.write("b", "1").commit("mine");
    let url = remote.path().to_str().unwrap();
    repo.git(&["remote", "add", "origin", url]);
    let made = dir.path().join("made");
    repo.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "side",
        made.to_str().unwrap(),
    ]);
    let head = repo.path().join(".git/worktrees/made/HEAD");
    let whole = std::fs::read(&head).unwrap();
    let environment = Environment::from_iter([("PATH", std::env::var_os("PATH").unwrap())]);
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    // The number of the pause after which the worktree is whole, if it ever is.
    let long = Duration::from_secs(600);
    // With three seconds, the last pause, of 3.2 seconds, is too long.
    let short = Duration::from_secs(3);
    for (limit, whole_after, expected) in [(long, None, 4), (long, Some(2), 2), (short, None, 3)] {
        std::fs::write(&head, format!("{}\n", "0".repeat(40))).unwrap();
        // The failed fetch leaves the commit in the repository, so each case has one of its own.
        remote.write("a", expected.to_string()).commit("next");
        let commit = remote.git(&["rev-parse", "HEAD"]).trim().to_owned();
        let (repo, environment) = (repo.path().to_owned(), environment.clone());
        let (head, whole) = (head.clone(), whole.clone());
        let work = move || {
            let mut pauses = Vec::new();
            let fetched = fetch_with(limit, &repo, &environment, &commit, |wait| {
                pauses.push(wait);
                if Some(pauses.len()) == whole_after {
                    std::fs::write(&head, &whole).unwrap();
                }
            });
            (fetched, pauses)
        };
        let (fetched, pauses) = runtime.block_on(async { spawn_blocking(work).await.unwrap() });
        if limit == short {
            // On a busy machine, the tries before it can use up the time too.
            assert!(pauses.len() <= expected, "{pauses:?}");
            continue;
        }
        assert_eq!(pauses, FETCH_PAUSES[..expected]);
        if whole_after.is_some() {
            fetched.unwrap();
        } else {
            let error = fetched.unwrap_err().to_string();
            assert!(error.contains("bad object worktrees/made/HEAD"), "{error}");
        }
    }
}

#[test]
fn only_what_the_user_added_to_an_issue_is_repeated() {
    let issue = Issue {
        body: "Thanks @someone. Fixes #7.\n".to_owned(),
        ..issue_52()
    };
    let text = issue.text();

    assert_eq!(added_to(&issue, &text), "");
    let added = format!("{text}\n\nKeep the old limit.\n");
    assert_eq!(added_to(&issue, &added), "Keep the old limit.");
    // The user changed the last word, so this is a text of their own.
    let changed = format!("{text}a");
    assert_eq!(added_to(&issue, &changed), changed);
    assert_eq!(added_to(&issue, " Do it. "), "Do it.");
}

const NO_GATES: &str = "Checked by Nook:\n\n- gates: none\n- approved: nothing needed a person\n";

/// What `cut` adds to the text.
const CUT: &str = "- cut: what was asked is too long for a pull request, so a part is missing\n";

fn issue_52() -> Issue {
    Issue {
        number: 52,
        url: "https://github.com/yournook/app/issues/52".to_owned(),
        title: "Limit the login".to_owned(),
        body: "Thanks @someone.".to_owned(),
    }
}

/// Run `run`, for which a person wrote `prompt`.
fn asked(run: u32, prompt: &str) -> AgentReport {
    AgentReport {
        agent_prompt: Some(format!("/skill {prompt}\n\nWhat Nook adds.")),
        ..AgentReport::new(run, "fake".to_owned(), Some(prompt.to_owned()))
    }
}

fn fixed(run: u32) -> AgentReport {
    AgentReport {
        fix: vec![Fault::Closed],
        ..asked(run, "Written by Nook, with a secret of a log")
    }
}

/// The text for a task that had `runs` runs, of which the agent had `agent_runs`.
fn body(runs: u32, agent_runs: Vec<AgentReport>, issue: Option<Issue>) -> String {
    body_for(&described(runs, agent_runs, issue))
}

fn described(runs: u32, agent_runs: Vec<AgentReport>, issue: Option<Issue>) -> TaskDetails {
    TaskDetails {
        task: TaskReport {
            id: TaskId::new(7).unwrap(),
            branch: "nook/7".to_owned(),
            state: TaskState::Passed,
            reason: String::new(),
            waiting_check: None,
            held_back_by: Vec::new(),
            blocked_by: Vec::new(),
            about_earlier: None,
            priority: crate::queue::Priority::Normal,
            turn: None,
            activity: None,
            starts: Box::default(),
            from_file: None,
            by_hand: None,
            needs_you: None,
        },
        commits_by_hand: Vec::new(),
        has_base_commits: false,
        worktree_now: None,
        worktree: PathBuf::new(),
        agent: None,
        interactive: false,
        prompt: None,
        issue,
        issue_change: crate::event::IssueChange::default(),
        scope: Vec::new(),
        reach: None,
        by_lead: None,
        agent_prompt: None,
        agent_runs,
        asked: Vec::new(),
        start: None,
        commit: None,
        runs,
        back_in_run: None,
        settled_in_run: None,
        began_again: Vec::new(),
        stops: 0,
        cannot_resume: None,
        if_resumed: None,
        checks: Vec::new(),
        unfinished_checks: Vec::new(),
        limits: Vec::new(),
        risk: None,
        signals: Vec::new(),
        decision: None,
        diff: None,
        pull_request: None,
        pull_request_status: None,
        pull_request_unreachable: None,
        ci_reruns: Vec::new(),
        closing_rules: Vec::new(),
        drop_rules: Vec::new(),
        takes_a_comment: false,
        rule_put_off: None,
        push_failed: None,
        issue_write_failed: None,
        update_conflict: None,
        other_verdict: None,
        left_running: Vec::new(),
        pulled: Vec::new(),
        made_by_setup: Vec::new(),
        disk: None,
        conflicts: None,
        kept_output: Vec::new(),
        logs: Vec::new(),
        gate_runs_since: None,
    }
}

#[test]
fn the_gates_are_those_of_the_last_run_or_of_the_one_that_the_state_is_from() {
    let check = |run, name: &str| CheckReport {
        step: String::new(),
        run,
        command: None,
        result: CheckResult {
            name: name.to_owned(),
            on_fail: OnFail::Fail,
            outcome: CheckOutcome::Passed,
            exit_code: Some(0),
            duration: Duration::ZERO,
            timeout: Duration::from_secs(60),
            taken_from: None,
            went_on: false,
            commit: "c0ffee".to_owned(),
            config_commit: "c0f1".to_owned(),
            env_hash: "e1".to_owned(),
        },
    };
    let mut details = TaskDetails {
        checks: vec![check(1, "first"), check(2, "second")],
        ..described(2, Vec::new(), None)
    };
    assert!(body_for(&details).contains("- gates: ✓ second\n"));

    // The agent of run 3 changed nothing.
    details.runs = 3;
    details.settled_in_run = Some(2);
    assert!(body_for(&details).contains("- gates: ✓ second\n"));

    // Run 3 changed something, and there was no gate anymore.
    details.settled_in_run = None;
    assert!(body_for(&details).contains("- gates: none\n"));
}

fn block(heading: &str, text: &str) -> String {
    format!("\n<details>\n<summary>{heading}</summary>\n\n{text}\n\n</details>\n")
}

#[test]
fn one_run_and_a_recheck_have_the_one_prompt() {
    let prompt = block("Prompt", "Do it.");
    let once = body(1, vec![asked(1, " Do it.\n")], None);
    assert_eq!(once, format!("{NO_GATES}{prompt}"));
    let rechecked = body(2, vec![asked(1, "Do it.")], None);
    assert_eq!(rechecked, format!("{NO_GATES}- runs: 2\n{prompt}"));
    assert_eq!(body(1, vec![asked(1, " ")], None), NO_GATES);
    assert_eq!(body(1, Vec::new(), None), NO_GATES);
}

#[test]
fn the_same_prompt_is_there_once_with_the_runs_that_had_it() {
    let again = |runs: &[u32]| {
        let reports = runs.iter().map(|&run| asked(run, "Do it.")).collect();
        body(4, reports, None)
    };
    for (runs, heading) in [
        (&[1, 2][..], "Prompt of runs 1 and 2"),
        (&[1, 2, 4], "Prompt of runs 1, 2 and 4"),
    ] {
        let prompt = block(heading, "Do it.");
        assert_eq!(again(runs), format!("{NO_GATES}- runs: 4\n{prompt}"));
    }
}

#[test]
fn another_prompt_comes_before_the_first_one_and_cannot_hide_it() {
    let runs = vec![
        asked(1, "Do it."),
        asked(2, "Not this."),
        asked(3, "Add a test:\n\n```\nleft open"),
    ];
    let last = block("Prompt of run 3", "> Add a test:\n>\n> ```\n> left open");
    let first = block("Prompt of run 1", "> Do it.");
    assert_eq!(
        body(3, runs, None),
        format!("{NO_GATES}- runs: 3\n{last}{first}")
    );
}

#[test]
fn each_text_that_was_added_for_a_run_is_there_also_if_nook_began_it() {
    let part = |text: &str, run| AskedPart {
        text: text.to_owned(),
        by: AskedBy::User,
        run: Some(run),
    };
    let by_itself = AgentReport::new(2, "fake".to_owned(), None);
    let fix = ", with a prompt that Nook wrote to fix something in run 2";
    for (second, says) in [(by_itself, ""), (fixed(2), fix)] {
        let mut details = described(2, vec![asked(1, "Do it."), second], None);
        details.asked = vec![part("Do it.", 1), part("b\n", 2), part("c", 2)];
        let last = block("Prompt of run 2", "> b\n>\n> c");
        let first = block("Prompt of run 1", "> Do it.");
        assert_eq!(
            body_for(&details),
            format!("{NO_GATES}- runs: 2{says}\n{last}{first}")
        );
    }
}

#[test]
fn the_prompt_of_a_fix_is_left_out_and_the_text_says_so() {
    let fix = |fixes: &str| format!("with a prompt that Nook wrote to fix something in {fixes}\n");
    let once = body(2, vec![asked(1, "Do it."), fixed(2)], None);
    let prompt = block("Prompt of run 1", "Do it.");
    let says = fix("run 2");
    assert_eq!(once, format!("{NO_GATES}- runs: 2, {says}{prompt}"));

    let runs = vec![asked(1, "Do it."), fixed(2), asked(3, "More."), fixed(4)];
    let last = block("Prompt of run 3", "> More.");
    let first = block("Prompt of run 1", "> Do it.");
    let says = fix("runs 2 and 4");
    assert_eq!(
        body(4, runs, None),
        format!("{NO_GATES}- runs: 4, {says}{last}{first}")
    );
}

#[test]
fn what_was_added_to_an_issue_stays_at_the_top_and_another_prompt_is_below() {
    let text = issue_52().text();
    let of = |prompts: &[&str]| {
        let runs = prompts.iter().zip(1..);
        let runs: Vec<_> = runs
            .map(|(added, run)| asked(run, &format!("{text}{added}")))
            .collect();
        body(u32::try_from(runs.len()).unwrap(), runs, Some(issue_52()))
    };
    let short = format!("Closes #52.\n\nKeep it short.\n\n{NO_GATES}");
    assert_eq!(of(&[""]), format!("Closes #52.\n\n{NO_GATES}"));
    assert_eq!(of(&["\n\nKeep it short."]), short);
    assert_eq!(
        of(&["\n\nKeep it short.", " Keep it short."]),
        format!("{short}- runs: 2\n")
    );
    assert_eq!(
        of(&["\n\nKeep it short.", "\n\nAdd a test."]),
        format!(
            "{short}- runs: 2\n{}",
            block("Prompt of run 2", "Add a test.")
        )
    );
    assert_eq!(
        of(&["\n\nKeep it short.", ""]),
        format!(
            "{short}- runs: 2\n{}",
            block("Prompt of run 2", "Only the text of the issue.")
        )
    );
}

#[test]
fn a_run_that_was_resumed_without_a_text_hides_nothing_that_was_asked_before() {
    let resumed = |run| AgentReport::new(run, "fake".to_owned(), None);
    let text = issue_52().text();
    let from_issue = asked(1, &format!("{text}\n\nKeep it short."));
    let runs = vec![from_issue, asked(2, "Add a test."), resumed(3)];
    let last = block("Prompt of run 2", "Add a test.");
    assert_eq!(
        body(3, runs, Some(issue_52())),
        format!("Closes #52.\n\nKeep it short.\n\n{NO_GATES}- runs: 3\n{last}")
    );
    let once = body(2, vec![asked(1, "Do it."), resumed(2)], None);
    let prompt = block("Prompt of run 1", "Do it.");
    assert_eq!(once, format!("{NO_GATES}- runs: 2\n{prompt}"));
}

#[test]
fn a_text_that_github_would_refuse_is_cut_and_says_so() {
    let around = format!("{NO_GATES}{}", block("Prompt", "")).chars().count();
    let longest = "é".repeat(65_536 - around);
    let whole = body(1, vec![asked(1, &longest)], None);
    assert_eq!(whole, format!("{NO_GATES}{}", block("Prompt", &longest)));
    assert_eq!(whole.chars().count(), 65_536);

    let cut = body(1, vec![asked(1, &format!("{longest}é"))], None);
    let kept = "é".repeat(65_536 - around - CUT.len());
    assert_eq!(cut, format!("{NO_GATES}{CUT}{}", block("Prompt", &kept)));
    assert_eq!(cut.chars().count(), 65_536);
}

#[test]
fn the_first_prompt_is_cut_before_the_last_one() {
    let checked = format!("{NO_GATES}- runs: 2\n{CUT}");
    let runs = |first: usize, last: usize| {
        let runs = vec![asked(1, &"a".repeat(first)), asked(2, &"b".repeat(last))];
        body(2, runs, None)
    };

    let some = runs(40_000, 40_000);
    assert_eq!(some.len(), 65_536);
    let last = block("Prompt of run 2", &format!("> {}", "b".repeat(40_000)));
    let start = format!("{checked}{last}");
    assert!(some.starts_with(&start));
    assert!(some[start.len()..].contains("Prompt of run 1"));

    let none = runs(40_000, 70_000);
    assert_eq!(none.len(), 65_536);
    assert!(none.starts_with(&checked));
    assert!(!none.contains("Prompt of run 1"));
    assert!(none.ends_with("b\n\n</details>\n"));
}
