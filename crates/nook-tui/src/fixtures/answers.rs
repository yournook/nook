//! What the asking thread answers.

use std::path::PathBuf;

use nook_core::fix::FixPlan;
use nook_core::issue::OpenIssues;
use nook_core::note_issue::IssueDraft;
use nook_core::project::ProjectName;
use nook_core::protocol::{Request, Response};
use nook_core::pull_request::{MergePlan, Plan};
use nook_core::task::{TaskId, TaskState};

use crate::app::App;
use crate::asker::{Answer, Ask, Work};
use crate::form::Purpose;
use crate::project_form::{Change, Changed};

type Answered<T> = Result<T, String>;

/// What the dialog `form` had sent to the daemon for `purpose`.
pub(crate) fn done(
    form: u64,
    project: ProjectName,
    purpose: Purpose,
    result: Answered<Box<Response>>,
) -> Answer {
    Answer::Done {
        form,
        project,
        purpose,
        result,
    }
}

pub(crate) fn plan(form: u64, plan: Answered<Box<Plan>>) -> Answer {
    Answer::Plan { form, plan }
}

pub(crate) fn merge_plan(form: u64, plan: Answered<Box<MergePlan>>) -> Answer {
    Answer::MergePlan { form, plan }
}

pub(crate) fn fix_plan(form: u64, plan: Answered<Box<FixPlan>>) -> Answer {
    Answer::FixPlan { form, plan }
}

pub(crate) fn issue_draft(form: u64, draft: Answered<Box<IssueDraft>>) -> Answer {
    Answer::IssueDraft { form, draft }
}

pub(crate) fn issues(form: u64, issues: Answered<OpenIssues>) -> Answer {
    Answer::Issues { form, issues }
}

pub(crate) fn agents(form: u64, agents: Answered<Vec<String>>) -> Answer {
    Answer::Agents { form, agents }
}

pub(crate) fn repositories(form: u64, found: Answered<Vec<PathBuf>>) -> Answer {
    Answer::Repositories { form, found }
}

pub(crate) fn project_changed(form: u64, change: Change, result: Answered<Changed>) -> Answer {
    Answer::Project {
        form,
        change,
        result,
    }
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
    /// What an issue from the note of a run would say.
    Issue(ProjectName, TaskId, Option<u32>),
    /// The open issues.
    Issues,
    Repositories,
    /// That the daemon does it.
    Do(ProjectName, Purpose, Box<Request>),
    /// That the projects are changed.
    Project(Work),
    Open(String),
    /// What no dialog asks for.
    Other,
}

/// What `ask` asks for, and the number of the dialog that asks.
pub(crate) fn asked(ask: Ask) -> (u64, Asked) {
    match ask {
        Ask::Agents { form, .. } => (form, Asked::Agents),
        Ask::Plan {
            form,
            project,
            task,
        } => (form, Asked::PullRequest(project, task)),
        Ask::MergePlan {
            form,
            project,
            task,
        } => (form, Asked::Merge(project, task)),
        Ask::FixPlan {
            form,
            project,
            task,
        } => (form, Asked::Fix(project, task)),
        Ask::IssueDraft {
            form,
            project,
            task,
            run,
        } => (form, Asked::Issue(project, task, run)),
        Ask::Issues { form, .. } => (form, Asked::Issues),
        Ask::Repositories { form, .. } => (form, Asked::Repositories),
        Ask::Do {
            form,
            project,
            purpose,
            request,
        } => (form, Asked::Do(project, purpose, Box::new(request))),
        Ask::Project { form, work } => (form, Asked::Project(work)),
        Ask::Open { url } => (0, Asked::Open(url)),
        Ask::RefreshUsage | Ask::Talk { .. } | Ask::Finish { .. } | Ask::Changes { .. } => {
            (0, Asked::Other)
        }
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
        Asked::Issue(..) => issue_draft(form, Err(why)),
        Asked::Issues => issues(form, Err(why)),
        Asked::Repositories => repositories(form, Err(why)),
        Asked::Do(project, purpose, _) => done(form, project, purpose, Err(why)),
        Asked::Project(work) => project_changed(form, change_of(&work), Err(why)),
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
        Asked::Issue(..) => {
            let draft = super::note_draft(&super::with_a_note().1);
            issue_draft(form, Ok(Box::new(draft)))
        }
        Asked::Issues => issues(form, Ok(super::issues())),
        Asked::Repositories => repositories(form, Ok(super::repositories())),
        Asked::Do(project, purpose, _) => {
            let id = purpose.task().map_or(1, TaskId::get);
            let task = super::task(id, TaskState::Running, "why", 1).task;
            done(form, project, purpose, Ok(Box::new(Response::Task(task))))
        }
        Asked::Project(work) => {
            let spaces = app.spaces.iter();
            let projects =
                spaces.map(|space| (super::project(space.project.as_str()), space.label.clone()));
            let changed = Changed {
                projects: projects.collect(),
                added: None,
            };
            project_changed(form, change_of(&work), Ok(changed))
        }
        Asked::Open(_) | Asked::Other => panic!("no dialog asked"),
    }
}

/// The dialog that asks for `work`.
pub(crate) fn change_of(work: &Work) -> Change {
    match work {
        Work::Add(_) => Change::Add,
        Work::Rename(project, _) => Change::Rename(project.clone()),
        Work::Remove(project) => Change::Remove(project.clone()),
    }
}

/// Answers what was asked last with an error.
#[track_caller]
pub(crate) fn refuse_last(app: &mut App, why: &str) {
    let (form, asked) = asked(app.asks.pop().expect("nothing was asked"));
    app.answered(refused(form, asked, why));
}
