//! What the user wrote for a run of a task that no agent got yet.
//!
//! An agent got what it was told once its command runs
//! ([`AgentStarted`](crate::event::AgentStarted)), unless the events say otherwise: that it was
//! never heard, that its conversation is gone, or that Nook lost sight of it before it did
//! anything. A process group alone says nothing, because it is recorded before the command runs.
//! That it was silent says nothing about a kind that often is, unless it failed and also changed
//! nothing ([`Unused::DidNothing`](crate::event::Unused)). A text that is sent once more does
//! little harm, and one that is lost without a word does more, so what is in doubt stays.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use crate::operation::log;

/// These prompts, as they are after some events of a task.
#[derive(Debug, Default)]
pub(crate) struct Undelivered {
    prompts: Vec<String>,
    /// The last event with which the user wrote each text so far, also those that an agent got.
    written: BTreeMap<String, u64>,
    /// Those that are in the text for the agent of the last run that got to Running.
    told: Vec<String>,
    /// Whether the command of an agent ran since that text was ready.
    has_started: bool,
}

impl Undelivered {
    /// The user wrote `prompt` for a run that begins, with the event `seq`. What no agent got yet
    /// is there once, where they wrote it last. A blank one adds nothing.
    pub(crate) fn add(&mut self, prompt: &str, seq: u64) {
        if !prompt.trim().is_empty() {
            self.prompts.retain(|earlier| earlier != prompt);
            self.prompts.push(prompt.to_owned());
            self.written.insert(prompt.to_owned(), seq);
        }
    }

    /// Those that the user wrote last after the event `seq`, the oldest first.
    pub(crate) fn after(&self, seq: u64) -> impl Iterator<Item = &str> {
        let is_newer =
            move |prompt: &&String| self.written.get(*prompt).is_some_and(|at| *at > seq);
        self.prompts.iter().filter(is_newer).map(String::as_str)
    }

    /// The task is Running now, or the conversation of its agent is gone. So what starts next is
    /// its agent, and no agent has got anything yet.
    pub(crate) fn begin(&mut self) {
        self.told.clear();
    }

    /// The text for the agent has each of the prompts for which `is_told` holds. That agent starts
    /// next, also if another one of the run found its conversation gone.
    pub(crate) fn tell(&mut self, is_told: impl Fn(&str) -> bool) {
        self.has_started = false;
        let told = self.prompts.iter().filter(|prompt| is_told(prompt));
        self.told = told.cloned().collect();
    }

    /// The command of an agent of the run runs.
    pub(crate) fn start(&mut self) {
        self.has_started = true;
    }

    /// The task is not Running anymore, and nothing says that its agent did not get what it was
    /// told.
    pub(crate) fn deliver(&mut self) {
        if self.has_started {
            self.prompts.retain(|prompt| !self.told.contains(prompt));
        }
    }

    /// The oldest first.
    pub(crate) fn prompts(&self) -> &[String] {
        &self.prompts
    }

    /// The one that the user wrote last.
    pub(crate) fn last(&self) -> Option<&str> {
        self.prompts.last().map(String::as_str)
    }
}

