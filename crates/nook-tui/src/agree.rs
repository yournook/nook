//! The issues that wait for a person: the list of them, and the dialog in which the user
//! reads the text of one that somebody else wrote and agrees to it.
//!
//! What is agreed to is the issue that the dialog drew, and not the one that GitHub has by
//! then. So nobody can agree to a text that they did not have on the screen.

use nook_client::text::{everything, one_line};
use nook_protocol::issue::agreement::{Agreement, AgreementPlan};
use nook_protocol::issue::known::{IssueSync, LeftOut};
use nook_protocol::protocol::{Request, Response};

use crate::app::{App, Bottom};
use crate::asked::all_lines;
use crate::asker::{Ask, Got, Then};
use crate::doc::{Doc, LineKind, Pager};
use crate::input::{LETTER_HINT, WHEEL_ROWS};
use crate::machine::{Machine, ProjectKey};
use crate::space::Space;
use crate::text::sentence;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use similar::{ChangeTag, TextDiff};

/// What is said about the keys of the sync while Nook does not read the issues.
const IS_OFF: &str = "nook does not read the issues of this project. \
                      sync = true in [github.issues] turns it on.";

/// What an answer about the sync is for. `ask` is the number of the request.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum AboutSync {
    /// What came of reading the issues of the project.
    Read(ProjectKey),
    /// The text of an issue to agree to.
    Text { ask: u64 },
    /// Whether it is recorded that the user agrees to `issue`.
    Agreed {
        ask: u64,
        project: ProjectKey,
        issue: u64,
    },
}

/// Something that no task comes from before a person does something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Waiting {
    /// An issue whose text nobody has agreed to.
    Issue(LeftOut),
    /// Issues that would wait for each other.
    Circle(String),
}

/// What of `sync` waits for a person, with the issues that they can read first.
pub(crate) fn waiting(sync: &IssueSync) -> Vec<Waiting> {
    let issues = sync.left_out.iter().filter(|issue| issue.needs_agreement);
    let circles = sync.circles.iter().cloned().map(Waiting::Circle);
    issues.cloned().map(Waiting::Issue).chain(circles).collect()
}

/// The dialog, while it is open.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct AgreeDialog {
    /// The project that it was opened for.
    pub(crate) project: ProjectKey,
    /// The place of the chosen row in the list.
    pub(crate) at: usize,
    /// The first row of the list that is in view.
    pub(crate) first: usize,
    /// The issue that is open over the list.
    pub(crate) open: Option<Opened>,
}

impl AgreeDialog {
    fn new(project: ProjectKey) -> Self {
        Self {
            project,
            at: 0,
            first: 0,
            open: None,
        }
    }
}

/// An issue that the user reads.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Opened {
    /// The number of the last request for it, so that an answer to another one is not taken
    /// for its text.
    ask: u64,
    pub(crate) issue: u64,
    pub(crate) pager: Pager,
    pub(crate) state: State,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum State {
    /// GitHub was asked for it.
    Asked,
    /// It could not be read. The text says why.
    Refused,
    Read(Box<Shown>),
}

/// An issue whose text is in the dialog.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Shown {
    pub(crate) plan: AgreementPlan,
    /// Whether the end of the text was on the screen.
    pub(crate) is_read: bool,
    /// Whether the daemon was told that the user agrees, and has not answered yet.
    pub(crate) is_sending: bool,
    /// Why the daemon did not record it.
    pub(crate) error: Option<String>,
}

impl Shown {
    /// Whether the user can still agree to the text.
    pub(crate) fn needs_agreement(&self) -> bool {
        !self.plan.agreement.is_enough()
    }
}

/// The lines of `now` that `before` lacks, and the other way round.
fn changed_lines(before: &str, now: &str) -> Vec<(LineKind, String)> {
    // Without a line break at its end, the last line would be another one.
    let [before, now] = [before, now].map(|text| format!("{text}\n"));
    let diff = TextDiff::from_lines(&before, &now);
    let changes = diff.iter_all_changes().filter_map(|change| {
        let (kind, mark) = match change.tag() {
            ChangeTag::Equal => return None,
            ChangeTag::Delete => (LineKind::Removed, "-"),
            ChangeTag::Insert => (LineKind::Added, "+"),
        };
        let line = change.value().trim_end_matches('\n');
        Some((kind, format!("{mark} {line}")))
    });
    let changes: Vec<_> = changes.collect();
    if changes.is_empty() {
        let blanks = "Only blanks at its start or its end.".to_owned();
        return vec![(LineKind::Quiet, blanks)];
    }
    changes
}

