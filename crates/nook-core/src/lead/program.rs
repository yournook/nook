//! The program of a lead while it runs: what it said, who is attached to it, and whether it ends.
//!
//! Everything here answers at once. So the end of a program is decided in one step with what it
//! does then, and a message that comes just before it counts.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use nook_agent::{ADD_TASK, Answer, Message, Operation, Refusal, Said};
use nook_shell::Rule;
use tokio::sync::watch;
use tokio::time::Instant;

use super::decide::{Facts, InTurn, in_turn, is_idle, shown};
use super::protocol::LeadState;
use super::record::{Record, Talk};
use super::wake::{Wake, is_message};
use crate::activity::Line;
use crate::issue::counted::Counted;
use crate::operation::{Guard, is_id};
use crate::project::{Project, ProjectName};
use crate::task::TaskId;
use crate::terminal::{Attachment, Terminal, TerminalSize};

/// The program of a lead, from right before it starts until everything about its end is recorded.
#[derive(Debug)]
pub(crate) struct Program {
    /// What proves that its hook talks.
    pub(crate) secret: String,
    pub(crate) terminal: Terminal,
    guard: Mutex<Guard>,
    /// What people called the project or the group when it started.
    pub(crate) name: String,
    /// The projects that it could read when it started. They can be gone by the end.
    pub(crate) projects: Vec<Project>,
    /// The number of its conversation.
    pub(crate) conversation: u32,
    /// What the person was told when it started.
    pub(crate) said: Vec<String>,
    /// See [`nook_agent::Start::doubt`], and [`Program::doubt`] for when it is over.
    doubt: Option<String>,
    state: Mutex<State>,
    over: watch::Sender<bool>,
}

#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a fact of its own that the hook or a client tells"
)]
struct State {
    session: Option<String>,
    transcript: Option<PathBuf>,
    has_message: bool,
    /// Whether it has answered while no client was there, and none has come since.
    is_answered: bool,
    is_heard: bool,
    messages: Messages,
    /// Whether its hook has ever told of the end of a turn.
    tells_ends: bool,
    /// Whether it has ever asked before an operation. Nook refuses nothing if it does not.
    asks_before: bool,
    /// Whether its hook said that a turn began and not that it ended.
    began: bool,
    /// Whether it said last that somebody broke this turn off.
    is_broken_off: bool,
    /// How many tasks it has made for the message of the person that began this turn. `None` if no
    /// message did, or if the turn is over.
    made: Option<u32>,
    /// What Nook has told it by itself, if it was started for that.
    woken: Woken,
    /// The issues of each project that it was given to read last, as they were then.
    issues: BTreeMap<ProjectName, BTreeMap<u64, Counted>>,
    /// The last event of each stopped task when it read that.
    stopped: BTreeMap<(ProjectName, TaskId), u64>,
    clients: usize,
    /// Whether a client has got [`Program::said`] and the record still has it as news.
    is_told: bool,
    /// When that was. It is taken together with it.
    told_at: SystemTime,
    /// When the last client left it, or when it started.
    left_at: Instant,
    /// Why Nook ends it, a sentence.
    ends: Option<String>,
}

/// How far a program is with the message of Nook that it was started with.
#[derive(Debug, Default)]
enum Woken {
    /// A person has started it.
    #[default]
    No,
    /// It has not got the message yet, which was sent as this text: the person can have written something
    /// around it into the arguments of the agent.
    Waits(Arc<Wake>, String),
    /// It answers the message, and has made a list for each of these projects, one after the other.
    Answers(Arc<Wake>, Vec<ProjectName>),
    /// That is over, or another message came in its place.
    Over,
}

impl Woken {
    /// Ends the answer to the message, if there is one, and returns the message then.
    fn end(&mut self) -> Option<(Arc<Wake>, Vec<ProjectName>)> {
        match std::mem::take(self) {
            Self::Answers(wake, listed) => {
                *self = Self::Over;
                Some((wake, listed))
            }
            other => {
                *self = other;
                None
            }
        }
    }
}

/// Whether the hook of a program tells of the messages of the person. An agent can have several hooks,
/// and Codex runs only those that the person trusts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Messages {
    /// There was none yet, as far as anybody can tell.
    None,
    /// It told of one.
    Heard,
    /// The program did something for which it needs one, and its hook had told of none.
    Missed,
}

