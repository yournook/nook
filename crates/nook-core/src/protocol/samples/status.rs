//! The examples of the messages of `status`.

use std::time::{Duration, UNIX_EPOCH};

use crate::account::event::samples::sample_account;
use crate::agent::event::samples::sample_extended;
use crate::by_hand::WorktreeNow;
use crate::by_hand::samples::sample_by_hand;
use crate::cause::samples::sample_needs_you;
use crate::check::event::samples::sample_result;
use crate::commit::event::samples::sample_diff;
use crate::conflicts::samples::sample_conflicts;
use crate::dependency::Holder;
use crate::disk_use::samples::{sample_disk_use, sample_project_disk_use};
use crate::during::event::samples::sample_no_result;
use crate::during::{GatesDuring, HearsGates};
use crate::event::{Decider, Decision, RefChange, Verdict};
use crate::file_plan::event::samples::sample_from_file;
use crate::issue::event::samples::{sample_blockers, sample_change};
use crate::issue::known::{IssueSync, LeftOut};
use crate::judgment::event::samples::sample_signals;
use crate::judgment::risk::event::samples::sample_risk;
use crate::left::event::samples::sample_process;
use crate::limit::GateLimit;
use crate::limit_wait::NoResume;
use crate::next_start::event::samples::sample_start_failed;
use crate::next_start::{NextStart, StartReason, StartReport};
use crate::note::LastMessage;
use crate::note::event::samples::sample_note;
use crate::note_issue::event::samples::sample_issue_opened;
use crate::operation::event::samples::sample_refused;
use crate::prepared::event::samples::sample_entries;
use crate::protocol::samples::Samples;
use crate::protocol::samples::fix::sample_faults;
use crate::protocol::samples::issue::sample_issue;
use crate::protocol::samples::project::sample_stop;
use crate::protocol::samples::queue::sample_turn;
use crate::protocol::samples::retry_stop::sample_retry_stop;
use crate::protocol::{Request, Response};
use crate::pull_request::closing::samples::sample_reports;
use crate::pull_request::event::samples::{
    sample_pull_request, sample_push_failed, sample_status, sample_unreachable,
};
use crate::pull_request::rerun::samples::sample_rerun;
use crate::pull_request::{CloseRule, DropRule};
use crate::queue::{Next, Priority};
use crate::reach::event::samples::{sample_changed, sample_reach, sample_repos};
use crate::requests::{AskedBy, AskedPart};
use crate::retry::auto::AutoRetryReport;
use crate::status::{
    AgentReport, CheckReport, IfResumed, LeftRunning, Operations, OperationsLog, OperationsSource,
    StartedAt, StepLog, TaskDetails, TaskReport, UnfinishedCheck, UnfinishedState,
};
use crate::task::{TaskId, TaskState};

pub(crate) fn sample_task() -> TaskReport {
    TaskReport {
        id: TaskId::new(7).unwrap(),
        branch: "nook/7".to_owned(),
        state: TaskState::Failed,
        reason: "checks failed: \"test\" exited with code 1".to_owned(),
        waiting_check: None,
        held_back_by: vec![Holder {
            task: TaskId::new(5).unwrap(),
            state: TaskState::NeedsReview,
        }],
        blocked_by: sample_blockers(),
        about_earlier: Some("task 6 has commit c2 now, and this one has its commit c1".to_owned()),
        priority: Priority::Low,
        turn: Some(Box::new(sample_turn())),
        activity: None,
        starts: Box::new(StartReport {
            auto_retries: Some(AutoRetryReport {
                had: 1,
                left: 1,
                same_gate: Some("test".to_owned()),
            }),
            next_start: Some(NextStart {
                at: UNIX_EPOCH + Duration::from_millis(1_700_000_060_123),
                why: StartReason::AutoRetry,
            }),
            start_failed: Some(sample_start_failed()),
            no_resume: Some(NoResume::SameLimit),
            queued_by: Some(StartReason::LimitOver),
            retry_stop: Some(sample_retry_stop()),
        }),
        from_file: Some(Box::new((*sample_from_file()).into())),
        by_hand: Some(Box::new(sample_by_hand())),
        needs_you: Some(Box::new(sample_needs_you())),
    }
}

