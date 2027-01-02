//! The signals of a task, and which of them the user has seen.

use nook_protocol::event::{Risk, Signal, Subject, Verdict};
use nook_protocol::line_note::Side;
use nook_protocol::note::NOTE_LEFT;
use nook_protocol::reason::ReasonId;
use nook_protocol::reason::thing::things_to_approve;
use nook_protocol::status::TaskDetails;
use nook_words::{said_by_daemon, say, within};

use super::changes::patch_of;
use super::gates::log_of;
use super::heading;
use super::item::{Item, ItemId, Said, Show, Tone};
use super::notes::{above_note, beside_note};
use super::text::TextState;
use super::{Details, Section, of_run, section};
use crate::seen::Looked;
use crate::text::sentence;

fn about_of(signal: &Signal) -> Option<String> {
    let subject = signal.subject.as_ref()?;
    Some(match subject {
        // The detail names the run.
        Subject::Agent { .. } => return None,
        Subject::Check { name } => name.clone(),
        Subject::File { .. } | Subject::Ref { .. } => subject.to_string(),
        Subject::MovedTests { .. } | Subject::Refs { .. } => signal.detail.clone(),
        Subject::Note { .. } => {
            let line = signal.detail.strip_prefix(NOTE_LEFT);
            line.unwrap_or(&signal.detail).to_owned()
        }
    })
}

/// Whether [`about_of`] says it in a sentence, and not with a path or a name.
pub(super) fn is_about_a_sentence(signal: &Signal) -> bool {
    matches!(
        signal.subject,
        Some(Subject::Note { .. } | Subject::MovedTests { .. } | Subject::Refs { .. })
    )
}

/// One for each thing that an approval accepts.
pub(crate) fn to_approve(details: &TaskDetails) -> Vec<Item> {
    let things = things_to_approve(&details.signals).into_iter();
    let items = things.filter_map(|signals| {
        let items = signals.into_iter().map(|found| signal(details, found));
        items.reduce(|mut all, item| {
            all.join(item);
            all
        })
    });
    items.collect()
}

fn kind_of(signal: &Signal) -> String {
    signal.kind.words().to_owned()
}

impl Details {
    /// Those of what is shown, with the run that they are of.
    pub(crate) fn shown_reasons(&self) -> Option<(u32, Vec<&ReasonId>)> {
        let is_shown = matches!(self.text(), Some(TextState::Ready(_)));
        let results = self.reading.results.as_ref().filter(|_| is_shown)?;
        let whys = self.current()?.whys.iter();
        Some((results.details.runs, whys.map(|why| &why.id).collect()))
    }

    /// How many things there are to look at, and how many the user has not seen.
    pub(crate) fn signals(&self, looked: &Looked) -> (usize, usize) {
        let seen = self.seen(looked);
        (seen.len(), seen.iter().filter(|seen| !**seen).count())
    }

    pub(crate) fn to_approve(&self) -> usize {
        let results = self.reading.results.as_ref();
        results.map_or(0, |results| {
            things_to_approve(&results.details.signals).len()
        })
    }

    /// `None` if it does not count anymore.
    pub(super) fn verdict(&self) -> Option<&Verdict> {
        let results = self.reading.results.as_ref()?;
        let decision = results.details.decision.as_ref()?;
        Some(&decision.verdict)
    }

    /// `approved by you`, with the reason if one was given.
    pub(super) fn approval(&self) -> String {
        match self.verdict() {
            Some(Verdict::Approved {
                reason: Some(reason),
            }) => say!("Approved by you: {reason}", reason),
            _ => say!("Approved by you").to_owned(),
        }
    }
}

