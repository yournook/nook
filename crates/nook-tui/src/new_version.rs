//! The line about a newer version of nook, the dialog that updates, and what the program in the new
//! version has to know to go on where this one ends. What is not about the terminal is in
//! [`nook_client::update`].

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::{Duration, SystemTime};

use nook_client::Address;
use nook_client::update::{
    Choice, Dialog, LOOK_EVERY, Next, NoteLine, Part, Program, Progress, Stage, Version, Watch,
    Work, Worker, note_lines,
};
use nook_protocol::paths::NookDir;
use nook_protocol::protocol::GroupId;
use nook_protocol::task::TaskId;
use nook_words::say;

use crate::Message;
use crate::app::{App, Bottom};
use crate::doc::{Breaks, Doc, Kind, LineKind, Pager};
use crate::input::{WHEEL_ROWS, letter_hint};
use crate::last::Last;
use crate::machine::MachineId;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The screen does not start again under the fingers of somebody who types.
const REST: Duration = Duration::from_secs(1);

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct NewVersion {
    pub(crate) dialog: Dialog,
    pub(crate) pager: Pager,
    pub(crate) to_worker: Vec<Work>,
    /// The program is to be started again once the terminal is given back.
    pub(crate) starts_again: bool,
    pub(crate) last_input: Option<SystemTime>,
    /// The task whose details were open in the version before, until the daemon has told of it.
    pub(crate) reopens: Option<(u64, TaskId)>,
}

impl NewVersion {
    pub(crate) fn new(can_be_replaced: bool) -> Self {
        Self {
            dialog: Dialog::new(Version::own(), can_be_replaced),
            pager: Pager::new(Doc::written(&[]), false),
            to_worker: Vec::new(),
            starts_again: false,
            last_input: None,
            reopens: None,
        }
    }

    fn write(&mut self) {
        let mut lines = Vec::new();
        let mut of_release = Vec::new();
        for sentence in self.dialog.sentences() {
            if !lines.is_empty() {
                lines.push((LineKind::Plain, String::new()));
            }
            lines.push((LineKind::Plain, sentence));
        }
        match self.dialog.stage() {
            Stage::Updating(now) => {
                lines.push((LineKind::Plain, String::new()));
                lines.extend(Part::ALL.map(|part| match part.progress(*now) {
                    Progress::Done => (LineKind::Added, format!("✓ {}", part.text())),
                    Progress::Runs => (LineKind::Plain, format!("▸ {}", part.text())),
                    Progress::Comes => (LineKind::Quiet, format!("  {}", part.text())),
                }));
            }
            Stage::Offer(newer) => {
                lines.push((LineKind::Plain, String::new()));
                let version = newer.version;
                if let Some(notes) = &newer.notes {
                    lines.push((
                        LineKind::Quiet,
                        say!("What is new in nook {version}:", version),
                    ));
                    lines.push((LineKind::Plain, String::new()));
                    of_release = note_lines(notes);
                } else {
                    let says = say!("The page of nook {version} says what is new.", version);
                    lines.push((LineKind::Quiet, says));
                }
            }
            _ => {}
        }
        let mut doc = Doc::new(Kind::Styled).broken(Breaks::BetweenWords);
        for (kind, text) in lines {
            doc.add(kind, &text);
        }
        for line in of_release {
            match line {
                NoteLine::Heading(text) => doc.add(LineKind::Heading, &text),
                NoteLine::Point(text) => doc.add_hanging(LineKind::Plain, 2, &format!("• {text}")),
                NoteLine::Plain(text) => doc.add(LineKind::Plain, &text),
            }
        }
        self.pager.replace(doc);
    }
}

pub(crate) fn key_of(choice: Choice) -> (KeyCode, &'static str) {
    match choice {
        Choice::Update | Choice::StartAgain | Choice::TryAgain => (KeyCode::Enter, "enter"),
        Choice::Later => (KeyCode::Char('l'), "l"),
        Choice::Close => (KeyCode::Esc, "esc"),
    }
}

/// Tells what it finds every [`LOOK_EVERY`], so that the dialog also knows how long it has waited.
pub(crate) fn watch(mut watch: Watch, sender: &Sender<Message>) {
    loop {
        if sender.send(Message::News(watch.look())).is_err() {
            return;
        }
        watch.ask_if_due();
        thread::sleep(LOOK_EVERY);
    }
}

pub(crate) fn serve(worker: &Worker, work: &Receiver<Work>, sender: &Sender<Message>) {
    for work in work {
        worker.perform(work, |told| {
            // The loop may be gone, and an update goes on.
            let _ = sender.send(Message::Told(told));
        });
    }
}

pub(crate) fn worker(nook: &NookDir, program: &Program, address: &Address) -> Worker {
    let host = match address {
        Address::Local(_) => None,
        Address::Ssh(host) => Some(host.to_string()),
    };
    Worker::new(nook.clone(), program.clone(), host)
}

/// The program that took the place of this one, and where it goes on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Again {
    pub program: PathBuf,
    /// For the option `--open-at`.
    pub open_at: String,
}

impl Again {
    /// `before` is the program that ends.
    pub(crate) fn new(before: Program, open_at: String) -> Self {
        Self {
            program: before.path,
            open_at,
        }
    }
}

/// What was on the screen. An older version has written it, so each word can be one that this one
/// does not know, and is left out then.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct OpenAt {
    last: Option<Last>,
    /// The chosen task, which is on the board.
    task: Option<TaskId>,
    /// The task whose details are open.
    details: Option<TaskId>,
}

