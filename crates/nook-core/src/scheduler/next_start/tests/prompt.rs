//! Tests of what a person writes for a task that no agent works on yet, see [`crate::prompt`].

use super::*;
use crate::prompt::NewPrompt;

/// The script of an agent that does what the user wrote if they wrote "keep the name". One that is
/// told to hold waits until [`App::let_go`].
fn listens() -> String {
    let holds = wait_until_exists("\"$(git rev-parse --git-common-dir)/go\"");
    format!("case \"$0\" in *\"keep the name\"*) echo x > fixed;; *hold*) {holds};; *) true;; esac")
}

impl App {
    async fn write_for(&self, id: TaskId, text: &str) -> Result<Task, crate::Error> {
        let new = NewPrompt {
            text: text.to_owned(),
            expects: None,
        };
        self.scheduler
            .edit_prompt(self.project.clone(), id, new)
            .await
    }

    /// A task with `prompt`, which starts if a slot is free.
    async fn request_with(&self, prompt: &str) -> TaskId {
        let mut new = self.new_task();
        new.work = Work::Prompt(prompt.to_owned());
        self.scheduler.request(new).await.unwrap().id
    }

    fn let_go(&self) {
        fs::write(self.repo.path().join(".git/go"), "").unwrap();
    }

    /// A task whose gate failed, and which waits for an automatic retry.
    async fn waits_for_a_retry() -> (Self, Task) {
        let app = app(&listens(), &format!("{RETRY}{NEEDS_FIXED}"));
        let failed = app.run_one().await;
        assert!(failed.next_start().is_some(), "{}", failed.reason);
        (app, failed)
    }
}

/// How often `text` is in `whole`.
fn count(whole: &str, text: &str) -> usize {
    whole.matches(text).count()
}

#[tokio::test]
async fn an_automatic_retry_gets_what_was_added_and_comes_when_it_was_planned() {
    let (app, failed) = App::waits_for_a_retry().await;
    let (id, planned) = (failed.id, failed.next_start().unwrap());

    let added = app.write_for(id, "keep the name").await.unwrap();
    assert_eq!(added, failed);
    app.write_for(id, "and\nthe order").await.unwrap();
    // It fits alone, and not with the others.
    let long = "x".repeat(crate::prompt::LONGEST_TEXT);
    let refused = app.write_for(id, &long).await.unwrap_err();
    assert!(refused.to_string().contains("too long"), "{refused}");
    assert_eq!(app.planned().await, [(app.project.clone(), id, planned)]);

    app.start_as(id, planned).await;
    let retried = app.ended(id).await;

    // The gate ran after the agent had ended.
    assert_eq!(retried.state, TaskState::Passed, "{}", retried.reason);
    assert_eq!(retried.runs, 2);
    assert_eq!(retried.retries.report().unwrap().had, 1);
    let told = app.last_prompt(id);
    for text in ["a prompt", "keep the name", "and\nthe order"] {
        assert_eq!(count(&told, text), 1, "{text}: {told}");
    }
    let history = app.open_store().history(id).unwrap();
    assert_eq!(history.undelivered.prompts(), [""; 0]);
    let details = app.scheduler.task_details(&app.project, id).await.unwrap();
    let asked = details.asked.iter().map(|part| (&*part.text, part.run));
    let expected = [
        ("a prompt", Some(1)),
        ("keep the name", Some(2)),
        ("and\nthe order", Some(2)),
    ];
    assert_eq!(asked.collect::<Vec<_>>(), expected);
    assert_eq!(retried.prompt.as_deref(), Some("a prompt"));
}

#[tokio::test]
async fn an_automatic_retry_that_waits_for_a_slot_gets_what_is_added_then() {
    let (app, failed) = App::waits_for_a_retry().await;
    let id = failed.id;
    let holds = app.request_with("hold").await;
    let waits = app.start_as(id, failed.next_start().unwrap()).await;
    assert_eq!(waits.state, TaskState::Queued);

    let added = app.write_for(id, "keep the name").await.unwrap();
    assert_eq!((added.state, added.turn), (waits.state, waits.turn));
    app.let_go();
    app.ended(holds).await;

    let retried = app.ended(id).await;
    assert_eq!(retried.state, TaskState::Passed, "{}", retried.reason);
    assert_eq!(count(&app.last_prompt(id), "keep the name"), 1);
}

#[tokio::test]
async fn a_task_that_waits_for_a_slot_starts_with_its_new_text() {
    let app = app(&listens(), NEEDS_FIXED);
    let holds = app.request_with("hold").await;
    let waits = app.request().await;
    let before = app.task(waits);
    assert_eq!(before.state, TaskState::Queued);

    let changed = app.write_for(waits, "keep the name").await.unwrap();
    assert_eq!((changed.state, &changed.turn), (before.state, &before.turn));
    app.let_go();
    app.ended(holds).await;

    let ended = app.ended(waits).await;
    assert_eq!(ended.state, TaskState::Passed, "{}", ended.reason);
    let told = app.last_prompt(waits);
    assert!(told.starts_with("keep the name"), "{told}");
    assert!(!told.contains("a prompt"), "{told}");
    let refused = app.write_for(waits, "too late").await.unwrap_err();
    assert!(
        refused.to_string().contains("resume --or-retry"),
        "{refused}"
    );
}