impl State {
    /// Takes in what `message` says about the conversation, and returns whether that is new. The
    /// file of another conversation does not count for this one.
    fn take_conversation(&mut self, message: &Message) -> bool {
        let (session, transcript) = match message.session.clone() {
            Some(session) if !is_id(&session) => (None, None),
            session => (session, message.transcript.clone()),
        };
        if session.is_some() && session != self.session {
            // The person can have gone on in an earlier one there, and that has messages.
            self.has_message |= self.session.is_some();
            (self.session, self.transcript) = (session, transcript);
            return true;
        }
        let is_new = transcript.is_some() && transcript != self.transcript;
        if is_new {
            self.transcript = transcript;
        }
        is_new
    }
}

/// What the hook of a program told, once it is taken in.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Heard {
    /// Whether it said something new about its conversation, which has to be recorded.
    pub(crate) is_news: bool,
    /// Whether the program was [in a turn](InTurn::Yes) right before it said that. One that was broken
    /// off counts only if the screen has shown since that the lead goes on.
    pub(crate) worked: bool,
    /// The message of Nook whose answer somebody has broken off with that, and the projects for which it
    /// had made a list by then. Nobody wants the lead to hear of the message again.
    pub(crate) broken_off: Option<(Arc<Wake>, Vec<ProjectName>)>,
}

impl Program {
    /// The program that is about to start on `terminal` in the conversation `talk`, for what people
    /// call `name` and with these `projects`.
    pub(crate) fn new(
        secret: String,
        terminal: Terminal,
        guard: Guard,
        (name, projects): (String, Vec<Project>),
        talk: &Talk,
        (said, doubt): (Vec<String>, Option<String>),
    ) -> Arc<Self> {
        Arc::new(Self {
            secret,
            terminal,
            guard: Mutex::new(guard),
            name,
            projects,
            conversation: talk.number,
            said,
            doubt,
            state: Mutex::new(State {
                session: talk.session.clone(),
                transcript: talk.transcript.clone(),
                has_message: talk.has_message,
                is_answered: talk.is_answered,
                is_heard: false,
                messages: Messages::None,
                tells_ends: false,
                asks_before: false,
                began: false,
                is_broken_off: false,
                made: None,
                woken: Woken::No,
                issues: BTreeMap::new(),
                stopped: BTreeMap::new(),
                clients: 0,
                is_told: false,
                told_at: SystemTime::UNIX_EPOCH,
                left_at: Instant::now(),
                ends: None,
            }),
            over: watch::Sender::new(false),
        })
    }

    /// Takes in what its hook tells. `None` if it is about to end, and then it has no say anymore.
    pub(crate) fn hear(&self, message: &Message) -> Option<Heard> {
        let mut state = self.state();
        if state.ends.is_some() {
            return None;
        }
        let is_news = state.take_conversation(message);
        // Before the first word of its hook, nobody has told of a turn.
        let mut goes_on = !state.is_broken_off;
        self.terminal.watch.in_session(|session, _| {
            goes_on |= session.works_again();
        });
        // This message has moved the screen, which is asked only of a program whose hook may miss one.
        let facts = Facts {
            is_heard: true,
            ..self.look(&state).0
        };
        let worked = state.is_heard && goes_on && in_turn(facts) == InTurn::Yes;
        let turn = match &message.said {
            // A turn can begin without a message, such as when a job of the program ends. So whatever
            // comes only in a turn begins one.
            Said::Prompted
            | Said::Asks { .. }
            | Said::Ended { .. }
            | Said::Notifies { needs_answer: true } => Some(true),
            Said::Ends { .. } => Some(false),
            // Its session can also start anew in the middle of a turn.
            Said::Interrupted
            | Said::Started
            | Said::Notifies {
                needs_answer: false,
            } => None,
        };
        state.is_heard = true;
        state.began = turn.unwrap_or(state.began);
        state.tells_ends |= turn == Some(false);
        state.asks_before |= matches!(message.said, Said::Asks { .. });
        if turn.is_some() || message.said == Said::Interrupted {
            state.is_broken_off = turn.is_none();
        }
        state.has_message |= message.said == Said::Prompted;
        if message.said == Said::Prompted {
            state.messages = Messages::Heard;
        } else if turn.is_some() && state.messages == Messages::None {
            state.messages = Messages::Missed;
        }
        let mut broken_off = None;
        match message.said {
            Said::Prompted => {
                let is_it = |sent: &str| {
                    let text = message.text.as_deref();
                    text.is_some_and(|text| is_message(sent, text))
                };
                (state.woken, state.made) = match std::mem::take(&mut state.woken) {
                    Woken::No => (Woken::No, Some(0)),
                    Woken::Waits(wake, sent) if is_it(&sent) => {
                        (Woken::Answers(wake, Vec::new()), None)
                    }
                    // The hook can have missed the message of Nook, and then this is one of the person.
                    Woken::Waits(..) | Woken::Answers(..) | Woken::Over => {
                        // A command of the lead could say that a message has come, and nobody would be
                        // there to see that.
                        let mut is_there = state.clients > 0;
                        self.terminal.watch.in_session(|session, _| {
                            is_there |= session.was_told();
                        });
                        (Woken::Over, is_there.then_some(0))
                    }
                }
            }
            // What begins after that can be the work of a job that ends. A message that was waiting could
            // make a task after an answer when that was tried. After one that was broken off, no hook
            // tells of it, so a person has to say it again then.
            Said::Ends { .. } | Said::Interrupted => {
                state.made = None;
                let ended = state.woken.end();
                broken_off = ended.filter(|_| message.said == Said::Interrupted);
            }
            _ => {}
        }
        state.is_answered |= turn == Some(false) && state.clients == 0;
        self.terminal.watch.in_session(|session, now| {
            session.heard();
            if matches!(
                message.said,
                Said::Started | Said::Ends { .. } | Said::Interrupted
            ) {
                session.doubts_line();
            }
            match &message.said {
                Said::Notifies { needs_answer: true } => session.asks(),
                Said::Asks { operation, .. } if operation.asks_user() => session.asks(),
                // Nobody knows what another one means for a question.
                Said::Notifies {
                    needs_answer: false,
                } => {}
                Said::Prompted => session.got_message(now),
                Said::Interrupted => session.interrupted(now),
                _ => session.goes_on(),
            }
        });
        Some(Heard {
            is_news,
            worked,
            broken_off,
        })
    }

