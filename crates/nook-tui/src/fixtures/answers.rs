//! What the asking thread answers.

use std::path::PathBuf;

use nook_core::fix::FixPlan;
use nook_core::issue::OpenIssues;
use nook_core::issue::plan::PlannedIssue;
use nook_core::note_issue::IssueDraft;
use nook_core::project::ProjectName;
use nook_core::protocol::{Request, Response};
use nook_core::pull_request::{MergePlan, Plan};
use nook_core::status::TaskDetails;
use nook_core::task::{TaskId, TaskState};

use crate::app::App;
use crate::asker::{Answer, Ask, Got, Offer, Then, Want, Work};
use crate::form::Purpose;
use crate::project_form::{Change, Changed};

type Answered<T> = Result<T, String>;

fn answer(then: Then, got: Answered<Got>) -> Answer {
    Answer { then, got }
}

/// What the dialog `form` had sent to the daemon for `purpose`.
pub(crate) fn done(
    form: u64,
    project: ProjectName,
    purpose: Purpose,
    result: Answered<Box<Response>>,
) -> Answer {
    let then = Then::Done {
        form,
        project,
        purpose,
    };
    answer(then, result.map(|response| Got::Response(*response)))
}

pub(crate) fn plan(form: u64, plan: Answered<Box<Plan>>) -> Answer {
    answer(
        Then::Plan { form },
        plan.map(|plan| Got::Response(Response::PullRequestPlan(plan))),
    )
}

pub(crate) fn merge_plan(form: u64, plan: Answered<Box<MergePlan>>) -> Answer {
    answer(
        Then::Plan { form },
        plan.map(|plan| Got::Response(Response::MergePlan(plan))),
    )
}

pub(crate) fn fix_plan(form: u64, plan: Answered<Box<FixPlan>>) -> Answer {
    answer(
        Then::Plan { form },
        plan.map(|plan| Got::Response(Response::FixPlan(plan))),
    )
}

pub(crate) fn resume(form: u64, details: Answered<Box<TaskDetails>>) -> Answer {
    answer(
        Then::Plan { form },
        details.map(|details| Got::Response(Response::TaskDetails(details))),
    )
}

pub(crate) fn issue_draft(form: u64, draft: Answered<Box<IssueDraft>>) -> Answer {
    answer(
        Then::Plan { form },
        draft.map(|draft| Got::Response(Response::IssueDraft(draft))),
    )
}

pub(crate) fn issues(form: u64, issues: Answered<OpenIssues>) -> Answer {
    answer(
        Then::Issues { form },
        issues.map(|issues| Got::Response(Response::OpenIssues(issues))),
    )
}

pub(crate) fn issues_planned(form: u64, issues: Answered<Vec<PlannedIssue>>) -> Answer {
    answer(
        Then::Plan { form },
        issues.map(|issues| Got::Response(Response::IssuesPlanned { issues })),
    )
}

pub(crate) fn agents(form: u64, agents: Answered<Vec<String>>) -> Answer {
    answer(Then::Agents { form }, agents.map(Got::Agents))
}

pub(crate) fn repositories(form: u64, found: Answered<Vec<PathBuf>>) -> Answer {
    answer(Then::Repositories { form }, found.map(Got::Repositories))
}

/// The `nook.toml` that the user can have for the repository that `form` adds.
pub(crate) fn offered(form: u64, offer: Offer) -> Answer {
    let change = Change::Add;
    answer(Then::Project { form, change }, Ok(Got::Offer(offer)))
}

pub(crate) fn project_changed(form: u64, change: Change, result: Answered<Changed>) -> Answer {
    answer(Then::Project { form, change }, result.map(Got::Projects))
}

/// Whether a conversation about `task` began.
pub(crate) fn started(project: ProjectName, task: TaskId, result: Answered<()>) -> Answer {
    started_for(project, task, result.map(|()| "why"))
}

/// The same, with the reason why it began.
pub(crate) fn started_for(project: ProjectName, task: TaskId, reason: Answered<&str>) -> Answer {
    let report = |reason| super::task(task.get(), TaskState::Running, reason, 1).into();
    let got = reason.map(|reason| Got::Response(Response::Task(report(reason))));
    answer(Then::Started { project, task }, got)
}

/// Of something that shows by itself that it worked: what went wrong.
pub(crate) fn tried(result: Answered<()>) -> Answer {
    answer(Then::Tried, result.map(|()| Got::Nothing))
}

/// What a dialog asks for, whatever way it is asked.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    /// The names of the agents.
    Agents,
    /// What a pull request of the task would be.
    PullRequest(ProjectName, TaskId),
    Merge(ProjectName, TaskId),
    Fix(ProjectName, TaskId),
    /// Whether the task can be resumed.
    Resume(ProjectName, TaskId),
    /// What an issue from the note of a run would say.
    Issue(ProjectName, TaskId, Option<u32>),
    /// The open issues.
    Issues,
    /// What a task of each of these issues would be.
    Several(Vec<u64>),
    Repositories,
    /// What the worktrees of the project take on the disk.
    Disk(ProjectName),
    /// That the daemon does it.
    Do(ProjectName, Purpose, Box<Request>),
    /// That the projects are changed.
    Project(Work),
    Open(String),
    /// What no dialog asks for.
    Other,
}