/// Who wrote the issue, what agreeing means, what changed since the user agreed, and the
/// whole text that an agent would get, with a line at its left as `nook issue agree` has it.
fn lines_of(plan: &AgreementPlan, machine: &Machine) -> Vec<(LineKind, String)> {
    let blank = || (LineKind::Plain, String::new());
    let author = one_line(&plan.author);
    let place = machine.place();
    let does_it = format!("An agent would do what this text says, on {place}.");
    let (is_member, kind, means) = match plan.agreement {
        Agreement::NotNeeded => ("a member", LineKind::Quiet, "Nobody has to agree to it."),
        Agreement::Given => {
            let given = "You have agreed to this text already.";
            ("no member", LineKind::Quiet, given)
        }
        Agreement::Missing | Agreement::Outdated => {
            ("no member", LineKind::Waits, does_it.as_str())
        }
    };
    let about = format!("{author} wrote it, and is {is_member} of the repository.");
    let mut lines = vec![(LineKind::Author, about), (kind, means.to_owned()), blank()];
    let text = everything(&plan.issue.text());
    if let Some(before) = &plan.agreed_before {
        let changed = "It changed since you agreed to it:".to_owned();
        lines.push((LineKind::Waits, changed));
        lines.extend(changed_lines(&everything(&before.text()), &text));
        lines.push(blank());
        lines.push((LineKind::Waits, "The whole text now:".to_owned()));
    }
    let quoted = all_lines(LineKind::Plain, &text);
    lines.extend(quoted.map(|(kind, line)| (kind, format!("│ {line}"))));
    lines
}

impl App {
    /// What waits for a person in the issues of the project of the open dialog, or else of the
    /// shown one.
    pub(crate) fn waiting_issues(&self) -> Vec<Waiting> {
        let of_dialog = { self.agree.as_ref() }.and_then(|it| self.spaces.by_project(&it.project));
        let sync = of_dialog.unwrap_or(self.spaces.shown()).live.issues();
        sync.map_or_default(waiting)
    }

    /// The project whose issues are shown and read. On the board of a group, that is one where
    /// something waits for a person, or else one whose issues could not be read or cannot get a
    /// task, or else one whose issues Nook reads. That of the chosen card comes first.
    pub(crate) fn space_with_issues(&self) -> &Space {
        let shown = self.spaces.shown();
        if let Some(dialog) = &self.agree {
            // The dialog stays with the project that it was opened for.
            return self.spaces.by_project(&dialog.project).unwrap_or(shown);
        }
        if self.spaces.shown_group().is_none() {
            return shown;
        }
        let mut read = vec![shown];
        read.extend(self.spaces.on_the_board());
        read.retain(|space| space.live.issues().is_some());
        // The first one of those that are equal.
        let best = read.into_iter().min_by_key(|space| {
            let sync = space.live.issues();
            let waits = !sync.map_or_default(waiting).is_empty();
            let failed = sync.is_some_and(|sync| sync.problem.is_some() || sync.no_tasks.is_some());
            (!waits, !failed)
        });
        best.unwrap_or(shown)
    }

    /// The project whose issues are shown, if Nook reads them. Says so if it does not.
    fn ensure_sync(&mut self) -> Option<(u64, ProjectKey)> {
        let space = self.space_with_issues();
        if space.live.issues().is_some() {
            return Some((space.number, space.project.clone()));
        }
        self.bottom = Bottom::Message(IS_OFF.to_owned());
        None
    }

    /// Has the daemon read the issues now.
    pub(crate) fn read_issues_now(&mut self) {
        let Some((_, project)) = self.ensure_sync() else {
            return;
        };
        self.bottom = Bottom::Message("Reading the issues…".to_owned());
        let request = Request::SyncIssues {
            project: project.name.clone(),
        };
        let machine = project.machine;
        let then = Then::Sync(AboutSync::Read(project));
        self.asks.push(Ask::daemon(machine, request, then));
    }

    /// Takes in an answer about the sync. One of another kind than was asked for is said as
    /// an error.
    pub(crate) fn sync_answered(&mut self, about: AboutSync, got: Result<Got, String>) {
        match about {
            AboutSync::Read(project) => {
                let result = got.and_then(|got| match got {
                    Got::Response(Response::IssuesSynced { issues, tasks }) => {
                        Ok((issues, tasks.len()))
                    }
                    other => Err(other.unexpected()),
                });
                self.issues_synced(&project, result);
            }
            AboutSync::Text { ask } => {
                let plan = got.and_then(|got| match got {
                    Got::Response(Response::AgreementPlan(plan)) => Ok(*plan),
                    other => Err(other.unexpected()),
                });
                self.agreement_read(ask, plan);
            }
            AboutSync::Agreed {
                ask,
                project,
                issue,
            } => {
                let result = got.and_then(|got| match got {
                    Got::Response(Response::AgreementRecorded) => Ok(()),
                    other => Err(other.unexpected()),
                });
                self.agreed(ask, &project, issue, result);
            }
        }
    }