    /// Takes in that it starts with this message of Nook, which is `sent` as an argument.
    pub(crate) fn wake(&self, wake: Arc<Wake>, sent: String) {
        self.state().woken = Woken::Waits(wake, sent);
    }

    /// How many lists it has made for the message of Nook that it answers now. `None` if it answers none.
    pub(crate) fn made_woken(&self) -> Option<u32> {
        match &self.state().woken {
            Woken::Answers(_, lists) => Some(lists.len().try_into().unwrap_or(u32::MAX)),
            _ => None,
        }
    }

    /// At which [turn](crate::lead::wake::Wakes::turn) Nook wrote the message that it answers now. `None`
    /// if it answers none of Nook.
    pub(crate) fn woken_at(&self) -> Option<u64> {
        match &self.state().woken {
            Woken::Answers(wake, _) => Some(wake.turn),
            _ => None,
        }
    }

    /// What Nook says to `operation` of the lead, which changes nothing.
    pub(crate) fn answer(&self, operation: &Operation) -> Answer {
        match operation {
            Operation::Edit { .. } => Answer::Refuse(Refusal {
                reason: "Nothing was changed, because a lead changes no files.".to_owned(),
                instead: format!(
                    "Say what is to be changed. This also holds if the person asked you for it. If \
                     they want a task for it, make one with the tool {ADD_TASK}."
                ),
            }),
            _ => self.guard().answer(operation),
        }
    }

    /// Lets these rules of a project count too, from now on until it ends.
    pub(crate) fn forbid(&self, rules: &[Rule]) {
        self.guard().forbid(rules);
    }

    fn guard(&self) -> MutexGuard<'_, Guard> {
        self.guard.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many tasks it has made for the message of the person that began this turn. `None` if no
    /// message did, and then it may make none.
    pub(crate) fn made(&self) -> Option<u32> {
        self.state().made
    }

    /// Counts a task that it has made. A message that came meanwhile has it counted.
    pub(crate) fn has_made_one(&self) {
        if let Some(made) = &mut self.state().made {
            *made += 1;
        }
    }

    /// Counts a list that it has made.
    pub(crate) fn has_listed(&self, project: &ProjectName) {
        let mut state = self.state();
        if let Woken::Answers(_, lists) = &mut state.woken {
            lists.push(project.clone());
        } else if let Some(made) = &mut state.made {
            *made += 1;
        }
    }