#[tokio::test]
async fn a_run_that_the_user_starts_before_the_automatic_retry_gets_what_was_added() {
    let project = |app: &App| app.project.clone();
    for (prompt, texts) in [
        (None, vec!["a prompt", "keep the name"]),
        (
            Some("now this"),
            vec!["a prompt", "keep the name", "now this"],
        ),
    ] {
        let (app, failed) = App::waits_for_a_retry().await;
        app.write_for(failed.id, "keep the name").await.unwrap();
        let prompt = prompt.map(str::to_owned);
        let retried = app.scheduler.retry(project(&app), failed.id, prompt, None);
        retried.await.unwrap();
        assert_eq!(app.ended(failed.id).await.state, TaskState::Passed);
        let told = app.last_prompt(failed.id);
        let at: Vec<_> = texts.iter().map(|text| told.find(text).unwrap()).collect();
        assert!(at.is_sorted(), "{told}");
        assert_eq!(count(&told, "keep the name"), 1, "{told}");
    }

    // Before or after the user saw what a fix would do.
    for is_planned_first in [true, false] {
        let (app, failed) = App::waits_for_a_retry().await;
        let id = failed.id;
        let mut plan = app.scheduler.plan_fix(project(&app), id).await.unwrap();
        app.write_for(id, " keep the name\n").await.unwrap();
        if !is_planned_first {
            plan = app.scheduler.plan_fix(project(&app), id).await.unwrap();
        }
        let (faults, prompt) = (plan.faults(), plan.prompt.clone());
        let fixed = app.scheduler.fix(project(&app), id, faults, prompt, None);
        fixed.await.unwrap();
        assert_eq!(app.ended(id).await.state, TaskState::Passed);
        let told = app.last_prompt(id);
        assert_eq!(count(&told, "keep the name"), 1, "{told}");
        assert!(told.contains(plan.prompt.trim_end()), "{told}");
        let history = app.open_store().history(id).unwrap();
        assert_eq!(history.undelivered.prompts(), [""; 0]);
    }
}

#[tokio::test]
async fn a_fix_gets_a_text_that_a_conversation_in_between_did_not_deliver() {
    let (app, failed) = App::waits_for_a_retry().await;
    let (id, project) = (failed.id, app.project.clone());
    let plan = app.scheduler.plan_fix(project.clone(), id).await.unwrap();
    app.write_for(id, "keep the name").await.unwrap();
    // The user opens a conversation and leaves it without a word.
    let mut store = app.open_store();
    let stop = store.history(id).unwrap().if_untouched().unwrap();
    let talk = StateChanged::new(failed.state, Trigger::Talk, "test".to_owned()).unwrap();
    let talk = talk.with_retry(Retry {
        prompt: Some("a prompt".to_owned()),
        agent: "fake".to_owned(),
        interactive: true,
        fix: Vec::new(),
    });
    store.change_state(id, talk).unwrap();
    store.change_state(id, StateChanged::back_to(stop)).unwrap();

    let (faults, prompt) = (plan.faults(), plan.prompt);
    let fix = app.scheduler.fix(project, id, faults, prompt, None);
    fix.await.unwrap();

    let fixed = app.ended(id).await;
    assert_eq!(fixed.state, TaskState::Passed, "{}", fixed.reason);
    assert_eq!(count(&app.last_prompt(id), "keep the name"), 1);
}

/// Each request works on a thread of its own.
#[tokio::test]
async fn of_two_texts_at_once_that_fit_only_alone_one_is_refused() {
    let (app, failed) = App::waits_for_a_retry().await;
    let [a, b] = ["a", "b"].map(|text| text.repeat(crate::prompt::LONGEST_TEXT * 2 / 3));

    let (a, b) = tokio::join!(app.write_for(failed.id, &a), app.write_for(failed.id, &b));

    assert_ne!(a.is_ok(), b.is_ok());
    let history = app.open_store().history(failed.id).unwrap();
    assert_eq!(history.asked.len(), 2);
}

#[tokio::test]
async fn a_fix_that_is_too_long_with_what_was_added_is_refused_before_it_starts() {
    let (app, failed) = App::waits_for_a_retry().await;
    let (id, project) = (failed.id, app.project.clone());
    let plan = app.scheduler.plan_fix(project.clone(), id).await.unwrap();
    // It fits with what was asked before, and not with the text of the fix.
    let long = "x".repeat(crate::prompt::LONGEST_TEXT - 100);
    app.write_for(id, &long).await.unwrap();

    let (faults, prompt) = (plan.faults(), plan.prompt);
    let fix = app.scheduler.fix(project, id, faults, prompt, None);
    let refused = fix.await.unwrap_err();

    assert!(refused.to_string().contains("too long"), "{refused}");
    assert_eq!(app.task(id), failed);
    let history = app.open_store().history(id).unwrap();
    assert_eq!(history.undelivered.prompts(), [long]);
}

