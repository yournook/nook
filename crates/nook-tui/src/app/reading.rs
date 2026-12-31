//! What is read for the details and the cards, and what of it is still true.

use std::time::Duration;

use nook_protocol::task::TaskId;

use super::{App, Layout, STANDS_STILL};
use crate::form::Form;
use crate::reader::{Read, Reading, Results, Wanted};

impl App {
    /// Takes in what the reader has read. What it read for another project than the
    /// shown one, or than that of the open details, is not wanted anymore.
    pub(crate) fn read(&mut self, read: Read) {
        let shown = &self.spaces.shown().project;
        if let Read::Results {
            project,
            task,
            revision,
            results,
        } = &read
            && project == shown
            && let Some((_, glance)) = &mut self.glance
            && glance.task == *task
        {
            glance.take(*revision, results.clone());
        }
        if let Some(details) = &mut self.details {
            match read {
                Read::Results {
                    project,
                    task,
                    revision,
                    results,
                } if project == details.project && task == details.task => {
                    details.take_results(revision, results);
                }
                Read::Counted(new)
                    if new.project == details.project && new.task == details.task =>
                {
                    details.take_count(new.run, new.count);
                }
                Read::Results { .. } | Read::Counted(_) => {}
                Read::Text { reading, text } => details.take_text(reading, text),
                Read::History { reading, history } => details.take_history(reading, history),
            }
        }
        self.offer_more_time();
        self.settle_details();
    }

    /// What the reader has to read: for the open details, or else for a dialog or
    /// the keys on the board. The list has more rows to go through, so it waits until the choice
    /// stands still.
    pub(crate) fn wanted(&self) -> Option<Wanted> {
        if let Some(details) = &self.details {
            let mut wanted = details.wanted();
            if self.talk.is_some() {
                // The text is not shown.
                (wanted.source, wanted.grows, wanted.counts) = (None, false, None);
            }
            return Some(wanted);
        }
        self.glanced()
            .filter(|_| {
                let is_shown = self.layout == Layout::Columns || self.form.is_some();
                is_shown || self.list_reads_in() == Some(Duration::ZERO)
            })
            .map(|glance| Wanted {
                project: self.spaces.shown().project.clone(),
                task: glance.task,
                revision: glance.revision,
                reading: 0,
                source: None,
                grows: false,
                counts: None,
            })
    }

    /// What is read at a glance, if it is of the project that what the user does is for: a
    /// task of another one can have the same number.
    pub(crate) fn glanced(&self) -> Option<&Reading> {
        let (of, glance) = self.glance.as_ref()?;
        (*of == self.spaces.shown().number).then_some(glance)
    }

    /// How long it is until the list has the chosen task read, if that needs the user.
    pub(crate) fn list_reads_in(&self) -> Option<Duration> {
        let since = self.glance_since.filter(|_| self.layout == Layout::List)?;
        let overview = self.spaces.shown().live.task(self.glanced()?.task)?;
        // A clock that was set back does not make it wait longer.
        let stood = self.clock.duration_since(since).unwrap_or(STANDS_STILL);
        (!overview.causes().is_empty()).then(|| STANDS_STILL.saturating_sub(stood))
    }

    /// Notes when the chosen task was drawn first.
    pub(crate) fn note_the_choice(&mut self) {
        self.glance_since.get_or_insert(self.clock);
    }

    /// The results of the selected task, once they were read.
    pub(crate) fn glance(&self) -> Option<&Results> {
        self.glanced()
            .filter(|glance| self.spaces.shown().selected == Some(glance.task))
            .and_then(|glance| glance.results.as_ref())
    }

    /// What is read of `task`, for the open details or at a glance.
    pub(crate) fn reading_of(&self, task: TaskId) -> Option<&Reading> {
        let details = self.details.as_ref().map(|details| &details.reading);
        let mut all = details.into_iter().chain(self.glanced());
        all.find(|reading| reading.task == task)
    }

    /// Makes the glance that of the task that a dialog is about, or else that of
    /// the selected one.
    pub(super) fn look_at_selected(&mut self) {
        let selected = self.spaces.shown().selected;
        let about = self.form.as_ref().and_then(Form::task).or(selected);
        if self.glanced().map(|glance| glance.task) != about {
            let revision = self.next_number();
            let space = self.spaces.shown().number;
            self.glance = about.map(|task| (space, Reading::new(task, revision)));
            self.glance_since = None;
        }
    }

    /// Has what is known about `task` read again, because nothing tells it when somebody changes
    /// files.
    pub(crate) fn read_again(&mut self, task: TaskId) {
        let number = self.next_number();
        let details = self.details.as_mut().map(|details| &mut details.reading);
        let glance = self.glance.as_mut().map(|(_, glance)| glance);
        for reading in details.into_iter().chain(glance) {
            if reading.task == task {
                reading.read_again(number);
            }
        }
    }
}
