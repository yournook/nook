//! What the user wrote for a run of a task that no agent got yet, because the run ended before
//! its agent started or said a word, or because the conversation to go on in was gone.

/// These prompts, as they are after some events of a task.
#[derive(Debug, Default)]
pub(crate) struct Undelivered {
    prompts: Vec<String>,
    /// How far the agent of the last run that got to Running came.
    agent: Progress,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Progress {
    #[default]
    NotStarted,
    Started,
    /// It said something to Nook after it started.
    Heard,
}

impl Undelivered {
    /// The user wrote `prompt` for a run that begins. What no agent got yet is there once, where
    /// they wrote it last. A blank one adds nothing.
    pub(crate) fn add(&mut self, prompt: &str) {
        if !prompt.trim().is_empty() {
            self.prompts.retain(|earlier| earlier != prompt);
            self.prompts.push(prompt.to_owned());
        }
    }

    /// The task is Running now, so what starts next is its agent.
    pub(crate) fn begin(&mut self) {
        self.agent = Progress::NotStarted;
    }

    /// A process of the run was started.
    pub(crate) fn start(&mut self) {
        self.agent = Progress::Started;
    }

    /// The agent named its conversation, or Nook did before the agent started.
    pub(crate) fn hear(&mut self) {
        if self.agent == Progress::Started {
            self.agent = Progress::Heard;
        }
    }

    /// The task is not Running anymore. Its agent got everything if it was started, and also
    /// heard if it `had_to_speak`. That does not count if its conversation `is_lost`.
    pub(crate) fn end(&mut self, is_lost: bool, had_to_speak: bool) {
        let got_it = match self.agent {
            Progress::NotStarted => false,
            Progress::Started => !had_to_speak,
            Progress::Heard => true,
        };
        if got_it && !is_lost {
            self.prompts.clear();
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

#[cfg(test)]
mod tests {
    use crate::config::event::samples::sample_config;
    use crate::event::{Event, ProcessGroupStarted, Retry, SessionReported, StateChanged};
    use crate::fix::Fault;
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

    /// A process of the run starts.
    fn group() -> Event {
        Event::ProcessGroupStarted(ProcessGroupStarted {
            pgid: 7,
            boot_id: "b007".to_owned(),
        })
    }

    /// The agent of a run that is Preparing starts, and `trigger` ends it.
    fn ends(trigger: Trigger) -> Vec<Event> {
        let ready = step(Preparing, Trigger::PreparationSucceeded);
        vec![ready, group(), step(Running, trigger)]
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
        let not_started = vec![
            step(Preparing, Trigger::PreparationSucceeded),
            step(Running, Trigger::AgentFailed),
        ];
        assert_left(&[new(), not_started.clone()], &["Fix it"]);
        // Setup or an agent started in an earlier run.
        let after_setup = [new(), not_prepared, retry("Fix it"), not_started.clone()];
        assert_left(&after_setup, &["Fix it"]);
        assert_left(&[ran(), retry("b"), not_started], &["b"]);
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

    #[test]
    fn only_what_the_user_wrote_for_a_run_is_new() {
        assert_left(&[ran(), retry("b"), drops(Waiting)], &["b"]);
        // It had no text, so it has the first prompt again.
        assert_left(&[ran(), retry("Fix it"), drops(Waiting)], &[]);
        let fix = begins(Passed, Trigger::Fix, Some("Written by Nook"));
        assert_left(&[ran(), fix, drops(Waiting)], &[]);
    }

    /// What is left of "a" after a resume whose agent is of a kind that talks to Nook. It starts,
    /// speaks if it is `heard`, and `end` ends it.
    fn left_by_a_kind(heard: bool, end: StateChanged) -> bool {
        let session = || {
            Event::SessionReported(SessionReported {
                session: "a".to_owned(),
                transcript: Some("/a".into()),
            })
        };
        let mut config = sample_config();
        config.agents[0].kind = Some("claude-code".parse().unwrap());
        config.agents[0].name = "plain".to_owned();
        let ready = step(Preparing, Trigger::PreparationSucceeded);
        // Nook records the conversation before the agent starts.
        let mut events = vec![Event::ConfigRecorded(config), ready, session(), group()];
        events.extend(heard.then(session));
        events.push(Event::StateChanged(end));
        let events = [ran(), resume(Some("a")), events].concat();
        let history = History::read(recorded(events));
        !history.undelivered.prompts().is_empty()
    }

    #[test]
    fn an_agent_that_failed_before_it_said_a_word_did_not_get_it() {
        for trigger in [
            Trigger::AgentFailed,
            Trigger::Interrupted,
            Trigger::DaemonCrashed,
        ] {
            assert!(left_by_a_kind(false, changed(Running, trigger)));
            assert!(!left_by_a_kind(true, changed(Running, trigger)));
        }
        // It did its work, and only its hook did not run.
        let succeeded = changed(Running, Trigger::AgentSucceeded);
        assert!(!left_by_a_kind(false, succeeded));
        // The user left after they read the answer, and typed nothing.
        let back = || StateChanged::back_to(changed(Running, Trigger::AgentFailed));
        assert!(left_by_a_kind(false, back()));
        assert!(!left_by_a_kind(true, back()));
    }

    #[test]
    fn a_conversation_delivers_it_unless_nothing_happened_there() {
        let before = changed(Preparing, Trigger::ConversationGone);
        let back = Event::StateChanged(StateChanged::back_to(before));
        assert_left(&[lost_a(), talk(), vec![group(), back]], &["a"]);
        let failed = step(Running, Trigger::AgentFailed);
        let talked = vec![group(), failed.clone()];
        assert_left(&[lost_a(), talk(), talked], &[]);
        // It has the last prompt again, which an agent got before.
        let got_a = [ran(), retry("a"), fails()].concat();
        assert_left(&[got_a, talk(), vec![failed]], &[]);
    }
}