#[tokio::test]
async fn the_long_first_prompt_again_is_no_text_that_comes_on_top_of_it() {
    let app = app(&listens(), NEEDS_FIXED);
    let first = "x".repeat(crate::prompt::LONGEST_TEXT * 2 / 3);
    let id = app.request_with(&first).await;
    app.ended(id).await;
    let retry = |prompt| {
        app.scheduler
            .retry(app.project.clone(), id, Some(prompt), None)
    };

    let refused = retry(first.clone() + "y").await.unwrap_err();
    assert!(refused.to_string().contains("too long"), "{refused}");
    retry(first).await.unwrap();
    assert_eq!(app.ended(id).await.runs, 2);
}

#[tokio::test]
async fn a_task_that_cannot_be_resumed_is_retried_only_if_the_user_wants_that() {
    let app = app(&listens(), NEEDS_FIXED);
    let failed = app.run_one().await;
    let id = failed.id;
    assert_eq!(failed.state, TaskState::Failed, "{}", failed.reason);
    let resume = |prompt: &str, or_retry| {
        let prompt = Some(prompt.to_owned());
        app.scheduler
            .resume(app.project.clone(), id, prompt, or_retry)
    };

    let refused = resume("keep the name", false).await.unwrap_err();
    assert!(
        refused.to_string().contains("cannot be resumed"),
        "{refused}"
    );
    let refused = resume(" ", true).await.unwrap_err();
    assert_eq!(refused.to_string(), "the prompt is empty");
    let long = "x".repeat(crate::prompt::LONGEST_TEXT);
    let refused = resume(&long, true).await.unwrap_err();
    assert!(refused.to_string().contains("too long"), "{refused}");
    assert_eq!(app.task(id), failed);

    resume("keep the name", true).await.unwrap();
    let ended = app.ended(id).await;
    assert_eq!(ended.state, TaskState::Passed, "{}", ended.reason);
    let changes = app.changes(id);
    let again = changes.iter().find(|change| change.starts_run()).unwrap();
    assert_eq!(again.reason, "the user asked for a retry");
    assert!(!again.resumes);

    // Nobody retries a task that passed.
    let refused = resume("more", true).await.unwrap_err();
    assert!(
        refused.to_string().contains("cannot be resumed"),
        "{refused}"
    );
    assert_eq!(app.task(id), ended);
}

#[tokio::test]
async fn a_conversation_gets_a_text_only_if_its_agent_can() {
    let script = listens();
    let settings = |interactive: &str| {
        format!(
            "max_parallel = 1\n[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
             args = [\"-c\", '''{script}''', \"{{prompt}}\"]\ninteractive_args = {interactive}\n"
        )
    };
    let app = App::new(&settings("[\"{prompt}\"]"));
    let holds = app.request_with("hold").await;
    let mut new = app.new_task();
    (new.work, new.after) = (Work::Conversation(Some("a".to_owned())), vec![holds]);
    let id = app.scheduler.request(new).await.unwrap().id;

    let changed = app.write_for(id, "b").await.unwrap();
    assert_eq!(changed.prompt.as_deref(), Some("b"));
    app.repo.write_nook_toml(&settings("[]"));
    app.repo.commit("no prompt");
    let refused = app.write_for(id, "c").await.unwrap_err();
    let says = "does not get a prompt when it runs interactively";
    assert!(refused.to_string().contains(says), "{refused}");
    assert_eq!(app.write_for(id, " ").await.unwrap().prompt, None);
    app.let_go();
    app.ended(holds).await;
}

#[tokio::test]
async fn an_automatic_retry_after_a_conversation_gets_a_text_because_it_works_alone() {
    let app = app(&listens(), &format!("{RETRY}{NEEDS_FIXED}"));
    let (_, loaded) = load_project(&app.nook, &app.project).unwrap();
    let mut store = app.open_store();
    let first = TaskCreated {
        interactive: true,
        ..created("nook/1")
    };
    let id = store.create_task(|_| first).unwrap().id;
    store
        .record(id, Event::ConfigRecorded((&loaded).into()))
        .unwrap();
    for (from, trigger, failure) in [
        (TaskState::Preparing, Trigger::PreparationSucceeded, None),
        (TaskState::Running, Trigger::AgentSucceeded, None),
        (
            TaskState::Verifying,
            Trigger::CheckFailed,
            Some(Failure::Check),
        ),
    ] {
        let mut change = StateChanged::new(from, trigger, "test".to_owned()).unwrap();
        change.failure = failure;
        store.change_state(id, change).unwrap();
    }
    assert!(app.task(id).interactive);

    // The agent has no `interactive_args`.
    app.write_for(id, "keep the name").await.unwrap();

    let history = app.open_store().history(id).unwrap();
    assert_eq!(history.undelivered.prompts(), ["keep the name"]);
}
