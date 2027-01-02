//! What only this device knows of a computer: which reasons were seen, and the notes that were not
//! sent yet.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use nook_app_model::TaskKey;
use nook_app_model::new_task::Sent;
use nook_app_model::nook_protocol::lead::LeadOf;
use nook_app_model::nook_protocol::open_terminal::TerminalOf;
use nook_app_model::notes::{Notes, Side};
use nook_app_model::review::Seen;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::new_task::TaskToStart;

/// Of notes, and of texts. The oldest ones are forgotten.
const MOST_DRAFTS: usize = 100;

pub(crate) struct Kept {
    dir: PathBuf,
    pub(crate) seen: Seen,
    drafts: Vec<Draft>,
    texts: Vec<Written>,
    on_their_way: Vec<OnItsWay>,
    new_task: Begun,
}

/// What was sent to an agent, until it has arrived.
#[derive(Serialize, Deserialize)]
struct OnItsWay {
    about: About,
    text: String,
}

/// A task that is not there yet, as far as this device knows.
#[derive(Default, Serialize, Deserialize)]
struct Begun {
    draft: Option<TaskToStart>,
    sent: Option<Sent>,
}

/// What a text is for that a person writes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum About {
    Action {
        task: TaskKey,
        by: String,
    },
    Note {
        task: TaskKey,
        run: u32,
        path: String,
        side: Side,
        line: u32,
    },
    /// What to say next to its agent.
    Talk {
        task: TaskKey,
    },
    Lead {
        of: LeadOf,
    },
    /// What to type next in a terminal. It can be a password, so it is only in memory, and there is
    /// no form of it for a file.
    #[serde(skip)]
    Terminal {
        of: TerminalOf,
    },
}

impl About {
    fn is_for_the_disk(&self) -> bool {
        !matches!(self, Self::Terminal { .. })
    }
}

/// It is kept with each letter, because a sheet can close at any time: by a tap, with another
/// size of the window, or with the app.
#[derive(Serialize, Deserialize)]
struct Written {
    about: About,
    /// The run of the task that the text is about, if it can also be sent in a later one.
    #[serde(default)]
    run: Option<u32>,
    /// What was there before the person wrote.
    began: String,
    /// Those that it began with.
    #[serde(default)]
    notes: Notes,
    text: String,
}

#[derive(Serialize, Deserialize)]
struct Draft {
    task: TaskKey,
    /// The lines of another run are others.
    run: u32,
    notes: Notes,
}

impl Kept {
    pub(crate) fn read(dir: PathBuf) -> Self {
        Self {
            seen: Seen::read(&dir.join("seen.json")),
            drafts: read_all(&dir.join("notes.json")),
            texts: read_all(&dir.join("texts.json")),
            on_their_way: read_all(&dir.join("on-their-way.json")),
            new_task: { fs::read(dir.join("new-task.json")).ok() }
                .and_then(|kept| serde_json::from_slice(&kept).ok())
                .unwrap_or_default(),
            dir,
        }
    }

    pub(crate) fn new_task(&self) -> Option<&TaskToStart> {
        self.new_task.draft.as_ref()
    }

    pub(crate) fn set_new_task(&mut self, draft: TaskToStart) {
        self.new_task.draft = (!draft.is_blank()).then_some(draft);
        let _ = self.write("new-task", &self.new_task);
    }

    pub(crate) fn sent_task(&self) -> Option<&Sent> {
        self.new_task.sent.as_ref()
    }

    pub(crate) fn set_sent_task(&mut self, sent: Option<Sent>) {
        self.new_task.sent = sent;
        let _ = self.write("new-task", &self.new_task);
    }

    /// The task is there. What the person has written since then stays.
    pub(crate) fn made_task(&mut self, made: &TaskToStart) {
        if self.new_task.draft.as_ref() == Some(made) {
            self.new_task.draft = None;
            let _ = self.write("new-task", &self.new_task);
        }
    }

    pub(crate) fn notes(&self, task: &TaskKey, run: u32) -> Notes {
        let mut drafts = self.drafts.iter();
        let draft = drafts.find(|it| it.task == *task && it.run == run);
        draft.map_or_default(|it| it.notes.clone())
    }

    pub(crate) fn set_notes(&mut self, task: &TaskKey, run: u32, notes: Notes) -> io::Result<()> {
        self.drafts.retain(|it| it.task != *task);
        if !notes.is_empty() {
            let task = task.clone();
            self.drafts.push(Draft { task, run, notes });
        }
        let too_many = self.drafts.len().saturating_sub(MOST_DRAFTS);
        self.drafts.drain(..too_many);
        self.write("notes", &self.drafts)
    }