fn sample_details() -> TaskDetails {
    TaskDetails {
        task: sample_task(),
        worktree: "/n/worktrees/app/nook-7".into(),
        agent: Some("plain".to_owned()),
        scope: vec!["src/**".parse().unwrap()],
        reach: Some(sample_reach()),
        by_lead: Some(Box::new(crate::lead::event::samples::sample_by_lead())),
        interactive: true,
        prompt: Some("fix it".to_owned()),
        agent_prompt: Some("/skill fix it".to_owned()),
        agent_runs: vec![AgentReport {
            run: 1,
            agent: "plain".to_owned(),
            account: Some(sample_account()),
            has_account: true,
            repositories: Some(sample_repos()),
            repositories_changed: Some(sample_changed()),
            resumed: true,
            prompt: Some("fix it".to_owned()),
            agent_prompt: Some("/skill fix it".to_owned()),
            added: sample_extended(),
            fix: sample_faults(),
            last_message: Some(LastMessage {
                text: "done".to_owned(),
                is_cut: true,
            }),
            note: Some(sample_note()),
            issue: Some(sample_issue_opened().issue),
            session: Some("caca5620".to_owned()),
            operations: Operations {
                source: OperationsSource::Hook,
                refused: 1,
                last_refused: vec![sample_refused()],
                log: Some(OperationsLog {
                    total: 12,
                    is_cut: true,
                    file: "/n/projects/app/logs/7/agent.operations".into(),
                }),
            },
            gates_during: Some(GatesDuring {
                hears: HearsGates::Yes,
                sent_back: vec![vec!["fmt".to_owned(), "clippy".to_owned()]],
                no_result: vec![sample_no_result()],
            }),
        }],
        asked: vec![
            AskedPart {
                text: "fix it".to_owned(),
                by: AskedBy::Issue,
                run: Some(1),
            },
            AskedPart {
                text: "keep the old name".to_owned(),
                by: AskedBy::User,
                run: None,
            },
        ],
        start: Some(StartedAt {
            commit: "ba5e".to_owned(),
            contains: vec![TaskId::new(5).unwrap(), TaskId::new(6).unwrap()],
        }),
        commit: Some("c0ffee".to_owned()),
        commits_by_hand: sample_by_hand().commits,
        has_base_commits: true,
        worktree_now: Some(WorktreeNow {
            uncommitted: vec!["src/lib.rs".to_owned()],
            more: 1,
            in_the_way: Some("a merge is not finished in the worktree".to_owned()),
            not_known: Some("reading the worktree takes too long".to_owned()),
            push_waits: Some("the worktree has changes that are not committed".to_owned()),
        }),
        runs: 2,
        back_in_run: Some(1),
        settled_in_run: Some(1),
        began_again: vec![
            "nook resumed the task by itself after: daemon stopped unexpectedly".to_owned(),
        ],
        stops: 1,
        cannot_resume: Some("the ID of its last conversation is not known".to_owned()),
        if_resumed: Some(IfResumed {
            agent: "plain".to_owned(),
            talks: true,
            prompt: Some("fix it".to_owned()),
        }),
        checks: vec![
            CheckReport {
                step: "check-1".to_owned(),
                run: 1,
                command: None,
                result: sample_result(),
            },
            CheckReport {
                step: "run-2/check-1".to_owned(),
                run: 2,
                command: None,
                result: sample_result(),
            },
        ],
        unfinished_checks: sample_unfinished(),
        limits: vec![GateLimit {
            name: "mutants".to_owned(),
            timeout: Duration::from_mins(90),
        }],
        risk: Some(sample_risk()),
        signals: sample_signals(),
        decision: Some(Decision {
            by: Decider::User,
            commit: "c0ffee".to_owned(),
            verdict: Verdict::Rejected {
                reason: "the change is wrong".to_owned(),
            },
        }),
        diff: Some(sample_diff()),
        pull_request: Some(sample_pull_request()),
        pull_request_status: Some(sample_status()),
        pull_request_unreachable: Some(sample_unreachable()),
        ci_reruns: vec![sample_rerun()],
        closing_rules: sample_reports(),
        drop_rules: vec![
            DropRule {
                rule: CloseRule::Label,
                refused: false,
            },
            DropRule {
                rule: CloseRule::IssueNotPlanned { issue: 52 },
                refused: true,
            },
        ],
        takes_a_comment: true,
        rule_put_off: Some("Nook could not drop the task yet, and tries again".to_owned()),
        push_failed: Some(sample_push_failed()),
        issue_write_failed: Some("the issue is locked (HTTP 403)".to_owned()),
        update_conflict: None,
        other_verdict: None,
        issue: Some(sample_issue()),
        issue_change: sample_change(),
        left_running: vec![LeftRunning {
            step: "run-2/check-1".to_owned(),
            run: 2,
            name: "test".to_owned(),
            processes: vec![sample_process()],
        }],
        pulled: vec![RefChange {
            name: "refs/heads/main".to_owned(),
            old: Some("ba5e".to_owned()),
            new: Some("c0ffee".to_owned()),
        }],
        made_by_setup: sample_entries(),
        disk: Some(sample_disk_use()),
        conflicts: Some(sample_conflicts()),
        kept_output: vec!["/n/tmp/app/7.kept/1".into()],
        logs: vec![
            StepLog {
                step: "check-1".to_owned(),
                run: 1,
                name: "test".to_owned(),
                ended: true,
                stdout: "/n/projects/app/logs/7/check-1.stdout".into(),
                stderr: "/n/projects/app/logs/7/check-1.stderr".into(),
            },
            StepLog {
                step: "run-2/check-1".to_owned(),
                run: 2,
                name: "test".to_owned(),
                ended: true,
                stdout: "/n/projects/app/logs/7/run-2/check-1.stdout".into(),
                stderr: "/n/projects/app/logs/7/run-2/check-1.stderr".into(),
            },
        ],
        gate_runs_since: Some(UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)),
    }
}

