//! What is agreed to is the issue that the dialog drew, and not the one that GitHub has by then. So
//! nobody can agree to a text that they did not have on the screen.

use nook_client::text::{everything, one_line};
use nook_protocol::issue::agreement::{Agreement, AgreementPlan};
use nook_protocol::issue::known::{IssueSync, LeftOut};
use nook_protocol::protocol::{Request, Response};
use nook_words::{said_by_daemon, say};

use crate::app::{App, Bottom};
use crate::asked::all_lines;
use crate::asker::{Ask, Got, Then};
use crate::doc::{Doc, LineKind, Pager};
use crate::input::{WHEEL_ROWS, letter_hint};
use crate::machine::{Machine, ProjectKey};
use crate::space::Space;
use crate::text::sentence;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use similar::{ChangeTag, TextDiff};

fn is_off() -> &'static str {
    say!(
        "nook does not read the issues of this project. sync = true in [github.issues] turns it on."
    )
}

/// `ask` is the number of the request.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum AboutSync {
    Read(ProjectKey),
    Text {
        ask: u64,
    },
    Agreed {
        ask: u64,
        project: ProjectKey,
        issue: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Waiting {
    Issue(LeftOut),
    /// Issues that would wait for each other.
    Circle(String),
}

pub(crate) fn waiting(sync: &IssueSync) -> Vec<Waiting> {
    let issues = sync.left_out.iter().filter(|issue| issue.needs_agreement);
    let circles = sync.circles.iter().cloned().map(Waiting::Circle);
    issues.cloned().map(Waiting::Issue).chain(circles).collect()
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct AgreeDialog {
    pub(crate) project: ProjectKey,
    pub(crate) at: usize,
    pub(crate) first: usize,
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

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Opened {
    /// The number of the last request, so that an answer to another one is not taken for its text.
    ask: u64,
    pub(crate) issue: u64,
    pub(crate) pager: Pager,
    pub(crate) state: State,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum State {
    Asked,
    Refused,
    Read(Box<Shown>),
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Shown {
    pub(crate) plan: AgreementPlan,
    /// Whether the end of the text was on the screen.
    pub(crate) is_read: bool,
    pub(crate) is_sending: bool,
    pub(crate) error: Option<String>,
}

impl Shown {
    pub(crate) fn needs_agreement(&self) -> bool {
        !self.plan.agreement.is_enough()
    }
}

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
        let blanks = say!("Only blanks at its start or its end.").to_owned();
        return vec![(LineKind::Quiet, blanks)];
    }
    changes
}

/// Has the whole text that an agent would get, as `nook issue agree` has it.
fn lines_of(plan: &AgreementPlan, machine: &Machine) -> Vec<(LineKind, String)> {
    let blank = || (LineKind::Plain, String::new());
    let author = one_line(&plan.author);
    let place = machine.place();
    let does_it = say!("An agent would do what this text says, on {place}.", place);
    let (kind, means) = match plan.agreement {
        Agreement::NotNeeded => (LineKind::Quiet, say!("Nobody has to agree to it.")),
        Agreement::Given => {
            let given = say!("You have agreed to this text already.");
            (LineKind::Quiet, given)
        }
        Agreement::Missing | Agreement::Outdated => (LineKind::Waits, does_it.as_str()),
    };
    let about = if plan.agreement == Agreement::NotNeeded {
        say!(
            "{author} wrote it, and is a member of the repository.",
            author
        )
    } else {
        say!(
            "{author} wrote it, and is no member of the repository.",
            author
        )
    };
    let mut lines = vec![(LineKind::Author, about), (kind, means.to_owned()), blank()];
    let text = everything(&plan.issue.text());
    if let Some(before) = &plan.agreed_before {
        let changed = say!("It changed since you agreed to it:").to_owned();
        lines.push((LineKind::Waits, changed));
        lines.extend(changed_lines(&everything(&before.text()), &text));
        lines.push(blank());
        lines.push((LineKind::Waits, say!("The whole text now:").to_owned()));
    }
    let quoted = all_lines(LineKind::Plain, &text);
    lines.extend(quoted.map(|(kind, line)| (kind, format!("│ {line}"))));
    lines
}

impl App {
    pub(crate) fn waiting_issues(&self) -> Vec<Waiting> {
        let of_dialog = { self.agree.as_ref() }.and_then(|it| self.spaces.by_project(&it.project));
        let sync = of_dialog.unwrap_or(self.spaces.shown()).live.issues();
        sync.map_or_default(waiting)
    }

    /// On the board of a group, that is one where something waits for a person, or else one with a
    /// problem, or else one whose issues Nook reads. That of the chosen card comes first.
    pub(crate) fn space_with_issues(&self) -> &Space {
        let shown = self.spaces.shown();
        if let Some(dialog) = &self.agree {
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

    fn ensure_sync(&mut self) -> Option<(u64, ProjectKey)> {
        let space = self.space_with_issues();
        if space.live.issues().is_some() {
            return Some((space.number, space.project.clone()));
        }
        self.bottom = Bottom::Message(is_off().to_owned());
        None
    }

    pub(crate) fn read_issues_now(&mut self) {
        let Some((_, project)) = self.ensure_sync() else {
            return;
        };
        self.bottom = Bottom::Message(say!("Reading the issues…").to_owned());
        let request = Request::SyncIssues {
            project: project.name.clone(),
        };
        let machine = project.machine;
        let then = Then::Sync(AboutSync::Read(project));
        self.asks.push(Ask::daemon(machine, request, then));
    }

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
                    0 => say!("No task changed.").to_owned(),
                    count => {
                        say!(one "{count} task changed.", many "{count} tasks changed.", count = count)
                    }
                };
                let said = say!("Read the issues. {tasks}", tasks);
                let said = match issues.no_tasks {
                    None => Bottom::done(said),
                    Some(why) => {
                        let why = one_line(&said_by_daemon(&why));
                        Bottom::Wrong(nook_words::sentences([
                            said,
                            say!("No issue gets a task: {why}", why),
                        ]))
                    }
                };
                return self.tell_about(project, said);
            }
        };
        let said = say!(
            "The issues were not read: {why}",
            why = one_line(&said_by_daemon(&problem))
        );
        self.tell_about(project, Bottom::Wrong(said));
    }

    pub(crate) fn open_waiting_issues(&mut self) {
        if let Some((number, project)) = self.ensure_sync() {
            self.turn_to(number);
            self.agree = Some(Box::new(AgreeDialog::new(project)));
        }
    }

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
        let reading = (LineKind::Quiet, say!("Reading it on GitHub…").to_owned());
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

    fn opened(&mut self, ask: u64) -> Option<&mut Opened> {
        let open = self.agree.as_mut()?.open.as_mut()?;
        (open.ask == ask).then_some(open)
    }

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
            let first = say!("Read it to its end first. G goes there.");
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
                let said = say!(
                    "Agreed to the text of issue #{issue}. Its task follows.",
                    issue
                );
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
        let said = say!("Issue #{issue} was not agreed to: {error}", issue, error);
        self.tell_about(project, Bottom::Wrong(said));
    }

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
        let (name, url) = (say!("issue #{issue}", issue), shown.plan.issue.url.clone());
        self.open_if_on_github(&name, url);
    }

    pub(crate) fn agree_key(&mut self, key: KeyEvent) {
        let Some(dialog) = &mut self.agree else {
            return;
        };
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

    pub(crate) fn scroll_agreement(&mut self, steps: isize) {
        let open = self.agree.as_mut().and_then(|dialog| dialog.open.as_mut());
        match open {
            Some(open) => open.pager.scroll(steps * WHEEL_ROWS),
            None => self.step_in_the_list(steps),
        }
    }
}
