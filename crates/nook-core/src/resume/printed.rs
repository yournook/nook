//! Finding the conversation of an agent that chooses the ID itself, in what it prints.
//!
//! An agent tells its ID through its hook. Where that does not run, for example because the user
//! has not trusted it, the first line of the output can have the ID too, and the file with the
//! conversation is found by it. Nook looks while the agent runs, so that the ID is known also if
//! the daemon is killed then.

use std::io::{self, BufRead as _, BufReader, ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::time::Duration;

use nook_agent::Printed;
use tokio::task::spawn_blocking;
use tokio::time::sleep;

use super::record;
use crate::event::SessionReported;
use crate::operation::Asking;
use crate::task_log;

/// The longest first line that can have an ID. The next ones can have whole files.
const LINE_LIMIT: u64 = 1 << 14;

/// How long Nook waits before it looks again: at first, and at most. The wait doubles until there
/// is news.
const PAUSES: (Duration, Duration) = (Duration::from_millis(100), Duration::from_secs(5));

/// What is known of the conversation so far.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    /// The first line is not there yet.
    Nothing,
    /// The agent has this conversation, but no file for it yet.
    Session(String),
    /// There is nothing else to find.
    All(Option<SessionReported>),
}

impl Found {
    /// What an agent whose output is at `output` shows now, after this. This blocks.
    fn look(self, printed: &Printed, output: &Path) -> Self {
        let session = match self {
            Self::Nothing => match first_line(output) {
                Ok(Line::Incomplete) => return Self::Nothing,
                Ok(Line::NoFile) => return Self::All(None),
                Ok(Line::Complete(line)) => match (printed.session)(&line) {
                    Some(session) => session,
                    None => return Self::All(None),
                },
                // Such as too many open files, which says nothing about the output.
                Err(error) => {
                    tracing::warn!(path = %output.display(), %error, "could not look for an ID");
                    return Self::Nothing;
                }
            },
            Self::Session(session) => session,
            Self::All(_) => return self,
        };
        match (printed.record)(&printed.records, &session) {
            None => Self::Session(session),
            transcript => Self::All(Some(SessionReported {
                session,
                transcript,
            })),
        }
    }

    /// What there is to record.
    fn to_report(&self) -> Option<SessionReported> {
        match self {
            Self::Nothing => None,
            Self::Session(session) => Some(SessionReported {
                session: session.clone(),
                transcript: None,
            }),
            Self::All(found) => found.clone(),
        }
    }

    /// What is known after this was found, and `before` earlier. `record` returns whether it
    /// recorded the news. If not, they are news again the next time.
    fn recorded(self, before: Self, record: impl FnOnce(SessionReported) -> bool) -> Self {
        if self == before {
            return before;
        }
        if self.to_report().is_none_or(record) {
            self
        } else {
            before
        }
    }
}

/// How long to wait after a `pause`, if `now` is known, and `before` was known earlier. The file
/// comes soon after the ID, and without it the ID is of no use.
fn next_pause(pause: Duration, before: &Found, now: &Found) -> Duration {
    let (first, longest) = PAUSES;
    if before == now {
        longest.min(pause.saturating_mul(2))
    } else {
        first
    }
}

/// The first line of an output.
enum Line {
    /// It is not there yet, or not all of it.
    Incomplete,
    /// It is there. One that is too long is cut.
    Complete(Vec<u8>),
    /// The output is no file, and never will be.
    NoFile,
}

/// The first line of the file at `path`.
fn first_line(path: &Path) -> io::Result<Line> {
    let file = match record::open(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Line::Incomplete),
        opened => opened?,
    };
    let Some(file) = file else {
        return Ok(Line::NoFile);
    };
    let mut line = Vec::new();
    BufReader::new(file.take(LINE_LIMIT)).read_until(b'\n', &mut line)?;
    let is_complete = line.ends_with(b"\n") || line.len() as u64 == LINE_LIMIT;
    Ok(if is_complete {
        Line::Complete(line)
    } else {
        Line::Incomplete
    })
}

/// Looks for the conversation of one run.
struct Search<'a> {
    printed: Printed,
    asking: &'a Asking<'a>,
    output: PathBuf,
    found: Found,
}

impl Search<'_> {
    /// Looks once, and records what is new.
    async fn look(&mut self) {
        let (printed, output) = (self.printed.clone(), self.output.clone());
        let before = self.found.clone();
        let looked = spawn_blocking(move || before.look(&printed, &output));
        let found = looked.await.expect("looking for an ID does not panic");
        let before = self.found.clone();
        self.found = found.recorded(before, |news| self.asking.finds(news));
    }

    /// Looks again and again until there is nothing else to find.
    async fn look_until_all(&mut self) {
        let (mut pause, _) = PAUSES;
        loop {
            if self.asking.is_heard() {
                return;
            }
            sleep(pause).await;
            let before = self.found.clone();
            self.look().await;
            pause = next_pause(pause, &before, &self.found);
            if let Found::All(_) = self.found {
                return;
            }
        }
    }
}