    /// Takes in that it was given these `issues` of `project` to read. Those before them count too,
    /// unless it `begins_anew`.
    pub(crate) fn has_read(&self, project: ProjectName, begins_anew: bool, issues: Vec<Counted>) {
        let mut state = self.state();
        let read = state.issues.entry(project).or_default();
        if begins_anew {
            read.clear();
        }
        read.extend(issues.into_iter().map(|it| (it.issue.number, it)));
    }

    /// The issues of `project` that it was given to read.
    pub(crate) fn issues_read(&self, project: &ProjectName) -> BTreeMap<u64, Counted> {
        let state = self.state();
        state.issues.get(project).cloned().unwrap_or_default()
    }

    /// Takes in that it has read the stopped task `id` as it was after the event `as_of`.
    pub(crate) fn has_looked(&self, project: ProjectName, id: TaskId, as_of: u64) {
        self.state().stopped.insert((project, id), as_of);
    }

    /// The last event of the task `id` when it read that, if it has.
    pub(crate) fn looked_at(&self, project: &ProjectName, id: TaskId) -> Option<u64> {
        let state = self.state();
        state.stopped.get(&(project.clone(), id)).copied()
    }

    /// The line that the person typed last, if nobody has asked for it yet.
    pub(crate) fn take_line(&self) -> Option<Line> {
        let mut line = None;
        self.terminal
            .watch
            .in_session(|session, _| line = session.take_line());
        line
    }

    /// Writes down in `talk` what is known of the conversation by now.
    pub(crate) fn note(&self, talk: &mut Talk) {
        let state = self.state();
        talk.session.clone_from(&state.session);
        talk.transcript.clone_from(&state.transcript);
        talk.has_message = state.has_message;
        talk.is_answered = state.is_answered;
        talk.may_miss = self.may_miss_in(&state);
    }

    /// Why its hook may not tell of everything, as long as it has not told of a message, of an operation,
    /// and of the end of a turn.
    pub(crate) fn doubt(&self) -> Option<&str> {
        let state = self.state();
        let tells = state.messages == Messages::Heard && state.asks_before && state.tells_ends;
        self.doubt.as_deref().filter(|_| !tells)
    }

    /// Whether its hook may not tell of the messages of the person, and has told of none yet.
    pub(crate) fn may_miss(&self) -> bool {
        self.may_miss_in(&self.state())
    }

    fn may_miss_in(&self, state: &State) -> bool {
        self.doubt.is_some() && state.messages != Messages::Heard
    }

    /// What a person sees of it now. Nothing else may depend on that.
    pub(crate) fn shown(&self) -> LeadState {
        let state = self.state();
        let (facts, asks) = self.look(&state);
        shown(facts, asks, state.is_answered)
    }

    /// Whether it is in the middle of a turn now.
    pub(crate) fn in_turn(&self) -> InTurn {
        in_turn(self.look(&self.state()).0)
    }

    /// The facts about its turn, and whether it seems to need the answer to a question.
    fn look(&self, state: &State) -> (Facts, bool) {
        let mut facts = Facts {
            // If it may not tell of a message, it may not tell of the end of the turn either.
            is_heard: state.is_heard && !self.may_miss_in(state),
            began: state.began,
            is_broken_off: false,
            quiet: Duration::ZERO,
            rests: false,
        };
        let mut asks = false;
        self.terminal.watch.in_session(|session, now| {
            facts.is_broken_off = state.is_broken_off && session.has_rested();
            facts.quiet = session.quiet();
            let activity = session.activity(now);
            // A turn can fail before the screen has shown how it looks while the lead works, and its
            // hook says nothing of that. Claude Code always moves something while it works.
            facts.rests = activity.waits_for_user || activity.quiet_for(now).is_some();
            asks = session.seems_to_ask();
        });
        (facts, asks)
    }

    /// Takes from the news of `record`, what nobody was told yet, what a client has got with this
    /// program. It does so once, because the same can happen again.
    pub(crate) fn take_told(&self, record: &mut Record) {
        let mut state = self.state();
        if std::mem::take(&mut state.is_told) {
            record.said.retain(|it| !self.said.contains(it));
            record.see_did(state.told_at);
        }
    }

    /// Takes in that Nook has just done something for the lead, which nobody who is not there has seen.
    pub(crate) fn has_done_something(&self) {
        let mut state = self.state();
        state.is_answered |= state.clients == 0;
    }

    /// Whether its end is decided.
    pub(crate) fn is_ending(&self) -> bool {
        self.state().ends.is_some()
    }

    /// Whether it goes on for a client that wants to attach. It then does for a while.
    pub(crate) fn stays(&self) -> bool {
        let mut state = self.state();
        state.left_at = Instant::now();
        state.ends.is_none()
    }