pub(crate) fn sample_sync() -> IssueSync {
    IssueSync {
        repository: Some("yournook/app".to_owned()),
        label: "nook".to_owned(),
        last_read: Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
        problem: Some("no answer after 60 seconds".to_owned()),
        no_tasks: Some("Git 2.42.4 is too old for Nook".to_owned()),
        left_out: vec![LeftOut {
            number: 7,
            title: "Fix it".to_owned(),
            reason: "it would wait for itself: #7 needs #8 needs #7".to_owned(),
            needs_agreement: true,
        }],
        circles: vec!["#7 needs #8 needs #7".to_owned()],
    }
}

/// One check in every state.
fn sample_unfinished() -> Vec<UnfinishedCheck> {
    let states = [
        UnfinishedState::Running,
        UnfinishedState::Stopped,
        UnfinishedState::Waiting,
        UnfinishedState::ToCome,
        UnfinishedState::DidNotRun,
    ];
    let checks = states.into_iter().zip(2..);
    checks
        .map(|(state, number)| UnfinishedCheck {
            step: format!("run-2/check-{number}"),
            run: 2,
            name: format!("gate {number}"),
            state,
        })
        .collect()
}

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![
            Request::ListTasks {
                project: "app".parse().unwrap(),
            },
            Request::ShowTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            },
        ],
        responses: vec![
            Response::Tasks {
                tasks: vec![sample_task()],
                next: Some(Next {
                    task: TaskId::new(8).unwrap(),
                    reason: "all 2 slots are in use".to_owned(),
                }),
                issues: Some(Box::new(sample_sync())),
                stop: Some(Box::new(sample_stop())),
                retry_stop: Some(sample_retry_stop()),
                hints: vec!["the agent \"main\" has no `kind`".to_owned()],
                disk: Some(Box::new(sample_project_disk_use())),
            },
            Response::TaskDetails(Box::new(sample_details())),
        ],
        ..Samples::default()
    }
}
