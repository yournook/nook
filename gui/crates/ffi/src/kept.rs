//! What only this device knows of a computer: the texts that a person began and did not send yet.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use nook_app_model::TaskKey;
use nook_app_model::new_task::Sent;
use nook_app_model::nook_protocol::lead::LeadOf;
use nook_app_model::notes::Side;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::new_task::TaskToStart;

/// The oldest ones are forgotten.
const MOST_TEXTS: usize = 100;

pub(crate) struct Kept {
    dir: PathBuf,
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
}

/// It is kept with each letter, because a sheet can close at any time: by a tap, with another
/// size of the window, or with the app.
#[derive(Serialize, Deserialize)]
struct Written {
    about: About,
    /// The run of the task that the text is about, if it can also be sent in a later one.
    #[serde(default)]
    run: Option<u32>,
    text: String,
}

impl Kept {
    pub(crate) fn read(dir: PathBuf) -> Self {
        Self {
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

    /// What is in the field, which would begin with `begins` if nothing had been written.
    pub(crate) fn text(&self, about: &About, begins: &str) -> String {
        let kept = self.texts.iter().find(|it| it.about == *about);
        kept.map_or(begins, |it| &it.text).to_owned()
    }

    /// Whether what [`Kept::text`] gives was written about a run before this one.
    pub(crate) fn is_of_earlier_run(&self, about: &About, run: u32) -> bool {
        let mut texts = self.texts.iter();
        let kept = texts.find(|it| it.about == *about);
        kept.and_then(|it| it.run).is_some_and(|was| was < run)
    }

    /// Nothing is kept if the person has written nothing. That it cannot be written is not said
    /// with each letter: the text is still on the screen.
    pub(crate) fn set_text(&mut self, about: About, run: Option<u32>, begins: &str, text: &str) {
        let before = self.texts.iter().position(|it| it.about == about);
        let before = before.map(|at| self.texts.remove(at));
        if text != begins {
            self.texts.push(Written {
                about,
                // What goes on with an older text is still about the older run.
                run: before.map_or(run, |it| it.run),
                text: text.to_owned(),
            });
        }
        let too_many = self.texts.len().saturating_sub(MOST_TEXTS);
        self.texts.drain(..too_many);
        let _ = self.write("texts", &self.texts);
    }

    /// What the person has written since then stays.
    pub(crate) fn sent_text(&mut self, about: &About, sent: &str) {
        self.texts
            .retain(|it| it.about != *about || it.text != sent);
        let _ = self.write("texts", &self.texts);
    }

    /// The oldest first.
    pub(crate) fn on_their_way(&self, about: &About) -> Vec<String> {
        let mine = self.on_their_way.iter().filter(|it| it.about == *about);
        mine.map(|it| it.text.clone()).collect()
    }

    pub(crate) fn is_on_its_way(&mut self, about: About, text: &str) {
        let text = text.to_owned();
        self.on_their_way.push(OnItsWay { about, text });
        let too_many = self.on_their_way.len().saturating_sub(MOST_TEXTS);
        self.on_their_way.drain(..too_many);
        let _ = self.write("on-their-way", &self.on_their_way);
    }

    pub(crate) fn has_arrived(&mut self, about: &About, text: &str) {
        let mut all = self.on_their_way.iter();
        let at = all.position(|it| it.about == *about && it.text == text);
        if let Some(at) = at {
            self.on_their_way.remove(at);
            let _ = self.write("on-their-way", &self.on_their_way);
        }
    }

    fn write(&self, name: &str, what: &impl Serialize) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let new = self.dir.join(format!("{name}.new"));
        fs::File::create(&new)?.write_all(&serde_json::to_vec(what)?)?;
        fs::rename(new, self.dir.join(format!("{name}.json")))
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
        kept.set_text(reject(1), Some(1), "", "五回に");

        let mut kept = Kept::read(dir.path().to_owned());
        assert_eq!(kept.text(&reject(1), ""), "五回に");
        assert_eq!(kept.text(&reject(2), ""), "");

        kept.set_text(reject(1), Some(1), "", "");
        assert_eq!(kept.text(&reject(1), ""), "");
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
        kept.set_text(reject(1), Some(1), "", "Five");
        kept.set_text(reject(2), Some(1), "", "Five");
        kept.set_text(reject(1), Some(1), "", "Five, and faster");
        kept.sent_text(&reject(1), "Five");
        assert_eq!(kept.text(&reject(1), ""), "Five, and faster");

        kept.sent_text(&reject(1), "Five, and faster");
        let kept = Kept::read(dir.path().to_owned());
        assert_eq!(kept.text(&reject(1), ""), "");
        assert_eq!(kept.text(&reject(2), ""), "Five");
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
        for _ in 0..=MOST_TEXTS {
            kept.is_on_its_way(first.clone(), "no");
        }
        assert_eq!(kept.on_their_way(&second).len(), 0);
        assert_eq!(kept.on_their_way(&first).len(), MOST_TEXTS);
    }

    #[test]
    fn a_text_about_an_earlier_run_is_known_until_it_is_written_anew() {
        let dir = tempfile::tempdir().unwrap();
        let mut kept = Kept::read(dir.path().to_owned());
        kept.set_text(reject(1), Some(2), "", "Line 12");
        assert!(!kept.is_of_earlier_run(&reject(1), 2));
        assert!(kept.is_of_earlier_run(&reject(1), 3));

        kept.set_text(reject(1), Some(3), "", "Line 12 and 13");
        let mut kept = Kept::read(dir.path().to_owned());
        assert!(kept.is_of_earlier_run(&reject(1), 3));

        kept.set_text(reject(1), Some(3), "", "");
        kept.set_text(reject(1), Some(3), "", "Line 20");
        assert!(!kept.is_of_earlier_run(&reject(1), 3));
    }
}