/// Lets the agent `work`, which can talk through `asking`, and records meanwhile which
/// conversation it has, if it prints that. `logs` is the directory of its run.
pub(crate) async fn follow<T>(
    asking: Option<&Asking<'_>>,
    logs: &Path,
    work: impl Future<Output = T>,
) -> T {
    let Some((asking, printed)) = asking.and_then(|it| Some((it, it.printed.clone()?))) else {
        return work.await;
    };
    let mut search = Search {
        printed,
        asking,
        output: task_log::agent_stdout(logs),
        found: Found::Nothing,
    };
    let mut work = pin!(work);
    let ended = tokio::select! {
        biased;
        ended = &mut work => Some(ended),
        () = search.look_until_all() => None,
    };
    let Some(ended) = ended else {
        return work.await;
    };
    // It can have ended before the first look.
    search.look().await;
    ended
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use nook_agent::Printed;
    use nook_test_support::TempHome;

    use super::{Found, LINE_LIMIT, next_pause};
    use crate::event::SessionReported;

    fn printed(records: &Path) -> Printed {
        Printed {
            session: |line| {
                let line = std::str::from_utf8(line).ok()?.trim_end();
                Some(line.strip_prefix("id: ")?.to_owned())
            },
            record: |records, session| Some(records.join(session)).filter(|path| path.exists()),
            records: records.to_owned(),
        }
    }

    /// What Nook finds with `output` as the output, after it found `before`.
    fn look(home: &TempHome, before: Found, output: &str) -> Found {
        let file = home.path().join("output");
        fs::write(&file, output).unwrap();
        before.look(&printed(home.path()), &file)
    }

    #[test]
    fn the_id_counts_once_its_line_is_complete_and_the_file_once_it_is_there() {
        let home = TempHome::new();
        let missing = home.path().join("missing");
        let nothing = Found::Nothing.look(&printed(home.path()), &missing);
        assert_eq!(nothing, Found::Nothing);
        for output in ["", "id: a"] {
            assert_eq!(look(&home, Found::Nothing, output), Found::Nothing);
        }
        let session = look(&home, Found::Nothing, "id: a\nid: b\n");
        assert_eq!(session, Found::Session("a".to_owned()));
        let reported = |transcript: Option<PathBuf>| SessionReported {
            session: "a".to_owned(),
            transcript,
        };
        assert_eq!(session.to_report(), Some(reported(None)));
        assert_eq!(look(&home, session.clone(), ""), session);

        let record = home.path().join("a");
        fs::write(&record, "").unwrap();
        let all = look(&home, session, "");
        assert_eq!(all, Found::All(Some(reported(Some(record)))));
        assert_eq!(look(&home, all.clone(), "id: b\n"), all);
    }

    #[test]
    fn only_the_first_line_counts_and_only_the_start_of_a_long_one() {
        let home = TempHome::new();
        let none = |output: &str| {
            let found = look(&home, Found::Nothing, output);
            assert_eq!(found, Found::All(None));
            assert_eq!(found.to_report(), None);
        };
        none("hello\nid: a\n");
        let limit = usize::try_from(LINE_LIMIT).unwrap();
        none(&"x".repeat(limit));
        assert_eq!(
            look(&home, Found::Nothing, &"x".repeat(limit - 1)),
            Found::Nothing
        );
    }

    #[test]
    fn news_that_could_not_be_recorded_are_news_again() {
        let session = Found::Session("a".to_owned());
        let nothing = || Found::Nothing;
        assert_eq!(session.clone().recorded(nothing(), |_| false), nothing());
        assert_eq!(session.clone().recorded(nothing(), |_| true), session);
        let never = |_| panic!("there is nothing new to record");
        assert_eq!(session.clone().recorded(session.clone(), never), session);
        assert_eq!(
            Found::All(None).recorded(nothing(), never),
            Found::All(None)
        );
    }

    #[test]
    fn the_wait_gets_longer_until_there_is_news() {
        let (nothing, session) = (Found::Nothing, Found::Session("a".to_owned()));
        let millis = Duration::from_millis;
        for (pause, now, expected) in [
            (100, &nothing, 200),
            (4000, &nothing, 5000),
            (5000, &nothing, 5000),
            (4000, &session, 100),
        ] {
            assert_eq!(next_pause(millis(pause), &nothing, now), millis(expected));
        }
    }

    #[test]
    fn an_output_that_cannot_be_read_now_is_looked_at_again_unless_it_is_no_file() {
        let home = TempHome::new();
        let file = home.path().join("output");
        symlink(&file, &file).unwrap();
        for (path, expected) in [
            (file.as_path(), Found::Nothing),
            (home.path(), Found::All(None)),
        ] {
            let found = Found::Nothing.look(&printed(home.path()), path);
            assert_eq!(found, expected);
        }
    }
}
