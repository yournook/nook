//! What was asked in each run of a task.

use nook_core::config::OnFail;
use nook_core::event::AgentExtended;
use nook_core::fix::Fault;
use nook_core::note::FORM;
use nook_core::requests::{AskedBy, AskedPart, Requests};
use nook_core::status::{AgentReport, Operations};
use nook_core::task::TaskId;

use super::*;
use crate::app::App;
use crate::reader::Results;
use crate::theme::Scheme;

/// A run whose agent got `whole` for `prompt`.
pub(crate) fn agent_run(run: u32, agent: &str, prompt: &str, whole: &str) -> AgentReport {
    AgentReport {
        run,
        agent: agent.to_owned(),
        account: None,
        has_account: false,
        repositories: None,
        repositories_changed: None,
        resumed: false,
        prompt: Some(prompt.to_owned()),
        agent_prompt: Some(whole.to_owned()),
        added: AgentExtended::default(),
        fix: Vec::new(),
        last_message: None,
        note: None,
        issue: None,
        session: None,
        operations: Operations::default(),
        gates_during: None,
    }
}

/// A run that fixes two things, whose agent got `whole` for `prompt`.
pub(crate) fn fix_run(run: u32, agent: &str, prompt: &str, whole: &str) -> AgentReport {
    let name = "test".to_owned();
    let base = "main".to_owned();
    AgentReport {
        fix: vec![Fault::CheckFailed { name }, Fault::Conflict { base }],
        ..agent_run(run, agent, prompt, whole)
    }
}

/// What the user wrote for `run`.
pub(crate) fn asked_for(text: &str, run: u32) -> AskedPart {
    AskedPart {
        text: text.to_owned(),
        by: AskedBy::User,
        run: Some(run),
    }
}

/// `results` of a task whose agent had these `runs`.
pub(crate) fn asked_in(mut results: Results, runs: Vec<AgentReport>) -> Results {
    let details = &mut results.details;
    if let Some(last) = runs.last().cloned() {
        details.runs = last.run;
        // The gates of `results` are those of the first run.
        details.settled_in_run = (last.run > 1).then_some(1);
        (details.agent, details.prompt) = (Some(last.agent), last.prompt);
        details.agent_prompt = last.agent_prompt;
    }
    // A run with the words of an earlier one adds nothing.
    let mut parts: Vec<AskedPart> = Vec::new();
    for run in &runs {
        if let Some(text) = run.asked()
            && parts.iter().all(|part| part.text != text)
        {
            parts.push(asked_for(text, run.run));
        }
    }
    details.asked = parts;
    details.agent_runs = runs;
    results
}

/// What was asked in a task, after `o`, by the name of the picture: in one that ran once,
/// in one that was resumed with a text and without one, in one that ran again with another
/// prompt, in one whose second run was a fix, and in one whose agents got a long text before
/// the prompt.
pub(crate) fn asked_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    const ASKED: &str = "Use the new logger in the mailer\n\n\
                         The old one writes to a file that nobody reads.";
    const AGAIN: &str = "Log the address of the receiver too\n\n\
                         Support needs it to find a lost mail.";
    const FIX: &str = "Fix what is wrong with task 11. An agent worked on it before you, \
                       in this worktree and on the branch nook/11.\n\n\
                       ## The pull request conflicts with main\n\n\
                       Merge origin/main.";
    const RULES: &str = "You work in the repository of a shop.\n\
                         Read CONTRIBUTING.md before you change anything.\n\
                         Write a test for everything that you change.";
    // The agent of the retry also gets what was asked first.
    let asked = |prompt: &str| {
        let mut requests = Requests::new(Some(ASKED.to_owned()));
        requests.add(Some(prompt));
        requests.text(prompt)
    };
    let ruled = |run, prompt| {
        let whole = format!("{RULES}\n\n{}\n\n{FORM}", asked(prompt));
        agent_run(run, "claude-rules", prompt, &whole)
    };
    let skilled = |text: &str| format!("/pstack:poteto-mode {text}\n\n{FORM}");
    let poteto = |run, prompt| agent_run(run, "claude-poteto", prompt, &skilled(&asked(prompt)));
    let shown = |runs| {
        let (tasks, _) = like_the_design();
        let mut app = app(scheme, tasks);
        app.spaces.shown_mut().select(TaskId::new(11).unwrap());
        app.settle_details();
        render(&mut app, size.0, size.1);
        let overview = app.spaces.shown().selected_task().unwrap().clone();
        let files = [("src/mailer.rs", Some((12, 5)))];
        let results = changed(results(&overview), &["Use the new logger"], &files);
        let results = checked(results, "test", 0, OnFail::Fail);
        open(&mut app, asked_in(results, runs), &text_like_the_design);
        press_keys(&mut app, "o");
        app
    };
    let first = agent_run(1, "claude", ASKED, &format!("{ASKED}\n\n{FORM}"));
    let fix = fix_run(2, "claude-poteto", FIX, &skilled(FIX));
    let resumed = vec![
        first.clone(),
        resumed_run(2, Some(AGAIN)),
        resumed_run(3, None),
    ];
    vec![
        ("asked", shown(vec![poteto(1, ASKED)])),
        ("asked-resumed", shown(resumed)),
        ("asked-runs", shown(vec![first, poteto(2, AGAIN)])),
        ("asked-fix", shown(vec![poteto(1, ASKED), fix])),
        ("asked-long", shown(vec![ruled(1, ASKED), ruled(2, AGAIN)])),
    ]
}