    /// Takes in what came of reading the issues of `project`: how far they are read, and how
    /// many tasks changed.
    fn issues_synced(&mut self, project: &ProjectKey, result: Result<(IssueSync, usize), String>) {
        let problem = match result {
            Ok((
                IssueSync {
                    problem: Some(problem),
                    ..
                },
                _,
            ))
            | Err(problem) => problem,
            Ok((issues, changed)) => {
                let tasks = match changed {
                    0 => "No task changed.".to_owned(),
                    1 => "1 task changed.".to_owned(),
                    count => format!("{count} tasks changed."),
                };
                let said = format!("Read the issues. {tasks}");
                let said = match issues.no_tasks {
                    None => Bottom::done(said),
                    Some(why) => {
                        let why = one_line(&why);
                        Bottom::Wrong(format!("{said} No issue gets a task: {why}"))
                    }
                };
                return self.tell_about(project, said);
            }
        };
        let said = format!("The issues were not read: {}", one_line(&problem));
        self.tell_about(project, Bottom::Wrong(said));
    }

    /// Opens the list of what waits for a person.
    pub(crate) fn open_waiting_issues(&mut self) {
        if let Some((number, project)) = self.ensure_sync() {
            self.turn_to(number);
            self.agree = Some(Box::new(AgreeDialog::new(project)));
        }
    }

    /// Chooses the row at `at` of the list, and opens its issue.
    pub(crate) fn open_waiting_issue(&mut self, at: usize) {
        let row = self.waiting_issues().into_iter().nth(at);
        if let Some(dialog) = &mut self.agree {
            dialog.at = at;
        }
        if let Some(Waiting::Issue(LeftOut { number, .. })) = row {
            self.ask_for_text(number);
        }
    }

    fn ask_for_text(&mut self, issue: u64) {
        let ask = self.next_number();
        let Some(dialog) = &mut self.agree else {
            return;
        };
        let ProjectKey { machine, name } = dialog.project.clone();
        let reading = (LineKind::Quiet, "Reading it on GitHub…".to_owned());
        dialog.open = Some(Opened {
            ask,
            issue,
            pager: Pager::new(Doc::written(&[reading]), false),
            state: State::Asked,
        });
        let request = Request::PlanAgreement {
            project: name,
            number: issue,
        };
        let then = Then::Sync(AboutSync::Text { ask });
        self.asks.push(Ask::daemon(machine, request, then));
    }

    /// The issue that was asked for with the number `ask`, if it is still open.
    fn opened(&mut self, ask: u64) -> Option<&mut Opened> {
        let open = self.agree.as_mut()?.open.as_mut()?;
        (open.ask == ask).then_some(open)
    }

    /// Takes in the text of an issue, or why there is none.
    fn agreement_read(&mut self, ask: u64, plan: Result<AgreementPlan, String>) {
        let Some(dialog) = &self.agree else {
            return;
        };
        let machine = &self.machines[dialog.project.machine].machine;
        let lines = match &plan {
            Ok(plan) => lines_of(plan, machine),
            Err(error) => vec![(LineKind::Failure, sentence(&one_line(error)))],
        };
        let Some(open) = self.opened(ask) else {
            return;
        };
        open.pager = Pager::new(Doc::written(&lines), false);
        open.state = match plan {
            Ok(plan) => State::Read(Box::new(Shown {
                plan,
                is_read: false,
                is_sending: false,
                error: None,
            })),
            Err(_) => State::Refused,
        };
    }

    /// Agrees to the text that is shown, once its end was on the screen.
    fn agree_to_shown(&mut self) {
        let Some(AgreeDialog { project, open, .. }) = self.agree.as_deref_mut() else {
            return;
        };
        let Some(Opened {
            ask,
            issue,
            state: State::Read(shown),
            ..
        }) = open
        else {
            return;
        };
        if !shown.needs_agreement() || shown.is_sending {
            return;
        }
        if !shown.is_read {
            let first = "Read it to its end first. G goes there.";
            self.bottom = Bottom::Wrong(first.to_owned());
            return;
        }
        shown.is_sending = true;
        shown.error = None;
        let request = Request::AgreeToIssue {
            project: project.name.clone(),
            issue: shown.plan.issue.clone(),
        };
        let about = AboutSync::Agreed {
            ask: *ask,
            project: project.clone(),
            issue: *issue,
        };
        let ask = Ask::daemon(project.machine, request, Then::Sync(about));
        self.asks.push(ask);
    }