/// Shows what the signal is about: the file in the diff, the log of the check, or the whole note.
pub(super) fn signal(details: &TaskDetails, signal: &Signal) -> Item {
    let left = |run: u32| {
        let mut runs = details.agent_runs.iter();
        let report = runs.find(|report| report.run == run)?;
        Some((report.note.as_ref()?, report.issue.as_ref()))
    };
    if let Some(Subject::Note { run }) = signal.subject
        && let Some((note, issue)) = left(run)
    {
        return Item {
            title: of_run(details, say!("Note of the agent"), run),
            about: about_of(signal),
            note: Some(above_note(note, issue)),
            right: beside_note(issue, ""),
            whys: vec![Said {
                id: ReasonId::of_signal(signal),
                title: kind_of(signal),
                says: about_of(signal).unwrap_or_default(),
                line: None,
            }],
            ..Item::new(
                ItemId::Signal(signal.clone()),
                kind_of(signal),
                Show::Text(note.text.clone()),
            )
        };
    }
    let detail = said_by_daemon(&signal.detail).into_owned();
    let changed = |path: &str| {
        let mut files = details.diff.iter().flat_map(|diff| &diff.files);
        files.any(|file| file.path == path)
    };
    let checked = |name: &str| {
        let mut checks = details.checks.iter();
        checks.rfind(|check| check.run == details.checked_run() && check.result.name == name)
    };
    let (title, show) = match &signal.subject {
        Some(Subject::File { path, .. }) if changed(path) => {
            (path.clone(), patch_of(details, path))
        }
        Some(Subject::Check { name }) if checked(name).is_some() => (
            say!("Log of {name}", name),
            checked(name).map_or(Show::Text(String::new()), |check| {
                log_of(details, &check.step)
            }),
        ),
        Some(Subject::Ref { name, old, new }) => {
            let held = |value: &Option<String>| {
                value
                    .clone()
                    .unwrap_or_else(|| say!("nothing", as "instead of a commit").to_owned())
            };
            let text = format!(
                "{name}\n\n{}\n{}\n",
                say!("Before  {commit}", commit = held(old)),
                say!("After   {commit}", commit = held(new)),
            );
            (name.clone(), Show::Text(text))
        }
        Some(Subject::Refs { refs }) => {
            let lines: Vec<_> = refs.iter().map(ToString::to_string).collect();
            let title = say!("Changed branches and tags").to_owned();
            (title, Show::Text(lines.join("\n\n")))
        }
        Some(Subject::MovedTests { tests }) => {
            let why = say!("nook cannot tell whether the files that they are in now are compiled.");
            let tests = tests.iter().map(ToString::to_string);
            let lines: Vec<_> = [why.to_owned()].into_iter().chain(tests).collect();
            (
                say!("Moved tests").to_owned(),
                Show::Text(lines.join("\n\n")),
            )
        }
        Some(
            Subject::File { .. }
            | Subject::Check { .. }
            | Subject::Note { .. }
            | Subject::Agent { .. },
        )
        | None => (kind_of(signal), Show::Text(sentence(&detail))),
    };
    let about = about_of(signal);
    // The next line has what a note says, how many tests moved or refs changed, and what did in
    // another repository.
    let is_below = matches!(
        signal.subject,
        Some(Subject::Note { .. } | Subject::MovedTests { .. } | Subject::Refs { .. })
    );
    let special = signal.special().unwrap_or_default();
    let line = match &signal.subject {
        Some(Subject::File { line, .. }) => line.map(|line| (Side::New, line)),
        _ => None,
    };
    Item {
        beside: if is_below {
            String::new()
        } else {
            special.clone()
        },
        note: (show != Show::Text(sentence(&detail))).then(|| match special.as_str() {
            "" => kind_of(signal),
            special => format!("{}: {special}", kind_of(signal)),
        }),
        whys: vec![Said {
            id: ReasonId::of_signal(signal),
            title: kind_of(signal),
            says: special,
            line,
        }],
        title,
        about,
        ..Item::new(ItemId::Signal(signal.clone()), kind_of(signal), show)
    }
}

pub(super) fn risk(risk: &Risk) -> Section {
    let rules = risk.rules.iter().enumerate().map(|(at, rule)| {
        let level = rule.level.words();
        let (files, reason) = (rule.files.join("\n"), said_by_daemon(&rule.reason));
        let text = format!(
            "{}\n\n{}\n\n{files}\n",
            say!("{level} risk: {reason}", level, reason),
            say!("These files changed:"),
        );
        Item {
            title: say!("{level} risk", level),
            right: level.to_owned(),
            ..Item::new(ItemId::RiskRule(at), reason, Show::Text(text))
        }
    });
    let level = within(risk.level.words());
    let level = if risk.rules.is_empty() {
        say!("{level}, no rule matches", level)
    } else {
        level
    };
    let title = heading(say!("Risk"), Some(level));
    section(&title, Tone::Busy, rules.collect())
}

#[cfg(test)]
mod tests;
