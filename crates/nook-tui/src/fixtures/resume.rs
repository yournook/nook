//! Tasks that a person wants to go on, with what the daemon says about that.

use nook_protocol::status::{AgentReport, IfResumed};

use super::*;
use crate::app::App;
use crate::asker::Answer;
use crate::theme::Scheme;

/// Why a task cannot be resumed, as long as such a reason gets.
pub(crate) const GONE: &str = "the record of its last conversation is gone: \
     /Users/mika/.claude/projects/-Users-mika-shop/0a218508-f669-482b-ad25-ea58910aeb76.jsonl: \
     No such file or directory (os error 2)";

/// What the daemon says about `overview`, which cannot be resumed because of `why`, if there
/// is such a reason.
pub(crate) fn about_resume(overview: &Task, why: Option<&str>) -> TaskDetails {
    let does = IfResumed {
        agent: "claude".to_owned(),
        talks: overview.prompt.is_none(),
        prompt: None,
    };
    TaskDetails {
        cannot_resume: why.map(str::to_owned),
        if_resumed: why.is_none().then_some(does),
        ..*results(overview).details
    }
}

/// Answers whether the task of the open dialog can be resumed, which was asked last, and which
/// agents there are, if that is asked for then.
#[track_caller]
pub(crate) fn give_resume(app: &mut App, why: Option<&str>) {
    let answer = resume_answer(app, why);
    app.answered(answer);
    if matches!(answers::all(&app.asks).last(), Some((_, Asked::Agents))) {
        press_keys(app, "");
    }
}

/// The answer of [`give_resume`], before it is there.
#[track_caller]
pub(crate) fn resume_answer(app: &mut App, why: Option<&str>) -> Answer {
    let Some((form, Asked::Resume(_, id))) = app.asks.pop().map(answers::asked) else {
        panic!("the daemon was not asked");
    };
    let overview = app.spaces.shown().live.task(id).expect("the task is known");
    answers::resume(form, Ok(Box::new(about_resume(overview, why))))
}

/// A run that the user began with a resume, for which they wrote `prompt`.
pub(crate) fn resumed_run(run: u32, prompt: Option<&str>) -> AgentReport {
    let whole = format!(
        "You go on with task 11, which had stopped. What you changed is still here, in this \
         worktree and on the branch nook/11.\n\n## Where the task stands\n\n\
         error: the agent was interrupted\n\n## What the user asks for now\n\n{}",
        prompt.unwrap_or("Go on from where you stopped.")
    );
    AgentReport {
        resumed: true,
        prompt: prompt.map(str::to_owned),
        ..agent_run(run, "claude", "", &whole)
    }
}

/// The dialog of a resume, by the name of the picture: of a task that can be resumed, of one
/// that can only be retried, and of one that can be neither.
pub(crate) fn resume_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let shown = |id, why| {
        let (tasks, _) = like_the_design();
        let mut app = app(scheme, tasks);
        render(&mut app, size.0, size.1);
        app.spaces.shown_mut().select(TaskId::new(id).unwrap());
        app.settle_details();
        type_keys(&mut app, "t");
        give_resume(&mut app, why);
        app
    };
    vec![
        ("resume", shown(17, None)),
        ("resume-gone", shown(17, Some(GONE))),
        ("resume-refused", shown(12, Some(GONE))),
    ]
}