    /// Takes in whether the daemon recorded that the user agrees to `issue`.
    fn agreed(&mut self, ask: u64, project: &ProjectKey, issue: u64, result: Result<(), String>) {
        let error = match result {
            Ok(()) => {
                if self.opened(ask).is_some() {
                    // The daemon has not said yet that this one does not wait anymore.
                    let is_other =
                        |row: &Waiting| !matches!(row, Waiting::Issue(it) if it.number == issue);
                    let others = self.waiting_issues().iter().any(is_other);
                    let dialog = self.agree.take().filter(|_| others);
                    self.agree = dialog.map(|it| Box::new(AgreeDialog::new(it.project)));
                }
                let said = format!("Agreed to the text of issue #{issue}. Its task follows.");
                return self.tell_about(project, Bottom::done(said));
            }
            Err(error) => one_line(&error),
        };
        if let Some(Opened {
            state: State::Read(shown),
            ..
        }) = self.opened(ask)
        {
            shown.is_sending = false;
            shown.error = Some(sentence(&error));
            return;
        }
        let said = format!("Issue #{issue} was not agreed to: {error}");
        self.tell_about(project, Bottom::Wrong(said));
    }

    /// Opens the page of the issue that is shown in the browser.
    pub(crate) fn open_page_of_agreement(&mut self) {
        let open = self.agree.as_ref().and_then(|dialog| dialog.open.as_ref());
        let Some(Opened {
            issue,
            state: State::Read(shown),
            ..
        }) = open
        else {
            return;
        };
        let (name, url) = (format!("issue #{issue}"), shown.plan.issue.url.clone());
        self.open_if_on_github(&name, url);
    }

    /// Does what `key` does while the dialog is open.
    pub(crate) fn agree_key(&mut self, key: KeyEvent) {
        let Some(dialog) = &mut self.agree else {
            return;
        };
        if let KeyCode::Char(char) = key.code
            && !char.is_ascii()
        {
            self.bottom = Bottom::Wrong(LETTER_HINT.to_owned());
            return;
        }
        let is_control = key.modifiers == KeyModifiers::CONTROL;
        if !is_control && !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return;
        }
        let Some(open) = &mut dialog.open else {
            if !is_control {
                self.key_in_the_list(key.code);
            }
            return;
        };
        match key.code {
            _ if is_control => open.pager.key(key),
            KeyCode::Esc | KeyCode::Char('q') => dialog.open = None,
            KeyCode::Enter if matches!(open.state, State::Refused) => {
                let issue = open.issue;
                self.ask_for_text(issue);
            }
            KeyCode::Char('a') => self.agree_to_shown(),
            KeyCode::Char('O') => self.open_page_of_agreement(),
            _ => open.pager.key(key),
        }
    }

    fn key_in_the_list(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc | KeyCode::Char('q' | 'A') => self.agree = None,
            KeyCode::Char('S') => self.read_issues_now(),
            KeyCode::Char('j') | KeyCode::Down => self.step_in_the_list(1),
            KeyCode::Char('k') | KeyCode::Up => self.step_in_the_list(-1),
            KeyCode::Char('g') | KeyCode::Home => self.step_in_the_list(isize::MIN),
            KeyCode::Char('G') | KeyCode::End => self.step_in_the_list(isize::MAX),
            KeyCode::Enter => {
                let at = self.agree.as_ref().map_or(0, |dialog| dialog.at);
                self.open_waiting_issue(at);
            }
            _ => {}
        }
    }

    fn step_in_the_list(&mut self, steps: isize) {
        let last = self.waiting_issues().len().saturating_sub(1);
        if let Some(dialog) = &mut self.agree {
            dialog.at = dialog.at.saturating_add_signed(steps).min(last);
        }
    }

    /// Moves the text, or else what is chosen in the list, by `steps` of the wheel.
    pub(crate) fn scroll_agreement(&mut self, steps: isize) {
        let open = self.agree.as_mut().and_then(|dialog| dialog.open.as_mut());
        match open {
            Some(open) => open.pager.scroll(steps * WHEEL_ROWS),
            None => self.step_in_the_list(steps),
        }
    }
}