/// What each of `asks` asks for, and the number of the dialog that asks.
pub(crate) fn all(asks: &[Ask]) -> Vec<(u64, Asked)> {
    asks.iter().map(|ask| asked(ask.clone())).collect()
}

/// What `ask` asks for, and the number of the dialog that asks.
pub(crate) fn of(ask: &Ask) -> (u64, Asked) {
    asked(ask.clone())
}

/// What `ask` asks for, and the number of the dialog that asks.
pub(crate) fn asked(Ask { want, then }: Ask) -> (u64, Asked) {
    match (then, want) {
        (Then::Agents { form }, _) => (form, Asked::Agents),
        (Then::Plan { form }, Want::Daemon(request)) => match *request {
            Request::PlanPullRequest { project, task } => (form, Asked::PullRequest(project, task)),
            Request::PlanMerge { project, task } => (form, Asked::Merge(project, task)),
            Request::PlanFix { project, task, .. } => (form, Asked::Fix(project, task)),
            Request::ShowTask { project, task } => (form, Asked::Resume(project, task)),
            Request::DraftIssue { project, task, run } => (form, Asked::Issue(project, task, run)),
            Request::PlanIssues { numbers, .. } => (form, Asked::Several(numbers)),
            other => panic!("no plan is asked for with {other:?}"),
        },
        (Then::Issues { form }, _) => (form, Asked::Issues),
        (Then::Repositories { form }, _) => (form, Asked::Repositories),
        (Then::Disk { form }, Want::Daemon(request)) => match *request {
            Request::ListTasks { project } => (form, Asked::Disk(project)),
            other => panic!("the disk is not asked for with {other:?}"),
        },
        (
            Then::Done {
                form,
                project,
                purpose,
            },
            Want::Daemon(request),
        ) => (form, Asked::Do(project, purpose, request)),
        (Then::Project { form, .. }, Want::Projects(work)) => (form, Asked::Project(work)),
        (_, Want::Open(url)) => (0, Asked::Open(url)),
        _ => (0, Asked::Other),
    }
}

/// That what the dialog `form` asked for is not there or was not done.
#[track_caller]
pub(crate) fn refused(form: u64, asked: Asked, why: &str) -> Answer {
    let why = why.to_owned();
    match asked {
        Asked::Agents => agents(form, Err(why)),
        Asked::PullRequest(..) => plan(form, Err(why)),
        Asked::Merge(..) => merge_plan(form, Err(why)),
        Asked::Fix(..) => fix_plan(form, Err(why)),
        Asked::Resume(..) => resume(form, Err(why)),
        Asked::Issue(..) => issue_draft(form, Err(why)),
        Asked::Issues => issues(form, Err(why)),
        Asked::Several(_) => issues_planned(form, Err(why)),
        Asked::Repositories => repositories(form, Err(why)),
        Asked::Disk(_) => super::disk_answer(form, Err(why)),
        Asked::Do(project, purpose, _) => done(form, project, purpose, Err(why)),
        Asked::Project(work) => project_changed(form, work.change(), Err(why)),
        Asked::Open(_) | Asked::Other => panic!("no dialog asked"),
    }
}

/// That what the dialog `form` asked for is there, or was done, as in the pictures.
pub(crate) fn granted(app: &App, form: u64, asked: Asked) -> Answer {
    let agents = ["claude", "codex", "tests"].map(str::to_owned);
    match asked {
        Asked::Agents => self::agents(form, Ok(agents.to_vec())),
        Asked::PullRequest(_, task) => plan(form, Ok(super::plan(task.get(), None))),
        Asked::Merge(..) => merge_plan(form, Ok(super::merge_plan())),
        Asked::Fix(..) => fix_plan(form, Ok(Box::new(super::fix_plan(app)))),
        Asked::Resume(_, task) => {
            let overview = app.spaces.shown().live.task(task).expect("it is known");
            resume(form, Ok(Box::new(super::about_resume(overview, None))))
        }
        Asked::Issue(..) => {
            let draft = super::note_draft(&super::with_a_note().1);
            issue_draft(form, Ok(Box::new(draft)))
        }
        Asked::Issues => issues(form, Ok(super::issues())),
        Asked::Several(numbers) => issues_planned(form, Ok(super::planned(&numbers))),
        Asked::Repositories => repositories(form, Ok(super::repositories())),
        Asked::Disk(_) => super::disk_answer(form, Ok(Some(Box::new(super::eight_worktrees())))),
        Asked::Do(project, purpose, _) => {
            let id = purpose.task().map_or(1, TaskId::get);
            let task = super::task(id, TaskState::Running, "why", 1).into();
            done(form, project, purpose, Ok(Box::new(Response::Task(task))))
        }
        Asked::Project(work) => {
            let spaces = app.spaces.iter();
            let projects =
                spaces.map(|space| (super::project(space.project.as_str()), space.label.clone()));
            let changed = Changed {
                projects: projects.collect(),
                ..Changed::default()
            };
            project_changed(form, work.change(), Ok(changed))
        }
        Asked::Open(_) | Asked::Other => panic!("no dialog asked"),
    }
}

/// Answers what was asked last with an error.
#[track_caller]
pub(crate) fn refuse_last(app: &mut App, why: &str) {
    let (form, asked) = asked(app.asks.pop().expect("nothing was asked"));
    app.answered(refused(form, asked, why));
}