    /// The rejection had these notes in it. Those of a later run, and any written since, stay.
    pub(crate) fn sent(&mut self, task: &TaskKey, run: u32, notes: &Notes) {
        if self.notes(task, run) == *notes {
            // To keep them longer does no harm.
            let _ = self.set_notes(task, run, Notes::default());
        }
    }

    /// What is in the field, which would begin with `begins` if nothing had been written. That is
    /// the text of the `notes`, if there are any.
    pub(crate) fn text(&self, about: &About, begins: &str, notes: &Notes) -> String {
        let Some(kept) = self.texts.iter().find(|it| it.about == *about) else {
            return begins.to_owned();
        };
        if kept.began == begins {
            return kept.text.clone();
        }
        // The notes before the reason are others now.
        match kept.text.strip_prefix(&kept.began) {
            Some(written) => format!("{begins}{written}"),
            // The person has changed the words of the older ones, so these stay as they are.
            None => match notes.since(&kept.notes) {
                new if new.is_empty() => kept.text.clone(),
                new => format!("{}\n\n{}", new.reason(), kept.text),
            },
        }
    }

    /// Whether what [`Kept::text`] gives was written about a run before this one.
    pub(crate) fn is_of_earlier_run(&self, about: &About, run: u32) -> bool {
        let mut texts = self.texts.iter();
        let kept = texts.find(|it| it.about == *about);
        kept.and_then(|it| it.run).is_some_and(|was| was < run)
    }

    /// Nothing is kept if the person has written nothing. That it cannot be written is not said
    /// with each letter: the text is still on the screen.
    pub(crate) fn set_text(
        &mut self,
        about: About,
        run: Option<u32>,
        begins: &str,
        notes: Notes,
        text: &str,
    ) {
        let before = self.texts.iter().position(|it| it.about == about);
        let before = before.map(|at| self.texts.remove(at));
        if text != begins {
            self.texts.push(Written {
                about,
                // What goes on with an older text is still about the older run.
                run: before.map_or(run, |it| it.run),
                began: begins.to_owned(),
                notes,
                text: text.to_owned(),
            });
        }
        let too_many = self.texts.len().saturating_sub(MOST_DRAFTS);
        self.texts.drain(..too_many);
        self.write_texts();
    }

    /// What the person has written since then stays.
    pub(crate) fn sent_text(&mut self, about: &About, sent: &str) {
        self.texts
            .retain(|it| it.about != *about || it.text != sent);
        self.write_texts();
    }

    /// The oldest first.
    pub(crate) fn on_their_way(&self, about: &About) -> Vec<String> {
        let mine = self.on_their_way.iter().filter(|it| it.about == *about);
        mine.map(|it| it.text.clone()).collect()
    }

    pub(crate) fn is_on_its_way(&mut self, about: About, text: &str) {
        let text = text.to_owned();
        self.on_their_way.push(OnItsWay { about, text });
        let too_many = self.on_their_way.len().saturating_sub(MOST_DRAFTS);
        self.on_their_way.drain(..too_many);
        self.write_on_their_way();
    }

    pub(crate) fn has_arrived(&mut self, about: &About, text: &str) {
        let mut all = self.on_their_way.iter();
        let at = all.position(|it| it.about == *about && it.text == text);
        if let Some(at) = at {
            self.on_their_way.remove(at);
            self.write_on_their_way();
        }
    }

    fn write_texts(&self) {
        let texts = self.texts.iter().filter(|it| it.about.is_for_the_disk());
        let _ = self.write("texts", &texts.collect::<Vec<_>>());
    }

    fn write_on_their_way(&self) {
        let texts = { self.on_their_way.iter() }.filter(|it| it.about.is_for_the_disk());
        let _ = self.write("on-their-way", &texts.collect::<Vec<_>>());
    }

    fn write(&self, name: &str, what: &impl Serialize) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let new = self.dir.join(format!("{name}.new"));
        fs::File::create(&new)?.write_all(&serde_json::to_vec(what)?)?;
        fs::rename(new, self.dir.join(format!("{name}.json")))
    }

    /// It does no harm if it cannot be written: the person looks once more.
    pub(crate) fn write_seen(&self) {
        let _ = self.seen.write(&self.dir.join("seen.json"));
    }
}

