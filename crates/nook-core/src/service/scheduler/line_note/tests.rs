use nook_protocol::event::Verdict;
use nook_protocol::line_note::{LineNote, LinePlace, MOST_BYTES, Side};
use nook_protocol::reason::event::samples::sample_reasons;

use crate::records::task::{Seen, Task, TaskId, TaskState};
use crate::service::scheduler::fixture::App;

/// Each run writes one more line on top of the file.
const WRITES: &str = r#"
[[agent]]
name = "fake"
command = "/bin/sh"
args = ["-c", "{ echo top; cat a.txt; } > b.txt; mv b.txt a.txt", "{prompt}"]
"#;

fn place(line: u32) -> LinePlace {
    LinePlace {
        path: "a.txt".to_owned(),
        line,
        side: Side::New,
    }
}

async fn to_review() -> (App, TaskId) {
    let app = App::new(WRITES);
    app.repo.write("a.txt", "one\ntwo\n");
    app.repo.commit("a file");
    let task = app.run("a prompt").await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    (app, task.id)
}

impl App {
    async fn note(&self, id: TaskId, place: LinePlace, text: &str) -> Result<Task, String> {
        let noted = { &self.scheduler }.note_line(self.project.clone(), id, place, text.to_owned());
        noted.await.map_err(|error| error.to_string())
    }

    async fn settle(&self, id: TaskId, note: &LineNote, settled: bool) -> Result<Task, String> {
        let settle =
            { &self.scheduler }.settle_note(self.project.clone(), id, note.number, settled);
        settle.await.map_err(|error| error.to_string())
    }

    async fn reject(&self, id: TaskId, reason: &str) -> Result<Task, String> {
        let reason = reason.to_owned();
        let verdict = Verdict::Rejected { reason };
        let decided = { &self.scheduler }.decide(self.project.clone(), id, None, verdict);
        let (task, _) = decided.await.map_err(|error| error.to_string())?;
        Ok(task)
    }

    fn how_many_events(&self, id: TaskId) -> usize {
        self.open_store().events(id).unwrap().len()
    }
}

/// Protects `docs/task-model.md#notes-on-lines`.
#[tokio::test]
async fn a_note_goes_along_with_every_rejection_until_it_is_settled() {
    let (app, id) = to_review().await;
    let task = app.note(id, place(3), " Say three. \n").await.unwrap();
    let note = &task.line_notes[0];
    assert_eq!(
        (note.code.as_str(), note.text.as_str()),
        ("two", "Say three.")
    );
    assert_eq!(Some(&note.commit), task.commit.as_ref());
    assert_eq!(
        app.reject(id, "").await.unwrap().reason,
        "a.txt:3  Say three."
    );

    let retry = { &app.scheduler }.retry(app.project.clone(), id, None, None);
    retry.await.unwrap();
    let task = app.end(id).await;
    let note = &task.line_notes[0];
    assert_eq!((note.place.line, note.is_gone), (4, false));
    assert_eq!(Some(&note.commit), task.commit.as_ref());
    assert_eq!((task.runs, task.new_notes()), (2, 0));

    let open = app.note(id, place(1), "No.").await.unwrap();
    app.settle(id, &open.line_notes[1], true).await.unwrap();
    let rejected = app.reject(id, "Again.").await.unwrap();
    assert_eq!(rejected.reason, "a.txt:4  Say three.\n\nAgain.");
}

#[tokio::test]
async fn a_rejection_says_why() {
    let (app, id) = to_review().await;
    let error = app.reject(id, " \n").await.unwrap_err();
    assert!(error.starts_with("say why task"), "{error}");
    assert_eq!(app.reject(id, "No.").await.unwrap().reason, "No.");
}