    /// Attaches a client whose screen has `size`, unless the program is about to end. The client has
    /// asked for the lead before, so it has what there is to say.
    pub(crate) fn attach(self: &Arc<Self>, size: TerminalSize) -> Option<Attachment> {
        let mut state = self.state();
        if state.ends.is_some() {
            return None;
        }
        state.clients += 1;
        state.is_answered = false;
        (state.is_told, state.told_at) = (true, SystemTime::now());
        let mut attachment = self.terminal.attach(size);
        attachment.with_lead = Some(Present(Arc::clone(self)));
        Some(attachment)
    }

    /// Ends it because of `why`, a sentence, unless it is [in a turn](InTurn::Yes). Returns whether it
    /// ends.
    pub(crate) fn end(&self, why: &str) -> bool {
        self.end_if(why, |_, in_turn| in_turn != InTurn::Yes)
    }

    /// Ends it if nobody has been there for `limit` and it is not [in a turn](InTurn::Yes). Returns
    /// whether it ends.
    pub(crate) fn end_if_idle(&self, limit: Duration) -> bool {
        let minutes = limit.as_secs() / 60;
        let why = format!(
            "Nook ended the program of the lead, because nobody was there for {minutes} minutes."
        );
        self.end_if(&why, |state, in_turn| {
            is_idle(state.clients, in_turn, state.left_at.elapsed(), limit)
        })
    }

    /// Ends it because of `why`, a sentence, whatever it does. Returns at once.
    pub(crate) fn stop(&self, why: &str) {
        self.end_if(why, |_, _| true);
    }

    /// Whoever runs it sees that its session is to end, and does the rest.
    fn end_if(&self, why: &str, may_end: impl FnOnce(&State, InTurn) -> bool) -> bool {
        let mut state = self.state();
        if state.ends.is_none() {
            if !may_end(&state, in_turn(self.look(&state).0)) {
                return false;
            }
            state.ends = Some(why.to_owned());
            self.terminal.finish();
        }
        true
    }

    /// Why Nook ends it, if it does. From now on, its hook has no say, also if it has ended by itself.
    pub(crate) fn close(&self) -> Option<String> {
        let mut state = self.state();
        let ends = state.ends.clone();
        state.ends.get_or_insert_default();
        ends
    }

    /// Whether the person has sent it a message, and its hook has never said anything, or not that.
    pub(crate) fn is_silent(&self) -> bool {
        let mut was_told = false;
        self.terminal.watch.in_session(|session, _| {
            was_told = session.was_told();
        });
        let state = self.state();
        // A turn can also begin without a message, so only a hook in doubt has missed one then.
        let has_missed = self.may_miss_in(&state) && state.messages == Messages::Missed;
        (was_told && !self.hears_in(&state)) || has_missed
    }

    /// Whether its hook has said something, and would have told of a message as far as Nook knows.
    pub(crate) fn hears_messages(&self) -> bool {
        self.hears_in(&self.state())
    }

    /// Whether its hook tells of the end of an answer, as far as Nook knows. That does not matter while it
    /// answers the message of Nook, because no other one has come before that.
    pub(crate) fn hears_ends(&self) -> bool {
        let state = self.state();
        self.doubt.is_none() || state.tells_ends || matches!(state.woken, Woken::Answers(..))
    }

    fn hears_in(&self, state: &State) -> bool {
        state.is_heard && !self.may_miss_in(state)
    }

    /// Whether its hook has told of anything that needs a message.
    pub(crate) fn has_begun(&self) -> bool {
        self.state().messages != Messages::None
    }

    /// Whether it has said anything through its hook.
    pub(crate) fn is_heard(&self) -> bool {
        self.state().is_heard
    }

    /// Says that everything about its end is recorded.
    pub(crate) fn set_over(&self) {
        self.over.send_replace(true);
    }

    /// Waits until everything about its end is recorded.
    pub(crate) async fn until_over(&self) {
        let mut over = self.over.subscribe();
        // It fails only without the sender, which is in here.
        let _ = over.wait_for(|&yes| yes).await;
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A holder that panics leaves nothing half done.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A client that is attached to the program, until this is dropped.
#[derive(Debug)]
pub(crate) struct Present(Arc<Program>);

impl Drop for Present {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.clients -= 1;
        state.left_at = Instant::now();
    }
}

#[cfg(test)]
mod tests;