/// Whether an agent that Nook lost sight of may never have begun: it could tell Nook of its
/// operations, and told of none. `logs` is the directory of its run.
pub(crate) fn is_in_doubt(logs: &Path) -> bool {
    match fs::metadata(log::path(logs)) {
        Ok(file) => file.len() == 0,
        // An agent that cannot tell has no such file.
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use nook_test_support::TempHome;

    use super::is_in_doubt;
    use crate::config::event::samples::sample_config;
    use crate::event::{
        AgentPrompted, AgentStarted, AgentUnheard, ConversationLeft, Event, ProcessGroupStarted,
        Retry, SessionReported, StateChanged, Unused,
    };
    use crate::fix::Fault;
    use crate::operation::log;
    use crate::protocol::samples::issue::sample_issue;
    use crate::store::fixture::{created, recorded};
    use crate::task::TaskState::{self, Error, Failed, Passed, Preparing, Running, Waiting};
    use crate::task::history::History;
    use crate::transition::Trigger;

    fn changed(from: TaskState, trigger: Trigger) -> StateChanged {
        StateChanged::new(from, trigger, "test".to_owned()).unwrap()
    }

    fn step(from: TaskState, trigger: Trigger) -> Event {
        Event::StateChanged(changed(from, trigger))
    }

    /// The task was created with the prompt "Fix it".
    fn new() -> Vec<Event> {
        let mut created = created("nook/1");
        created.prompt = Some("Fix it".to_owned());
        vec![Event::TaskCreated(created)]
    }

    /// A run that begins with `trigger`, for which `prompt` is recorded.
    fn begins(from: TaskState, trigger: Trigger, prompt: Option<&str>) -> Vec<Event> {
        let mut change = changed(from, trigger);
        change.retry = Some(Retry {
            prompt: prompt.map(str::to_owned),
            agent: "plain".to_owned(),
            interactive: trigger == Trigger::Talk,
            fix: match trigger {
                Trigger::Fix => vec![Fault::Closed],
                _ => Vec::new(),
            },
        });
        vec![Event::StateChanged(change)]
    }

    fn resume(prompt: Option<&str>) -> Vec<Event> {
        begins(Failed, Trigger::Resume, prompt)
    }

    fn retry(prompt: &str) -> Vec<Event> {
        begins(Error, Trigger::Retry, Some(prompt))
    }

    fn talk() -> Vec<Event> {
        begins(Failed, Trigger::Talk, Some("a"))
    }

    /// A process of the run waits for its command.
    fn group() -> Event {
        Event::ProcessGroupStarted(ProcessGroupStarted {
            pgid: 7,
            boot_id: "b007".to_owned(),
            beside: None,
            leader_started: None,
            beside_started: None,
            mark: None,
            beside_mark: None,
        })
    }

    /// The text for the agent is ready.
    fn prompted() -> Event {
        Event::AgentPrompted(AgentPrompted {
            agent: "plain".to_owned(),
            prompt: "a text".to_owned(),
            anew_because: None,
        })
    }

    /// The command of the agent runs.
    fn started() -> Event {
        Event::AgentStarted(AgentStarted { pgid: 7 })
    }

    /// The text for the agent is ready, and its command runs.
    fn told() -> Vec<Event> {
        vec![prompted(), group(), started()]
    }

    /// A run that is Preparing goes on to Running, and these `events` happen there.
    fn runs(events: Vec<Event>) -> Vec<Event> {
        let ready = step(Preparing, Trigger::PreparationSucceeded);
        [vec![ready], events].concat()
    }

    /// The agent of a run that is Preparing starts, and `trigger` ends it.
    fn ends(trigger: Trigger) -> Vec<Event> {
        runs([told(), vec![step(Running, trigger)]].concat())
    }

    fn fails() -> Vec<Event> {
        ends(Trigger::AgentFailed)
    }

    /// The conversation is gone before the agent starts.
    fn lost() -> Vec<Event> {
        vec![step(Preparing, Trigger::ConversationGone)]
    }

    fn drops(from: TaskState) -> Vec<Event> {
        vec![step(from, Trigger::Drop)]
    }

    /// The agent got the first prompt.
    fn ran() -> Vec<Event> {
        [new(), fails()].concat()
    }

    /// After that, none got "a".
    fn lost_a() -> Vec<Event> {
        [ran(), resume(Some("a")), lost()].concat()
    }

    /// Fails unless the prompts that no agent got after `parts` are `expected`.
    #[track_caller]
    fn assert_left(parts: &[Vec<Event>], expected: &[&str]) {
        let history = History::read(recorded(parts.concat()));
        assert_eq!(history.undelivered.prompts(), expected);
    }

    #[test]
    fn an_agent_gets_the_prompt_only_when_it_starts() {
        assert_left(&[new()], &["Fix it"]);
        assert_left(&[ran()], &[]);
        assert_left(&[new(), drops(Waiting)], &["Fix it"]);
        // What started was setup.
        let not_prepared = vec![group(), step(Preparing, Trigger::PreparationFailed)];
        assert_left(&[new(), not_prepared.clone()], &["Fix it"]);
        // Its command is missing, or the process was killed while it waited. Or it did not even
        // come so far.
        for waited in [vec![group()], Vec::new()] {
            let failed = vec![step(Running, Trigger::AgentFailed)];
            let not_started = runs([vec![prompted()], waited, failed].concat());
            assert_left(&[new(), not_started.clone()], &["Fix it"]);
            // Setup or an agent started in an earlier run.
            let setup = not_prepared.clone();
            let after_setup = [new(), setup, retry("Fix it"), not_started.clone()];
            assert_left(&after_setup, &["Fix it"]);
            assert_left(&[ran(), retry("b"), not_started.clone()], &["b"]);
            assert_left(&[ran(), resume(Some("b")), not_started.clone()], &["b"]);
            // The next one gets it.
            let next = [ran(), resume(Some("b")), not_started, resume(None), fails()];
            assert_left(&next, &[]);
        }
        let changed = vec![Event::IssueUpdated(sample_issue())];
        assert_left(&[new(), changed], &["Fix it\n\nNow."]);
    }

    #[test]
    fn what_was_written_for_a_lost_conversation_stays_until_an_agent_gets_it() {
        let lost_later = || ends(Trigger::ConversationGone);
        assert_left(&[lost_a()], &["a"]);
        assert_left(&[ran(), resume(Some("a")), lost_later()], &["a"]);
        assert_left(&[ran(), resume(Some("a")), fails()], &[]);
        assert_left(&[lost_a(), resume(None), lost_later()], &["a"]);
        assert_left(&[lost_a(), resume(Some("a")), lost()], &["a"]);
        assert_left(&[lost_a(), resume(Some("b")), lost()], &["a", "b"]);
        let again = [lost_a(), resume(Some("b")), lost(), resume(Some("a"))];
        assert_left(&again, &["b", "a"]);
        assert_left(&[lost_a(), drops(Failed)], &["a"]);
        assert_left(&[lost_a(), resume(None), fails()], &[]);
        assert_left(&[lost_a(), retry("a"), fails()], &[]);
        // The words of the first prompt are new in a resume.
        assert_left(&[ran(), resume(Some("Fix it")), lost()], &["Fix it"]);
        assert_left(&[ran(), resume(Some(" ")), lost()], &[]);
    }

    /// Nook starts another agent in the same run then, unless something ends the run before.
    #[test]
    fn what_an_agent_was_told_in_a_lost_conversation_is_for_the_next_one_of_the_run() {
        let left = Event::ConversationLeft(ConversationLeft {
            reason: "it is gone".to_owned(),
        });
        // Its command can also be missing, or the process was killed while it waited.
        let firsts = [
            vec![prompted(), group(), started()],
            vec![prompted(), group()],
            vec![prompted()],
        ];
        for first in firsts {
            for (next, is_left) in [
                (vec![], true),
                (vec![prompted()], true),
                (vec![prompted(), group()], true),
                (vec![prompted(), group(), started()], false),
                // The next conversation can be gone as well.
                (vec![prompted(), group(), started(), left.clone()], true),
            ] {
                for trigger in [
                    Trigger::AgentFailed,
                    Trigger::Interrupted,
                    Trigger::DaemonCrashed,
                ] {
                    let (left, end) = ([left.clone()], [step(Running, trigger)]);
                    let run = runs([&first[..], &left, &next, &end].concat());
                    let expected: &[&str] = if is_left { &["a"] } else { &[] };
                    assert_left(&[ran(), resume(Some("a")), run], expected);
                }
            }
        }
    }

    #[test]
    fn a_new_agent_in_place_of_one_whose_conversation_was_gone_gets_it_only_when_it_starts() {
        let failed = || step(Running, Trigger::AgentFailed);
        let anew = |then| runs([told(), vec![prompted()], then].concat());
        for not_started in [vec![failed()], vec![group(), failed()]] {
            assert_left(&[ran(), resume(Some("a")), anew(not_started)], &["a"]);
        }
        let started = anew(vec![group(), started(), failed()]);
        assert_left(&[ran(), resume(Some("a")), started], &[]);
    }

    #[test]
    fn only_what_the_user_wrote_for_a_run_is_new() {
        assert_left(&[ran(), retry("b"), drops(Waiting)], &["b"]);
        // It had no text, so it has the first prompt again.
        assert_left(&[ran(), retry("Fix it"), drops(Waiting)], &[]);
        let fix = begins(Passed, Trigger::Fix, Some("Written by Nook"));
        assert_left(&[ran(), fix, drops(Waiting)], &[]);
    }

    /// The agent ended without a word, and its kind has this `advice` about that.
    fn unheard(advice: Option<&str>) -> Event {
        Event::AgentUnheard(AgentUnheard {
            agent: "An Agent".to_owned(),
            advice: advice.map(str::to_owned),
        })
    }

    /// Fails unless "a" `is_left` after a resume whose agent starts, with `events` before `end`.
    #[track_caller]
    fn assert_resumed(events: Vec<Event>, end: StateChanged, is_left: bool) {
        let end = vec![Event::StateChanged(end)];
        let resumed = runs([told(), events, end].concat());
        let expected: &[&str] = if is_left { &["a"] } else { &[] };
        assert_left(&[ran(), resume(Some("a")), resumed], expected);
    }

    #[test]
    fn an_agent_that_was_not_heard_and_failed_did_not_get_it() {
        // The user left after they read the answer, and typed nothing.
        let back = StateChanged::back_to(changed(Running, Trigger::AgentFailed));
        for end in [
            changed(Running, Trigger::AgentFailed),
            changed(Running, Trigger::Interrupted),
            changed(Running, Trigger::DaemonCrashed),
            back,
        ] {
            assert_resumed(vec![unheard(None)], end.clone(), true);
            assert_resumed(Vec::new(), end, false);
        }
        // It did its work, and only its hook did not run.
        let succeeded = changed(Running, Trigger::AgentSucceeded);
        assert_resumed(vec![unheard(None)], succeeded, false);
        // Only the agent of this run counts.
        let silent = vec![unheard(None), step(Running, Trigger::AgentFailed)];
        let deaf = runs([told(), silent].concat());
        assert_left(&[new(), deaf.clone()], &["Fix it"]);
        assert_left(&[new(), deaf, retry("b"), fails()], &[]);
    }

    #[test]
    fn an_agent_whose_silence_has_a_usual_reason_got_it() {
        let failed = changed(Running, Trigger::AgentFailed);
        let silent = || vec![unheard(Some("Trust its hooks"))];
        assert_resumed(silent(), failed.clone(), false);
        // Unless nothing at all came of it.
        let back = StateChanged::back_to(failed.clone());
        for end in [failed, back] {
            let end = end.with_unused(Some(Unused::DidNothing));
            assert_resumed(silent(), end, true);
        }
    }

    #[test]
    fn an_agent_got_it_also_if_it_named_its_conversation_before_its_start_was_recorded() {
        let session = Event::SessionReported(SessionReported {
            session: "a".to_owned(),
            transcript: Some("/a".into()),
        });
        let failed = step(Running, Trigger::AgentFailed);
        for events in [
            vec![prompted(), session.clone(), group(), started()],
            vec![prompted(), group(), session, started()],
        ] {
            let resumed = runs([events, vec![failed.clone()]].concat());
            assert_left(&[ran(), resume(Some("a")), resumed], &[]);
        }
    }

    #[test]
    fn what_an_agent_got_that_nook_lost_sight_of_is_in_doubt_if_it_told_of_nothing() {
        for in_doubt in [true, false] {
            let mut crashed = changed(Running, Trigger::DaemonCrashed);
            crashed.agent_in_doubt = in_doubt;
            assert_resumed(Vec::new(), crashed.clone(), in_doubt);
            // Codex can have worked for an hour and told nothing.
            for (kind, is_left) in [("claude-code", in_doubt), ("codex", false)] {
                let mut config = sample_config();
                config.agents[0].kind = Some(kind.parse().unwrap());
                let config = vec![Event::ConfigRecorded(config)];
                assert_resumed(config, crashed.clone(), is_left);
            }
        }

        let home = TempHome::new();
        let file = log::path(home.path());
        assert!(!is_in_doubt(home.path()), "it cannot tell");
        fs::write(&file, "").unwrap();
        assert!(is_in_doubt(home.path()));
        fs::write(&file, "{}\n").unwrap();
        assert!(!is_in_doubt(home.path()));
        fs::remove_file(&file).unwrap();
        symlink(&file, &file).unwrap();
        assert!(is_in_doubt(home.path()), "nobody can read it");
    }

    #[test]
    fn an_agent_got_only_what_it_was_told() {
        // A retry with the words of the first prompt says nothing else.
        assert_left(&[lost_a(), retry("Fix it"), fails()], &["a"]);
        let again = [lost_a(), resume(Some("Fix it")), lost(), retry("Fix it")];
        assert_left(&[again.concat(), fails()], &["a"]);
        assert_left(&[lost_a(), retry("b"), fails()], &[]);
        assert_left(&[lost_a(), resume(Some("Fix it")), fails()], &[]);
        // The text of a fix has everything that the user asked for.
        let fix = begins(Failed, Trigger::Fix, Some("Written by Nook"));
        assert_left(&[lost_a(), fix.clone(), fails()], &[]);
        let not_started = runs(vec![prompted(), step(Running, Trigger::AgentFailed)]);
        assert_left(&[lost_a(), fix, not_started], &["a"]);
        // An agent on a terminal can start without a text, also after one that had one.
        let failed = step(Running, Trigger::AgentFailed);
        let silent = runs(vec![group(), started(), failed]);
        assert_left(&[lost_a(), resume(None), silent.clone()], &["a"]);
        let lost_later = ends(Trigger::ConversationGone);
        let then = [resume(Some("a")), lost_later, resume(None), silent].concat();
        assert_left(&[ran(), then], &["a"]);
    }

    #[test]
    fn a_conversation_delivers_it_unless_nothing_happened_there() {
        let before = changed(Preparing, Trigger::ConversationGone);
        let back = Event::StateChanged(StateChanged::back_to(before));
        assert_left(&[lost_a(), talk(), told(), vec![back]], &["a"]);
        let failed = step(Running, Trigger::AgentFailed);
        let talked = [told(), vec![failed.clone()]].concat();
        assert_left(&[lost_a(), talk(), talked.clone()], &[]);
        // Its command never ran.
        let waited = vec![prompted(), group(), failed.clone()];
        assert_left(&[lost_a(), talk(), waited], &["a"]);
        // It is told everything, also if the last prompt is the first one.
        let first = begins(Failed, Trigger::Talk, Some("Fix it"));
        assert_left(&[lost_a(), first, talked], &[]);
        // It has the last prompt again, which an agent got before.
        let got_a = [ran(), retry("a"), fails()].concat();
        assert_left(&[got_a, talk(), vec![failed]], &[]);
    }
}