impl OpenAt {
    pub(crate) fn read(text: &str) -> Self {
        let mut at = Self::default();
        let mut group: Option<GroupId> = None;
        for word in text.split(' ') {
            match word.split_once('=') {
                Some(("project", name)) => {
                    at.last = name.parse().ok().map(|project| Last {
                        project,
                        group: None,
                        folded: Vec::new(),
                    });
                }
                Some(("group", id)) => group = id.parse().ok(),
                Some(("task", id)) => at.task = id.parse().ok(),
                Some(("details", id)) => at.details = id.parse().ok(),
                _ => {}
            }
        }
        if let Some(last) = &mut at.last {
            last.group = group;
        }
        at
    }

    /// The board to begin with. The groups that are folded are in the file of `saved`.
    pub(crate) fn last(&self, saved: Option<&Last>) -> Option<Last> {
        let folded = saved.map_or_default(|saved| saved.folded.clone());
        Some(Last {
            folded,
            ..self.last.clone()?
        })
    }
}

impl App {
    /// At the place from which [`OpenAt::read`] begins again.
    fn open_at(&self) -> String {
        if self.spaces.is_empty() {
            return String::new();
        }
        let space = self.spaces.shown();
        let mut words = vec![format!("project={}", space.project.name)];
        words.extend({ self.spaces.shown_group() }.map(|group| format!("group={}", group.id.id)));
        let chosen = { self.spaces.selected() }.filter(|card| card.space == space.number);
        words.extend(chosen.map(|card| format!("task={}", card.task)));
        words.extend({ self.details.as_ref() }.map(|open| format!("details={}", open.task)));
        words.join(" ")
    }

    /// The tasks are not there yet.
    pub(crate) fn begin_at(&mut self, machine: MachineId, at: &OpenAt) {
        let shown = self.spaces.shown();
        let is_shown = { at.last.as_ref() }.is_some_and(|last| {
            shown.project.machine == machine && shown.project.name == last.project
        });
        if is_shown {
            let number = shown.number;
            self.spaces.shown_mut().follow = at.task.map(|task| (task, false));
            self.new_version.reopens = at.details.map(|task| (number, task));
        }
    }

    /// Once the tasks are there.
    pub(crate) fn reopen_details(&mut self) {
        let Some((space, task)) = self.new_version.reopens else {
            return;
        };
        let shown = self.spaces.shown();
        if shown.number == space && shown.live.tasks().next().is_none() {
            return;
        }
        self.new_version.reopens = None;
        let is_free = self.details.is_none() && self.talk.is_none() && self.console.is_none();
        if shown.number == space && shown.live.task(task).is_some() && is_free {
            self.open_details_of(task);
        }
    }

    pub(crate) fn open_new_version(&mut self) {
        let next = self.new_version.dialog.open();
        self.new_version.pager.go_to_start();
        self.do_next(next);
    }

    /// For each thing that another thread tells.
    pub(crate) fn update_told(&mut self, change: impl FnOnce(&mut Dialog)) {
        let before = self.new_version.dialog.stage().clone();
        change(&mut self.new_version.dialog);
        if *self.new_version.dialog.stage() != before {
            self.new_version.pager.go_to_start();
        }
        self.new_version.write();
    }

    /// The screen starts again only where nothing is lost that the person has typed.
    pub(crate) fn go_on_updating(&mut self) {
        let is_at_rest = self.is_at_rest();
        let next = self.new_version.dialog.go_on(is_at_rest);
        self.do_next(next);
    }

    fn is_at_rest(&self) -> bool {
        let typed = self.new_version.last_input;
        let has_paused = typed.is_none_or(|typed| {
            // If the clock was set back, a second more does no harm.
            let pause = self.clock.duration_since(typed);
            pause.is_ok_and(|pause| pause >= REST)
        });
        has_paused
            && !self.is_covered()
            && self.talk.is_none()
            && self.console.is_none()
            && self.sign_in.is_none()
            && self.selection.is_none()
            && !self.bottom.asks()
    }

    fn do_next(&mut self, next: Option<Next>) {
        match next {
            Some(Next::Work(work)) => self.new_version.to_worker.push(work),
            Some(Next::StartAgain) => {
                self.new_version.starts_again = true;
                self.leave = true;
            }
            None => {}
        }
        self.new_version.write();
    }

    /// Where the new program begins, if the screen ends for it.
    pub(crate) fn starts_again_at(&self) -> Option<String> {
        self.new_version.starts_again.then(|| self.open_at())
    }

    pub(crate) fn new_version_key(&mut self, key: KeyEvent) {
        if let KeyCode::Char(char) = key.code
            && !char.is_ascii()
        {
            self.bottom = Bottom::Wrong(letter_hint().to_owned());
            return;
        }
        let is_control = key.modifiers == KeyModifiers::CONTROL;
        if !is_control && !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return;
        }
        let pressed = match key.code {
            KeyCode::Char('q') => KeyCode::Esc,
            code => code,
        };
        let choices = self.new_version.dialog.choices();
        let choice = choices.into_iter().find(|&it| key_of(it).0 == pressed);
        match (choice, key.code) {
            (Some(choice), _) if !is_control => {
                let next = self.new_version.dialog.choose(choice);
                self.new_version.pager.go_to_start();
                self.do_next(next);
            }
            (_, KeyCode::Char('O')) => self.open_page_of_new_version(),
            _ => self.new_version.pager.key(key),
        }
    }

    pub(crate) fn scroll_new_version(&mut self, steps: isize) {
        self.new_version.pager.scroll(steps * WHEEL_ROWS);
    }

    pub(crate) fn open_page_of_new_version(&mut self) {
        if let Stage::Offer(newer) = self.new_version.dialog.stage() {
            let version = newer.version;
            self.open_if_on_github(&format!("nook {version}"), version.page());
        }
    }
}

#[cfg(test)]
mod tests;