#[tokio::test]
async fn only_a_line_of_the_changes_gets_a_note_and_only_one_that_fits() {
    let (app, id) = to_review().await;
    let before = app.how_many_events(id);
    let refused = app.note(id, place(4), "Why?").await.unwrap_err();
    assert_eq!(refused, "a.txt has no line 4 in the changes");
    assert!(app.note(id, place(1), " ").await.is_ok(), "there is none");
    assert_eq!(app.how_many_events(id), before);

    // The line says `top`, and the path is `a.txt`.
    let rest = MOST_BYTES - "a.txttop".len();
    app.note(id, place(1), &"x".repeat(rest)).await.unwrap();
    let refused = app.note(id, place(1), &"x".repeat(rest + 1)).await;
    let refused = refused.unwrap_err();
    assert!(refused.contains("would be too long"), "{refused}");
    let refused = app.note(id, place(2), "Why?").await.unwrap_err();
    assert!(refused.contains("would be too long"), "{refused}");

    // One that is settled does not go along, but it does once it is open again.
    let long = app.open_store().task(id).unwrap().line_notes[0].clone();
    app.settle(id, &long, true).await.unwrap();
    let short = app.note(id, place(2), "Why?").await.unwrap();
    let refused = app.settle(id, &long, false).await.unwrap_err();
    assert!(refused.contains("would be too long"), "{refused}");
    app.settle(id, &short.line_notes[1], true).await.unwrap();
    app.settle(id, &long, false).await.unwrap();
    let task = app.note(id, place(1), "").await.unwrap();
    assert_eq!(task.line_notes.len(), 1);

    let old = LinePlace {
        side: Side::Old,
        ..place(2)
    };
    let task = app.note(id, old, "Keep it.").await.unwrap();
    assert_eq!(task.line_notes[1].code, "two");
    assert_ne!(Some(&task.line_notes[1].commit), task.commit.as_ref());
}

#[tokio::test]
async fn a_note_is_settled_and_open_again_and_stays_as_it_is_in_a_closed_task() {
    let (app, id) = to_review().await;
    let task = app.note(id, place(1), "Why?").await.unwrap();
    let note = task.line_notes[0].clone();
    for settled in [true, false] {
        let task = app.settle(id, &note, settled).await.unwrap();
        assert_eq!(task.line_notes[0].is_settled, settled);
        let before = app.how_many_events(id);
        app.settle(id, &note, settled).await.unwrap();
        assert_eq!(app.how_many_events(id), before, "nothing changed");
    }
    let other = LineNote {
        number: note.number + 100,
        ..note.clone()
    };
    let refused = app.settle(id, &other, true).await.unwrap_err();
    assert_eq!(refused, format!("task {id} has no such note anymore"));

    let drop = { &app.scheduler }.drop_task(app.project.clone(), id, None);
    drop.await.unwrap();
    let refused = app.settle(id, &note, true).await.unwrap_err();
    assert_eq!(refused, format!("task {id} is dropped"));
    let refused = app.note(id, place(1), "Why?").await.unwrap_err();
    assert_eq!(refused, format!("task {id} is dropped"));
}

/// Protects `docs/task-model.md#what-was-seen`.
#[tokio::test]
async fn what_was_seen_is_kept_until_the_task_runs_again() {
    let (app, id) = to_review().await;
    let reasons = sample_reasons();
    let see = |run| {
        let seen = Seen { task: id, run };
        { &app.scheduler }.see_reasons(app.project.clone(), seen, sample_reasons())
    };
    assert!(see(Some(2)).await.is_err());
    assert_eq!(see(Some(1)).await.unwrap().seen_reasons, reasons);
    let before = app.how_many_events(id);
    assert_eq!(see(None).await.unwrap().seen_reasons, reasons);
    assert_eq!(app.how_many_events(id), before, "they are known");

    app.reject(id, "No.").await.unwrap();
    let retry = { &app.scheduler }.retry(app.project.clone(), id, None, None);
    retry.await.unwrap();
    assert_eq!(app.end(id).await.seen_reasons, []);
}