/// Without those that an older version wrote in another way.
fn read_all<T: DeserializeOwned>(path: &Path) -> Vec<T> {
    let kept = fs::read(path).unwrap_or_default();
    let all: Vec<serde_json::Value> = serde_json::from_slice(&kept).unwrap_or_default();
    let all = all.into_iter().map(serde_json::from_value);
    all.filter_map(Result::ok).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::new_task::IssueView;

    pub(crate) fn key(task: u64) -> TaskKey {
        serde_json::from_value(serde_json::json!({
            "machine": "studio", "project": "app", "task": task,
        }))
        .unwrap()
    }

    fn note(text: &str) -> Notes {
        let mut notes = Notes::default();
        notes.write("src/login.ts", (Side::New, 12), text);
        notes
    }

    #[test]
    fn notes_are_there_again_after_a_restart_but_only_for_the_run_that_they_are_about() {
        let dir = tempfile::tempdir().unwrap();
        // The directory is made with the first note.
        let dir = dir.path().join("studio");
        let mut kept = Kept::read(dir.clone());
        kept.set_notes(&key(1), 2, note("five")).unwrap();
        kept.set_notes(&key(3), 1, note("six")).unwrap();

        let mut kept = Kept::read(dir.clone());
        assert_eq!(kept.notes(&key(1), 2), note("five"));
        assert!(kept.notes(&key(1), 3).is_empty());
        assert!(kept.notes(&key(2), 2).is_empty());

        // They are sent, or a person removes the last one.
        kept.set_notes(&key(1), 2, Notes::default()).unwrap();
        let kept = Kept::read(dir);
        assert!(kept.notes(&key(1), 2).is_empty());
        assert_eq!(kept.notes(&key(3), 1), note("six"));
    }

    #[test]
    fn the_oldest_notes_are_forgotten_if_there_are_too_many() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        for task in 1..=MOST_DRAFTS as u64 + 1 {
            kept.set_notes(&key(task), 1, note("five")).unwrap();
        }
        assert!(kept.notes(&key(1), 1).is_empty());
        assert_eq!(kept.notes(&key(2), 1), note("five"));
    }

    fn none() -> Notes {
        Notes::default()
    }

    fn reject(task: u64) -> About {
        About::Action {
            task: key(task),
            by: "Reject".to_owned(),
        }
    }

    #[test]
    fn a_text_that_was_not_sent_is_there_again_only_where_it_was_written() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        kept.set_text(reject(1), Some(1), "", none(), "五回に");

        let mut kept = Kept::read(dir.path().to_owned());
        assert_eq!(kept.text(&reject(1), "", &none()), "五回に");
        assert_eq!(kept.text(&reject(2), "", &none()), "");

        kept.set_text(reject(1), Some(1), "", none(), "");
        assert_eq!(kept.text(&reject(1), "", &none()), "");
    }

    #[test]
    fn a_reason_goes_on_behind_the_notes_that_were_written_since() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        kept.set_text(
            reject(1),
            Some(1),
            "a.rs:1  one\n\n",
            none(),
            "a.rs:1  one\n\nAnd faster.",
        );
        let now = "a.rs:1  one\na.rs:2  two\n\n";
        assert_eq!(
            kept.text(&reject(1), now, &none()),
            format!("{now}And faster.")
        );
        // Without any change of the person, it is only the notes.
        kept.set_text(reject(1), Some(1), now, none(), now);
        assert_eq!(kept.text(&reject(1), "", &none()), "");
    }

    #[test]
    fn a_new_note_is_in_the_reason_although_the_words_of_the_older_one_were_changed() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        let begins = |notes: &Notes| notes.reason() + "\n\n";
        let mut notes = note("Five");
        let text = "src/login.ts:12  Five, not ten\n\nAnd faster";
        kept.set_text(reject(1), Some(1), &begins(&notes), notes.clone(), text);

        let kept = Kept::read(dir.path().to_owned());
        assert_eq!(kept.text(&reject(1), &begins(&notes), &notes), text);
        notes.write("src/login.ts", (Side::New, 40), "Handle the timeout");
        let now = kept.text(&reject(1), &begins(&notes), &notes);
        assert_eq!(
            now,
            format!("src/login.ts:40  Handle the timeout\n\n{text}")
        );
    }

    #[test]
    fn a_new_task_is_kept_with_its_project_and_its_issue() {
        let dir = tempfile::tempdir().unwrap();
        let draft = TaskToStart {
            project: "shop".to_owned(),
            issue: Some(IssueView {
                number: 52,
                title: "Login has no rate limit".to_owned(),
            }),
            ..TaskToStart::default()
        };
        let sent: Sent = serde_json::from_value(serde_json::json!({
            "project": { "machine": "studio", "project": "shop" },
            "prompt": "Resolve issue #52.", "last": 7,
        }))
        .unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        kept.set_new_task(draft.clone());
        kept.set_sent_task(Some(sent.clone()));

        let mut kept = Kept::read(dir.path().to_owned());
        assert_eq!(kept.new_task(), Some(&draft));
        assert_eq!(kept.sent_task(), Some(&sent));

        let later = TaskToStart {
            text: "Only for the API".to_owned(),
            ..draft.clone()
        };
        kept.set_new_task(later.clone());
        kept.made_task(&draft);
        assert_eq!(kept.new_task(), Some(&later));
        kept.made_task(&later);
        assert_eq!(kept.new_task(), None);
    }

    #[test]
    fn a_late_answer_takes_no_text_that_it_did_not_send() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        kept.set_text(reject(1), Some(1), "", none(), "Five");
        kept.set_text(reject(2), Some(1), "", none(), "Five");
        kept.set_text(reject(1), Some(1), "", none(), "Five, and faster");
        kept.sent_text(&reject(1), "Five");
        assert_eq!(kept.text(&reject(1), "", &none()), "Five, and faster");

        kept.sent_text(&reject(1), "Five, and faster");
        let kept = Kept::read(dir.path().to_owned());
        assert_eq!(kept.text(&reject(1), "", &none()), "");
        assert_eq!(kept.text(&reject(2), "", &none()), "Five");
    }

    #[test]
    fn a_text_is_on_its_way_until_it_has_arrived_also_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (About::Talk { task: key(1) }, About::Talk { task: key(2) });
        let mut kept = Kept::read(dir.path().to_owned());
        for text in ["yes", "go on", "yes"] {
            kept.is_on_its_way(first.clone(), text);
        }
        kept.is_on_its_way(second.clone(), "yes");
        kept.has_arrived(&first, "yes");

        let mut kept = Kept::read(dir.path().to_owned());
        assert_eq!(kept.on_their_way(&first), ["go on", "yes"]);
        assert_eq!(kept.on_their_way(&second), ["yes"]);
        for _ in 0..=MOST_DRAFTS {
            kept.is_on_its_way(first.clone(), "no");
        }
        assert_eq!(kept.on_their_way(&second).len(), 0);
        assert_eq!(kept.on_their_way(&first).len(), MOST_DRAFTS);
    }

    #[test]
    fn what_is_typed_for_a_terminal_is_kept_while_the_app_runs_and_never_on_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        let (terminal, talk) = (
            About::Terminal {
                of: key(1).terminal().of,
            },
            About::Talk { task: key(1) },
        );
        let mut kept = Kept::read(dir.path().to_owned());
        for about in [&talk, &terminal] {
            let text = if *about == talk { "go on" } else { "hunter2" };
            kept.set_text(about.clone(), None, "", none(), text);
            kept.is_on_its_way(about.clone(), text);
        }
        let files = { fs::read_dir(dir.path()).unwrap() }
            .map(|file| fs::read_to_string(file.unwrap().path()).unwrap())
            .collect::<String>();
        assert!(
            files.contains("go on") && !files.contains("hunter2"),
            "{files}"
        );
        assert_eq!(kept.text(&terminal, "", &none()), "hunter2");
        assert_eq!(kept.on_their_way(&terminal), ["hunter2"]);

        // With that of the terminal in between, the others are still written.
        let kept = Kept::read(dir.path().to_owned());
        assert_eq!(kept.text(&terminal, "", &none()), "");
        assert_eq!(kept.on_their_way(&terminal).len(), 0);
        assert_eq!(kept.text(&talk, "", &none()), "go on");
        assert_eq!(kept.on_their_way(&talk), ["go on"]);
    }

    #[test]
    fn a_text_about_an_earlier_run_is_known_until_it_is_written_anew() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        kept.set_text(reject(1), Some(2), "", none(), "Line 12");
        assert!(!kept.is_of_earlier_run(&reject(1), 2));
        assert!(kept.is_of_earlier_run(&reject(1), 3));

        kept.set_text(reject(1), Some(3), "", none(), "Line 12 and 13");
        let mut kept = Kept::read(dir.path().to_owned());
        assert!(kept.is_of_earlier_run(&reject(1), 3));

        kept.set_text(reject(1), Some(3), "", none(), "");
        kept.set_text(reject(1), Some(3), "", none(), "Line 20");
        assert!(!kept.is_of_earlier_run(&reject(1), 3));
    }

    #[test]
    fn a_late_answer_takes_no_notes_that_it_did_not_send() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        kept.set_notes(&key(1), 2, note("of the next run")).unwrap();
        kept.sent(&key(1), 1, &note("five"));
        assert_eq!(kept.notes(&key(1), 2), note("of the next run"));

        kept.sent(&key(1), 2, &note("before it was changed"));
        assert_eq!(kept.notes(&key(1), 2), note("of the next run"));
        kept.sent(&key(1), 2, &note("of the next run"));
        assert!(kept.notes(&key(1), 2).is_empty());
    }
}
