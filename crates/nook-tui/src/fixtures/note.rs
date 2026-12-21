//! Notes of an agent, and the issue that is drafted from one.

use nook_core::config::OnFail;
use nook_core::event::{AgentNote, SignalKind, Subject};
use nook_core::note::{LastMessage, NOTE_LEFT};
use nook_core::note_issue::IssueDraft;
use nook_core::subscription::TaskOverview;
use nook_core::task::TaskState;
use ratatui::crossterm::event::{Event, KeyCode};

use super::*;
use crate::app::App;
use crate::fixtures::answers::Asked;
use crate::reader::Results;
use crate::theme::Scheme;

/// A note of an agent, complete and not cut.
pub(crate) fn note(text: &str) -> AgentNote {
    AgentNote {
        text: text.to_owned(),
        is_cut: false,
        is_complete: true,
    }
}

/// Task 11 of [`like_the_design`], whose agent left a note while every gate passed, and
/// its results.
pub(crate) fn with_a_note() -> (TaskOverview, Results) {
    const NOTE: &str = "A retry can hang in the mailer\n\n\
                        If the server closes the connection while send() waits, the loop in \
                        src/mailer.rs never ends. I did not change it, because the task is about \
                        the logger. It needs an issue of its own.";
    let (mut tasks, _) = like_the_design();
    let mut overview = by_id(&mut tasks, 11).clone();
    let detail = format!("{NOTE_LEFT}A retry can hang in the mailer");
    overview.task.state = TaskState::NeedsReview;
    overview.task.reason = format!("every check passed, but {detail}");
    overview.note = Some("A retry can hang in the mailer".to_owned());
    let files = [("src/mailer.rs", Some((12, 5)))];
    let results = changed(results(&overview), &["Use the new logger"], &files);
    let mut results = checked(results, "test", 0, OnFail::Fail);
    let run = &mut results.details.agent_runs[0];
    run.note = Some(note(NOTE));
    run.last_message = Some(LastMessage {
        text: format!(
            "The mailer uses the new logger now, and every test passes.\n\n\
             <nook-note>\n{NOTE}\n</nook-note>"
        ),
        is_cut: false,
    });
    let subject = Some(Subject::Note { run: 1 });
    results.details.signals = vec![signal(SignalKind::NoteLeft, subject, &detail)];
    (overview, results)
}

/// What Nook drafts from the note of the first run of `results`, as the daemon does.
pub(crate) fn note_draft(results: &Results) -> IssueDraft {
    let details = &results.details;
    let note = details.agent_runs[0].note.as_ref().expect("a note");
    let (id, branch) = (details.task.id, &details.task.branch);
    IssueDraft {
        run: 1,
        repository: "yournook/app".to_owned(),
        title: note.first_line(),
        body: format!(
            "{}\n\n---\nFrom a note that the agent of Nook task {id} left in run 1, on the \
             branch `{branch}`.\n",
            note.text
        ),
    }
}

/// Gives the open dialog for an issue what Nook drafted, or why it drafted nothing.
#[track_caller]
pub(crate) fn give_draft(app: &mut App, draft: Result<IssueDraft, &str>) {
    let at = app
        .asks
        .iter()
        .position(|ask| matches!(answers::of(ask), (_, Asked::Issue(..))));
    let Some((form, Asked::Issue(..))) = at.map(|at| answers::asked(app.asks.remove(at))) else {
        panic!("no draft was asked for");
    };
    let draft = draft.map(Box::new).map_err(str::to_owned);
    app.answered(answers::issue_draft(form, draft));
}

/// The screens of [`with_a_note`], by the name of the picture: the board with its card,
/// its details, the last message of the agent in them, the question before it is
/// approved, and the dialog for an issue from the note.
pub(crate) fn note_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let board = || {
        let (overview, results) = with_a_note();
        let (tasks, _) = like_the_design();
        let mut app = app(scheme, tasks);
        put(&mut app, overview);
        app.spaces.shown_mut().select(results.details.task.id);
        app.settle_details();
        render(&mut app, size.0, size.1);
        (app, results)
    };
    let details = |keys| {
        let (mut app, results) = board();
        open(&mut app, results, &text_like_the_design);
        press_keys(&mut app, keys);
        app
    };
    let (mut issue, results) = board();
    open(&mut issue, results.clone(), &text_like_the_design);
    issue.event(Event::Key(KeyCode::Char('I').into()));
    give_draft(&mut issue, Ok(note_draft(&results)));
    let (mut card, results) = board();
    give_results(&mut card, results);
    vec![
        ("board-note", card),
        ("details-note", details("")),
        // Below the note is the gate.
        ("details-last-message", details("jj")),
        ("approve-note", details("a")),
        ("issue-note", issue),
    ]
}
