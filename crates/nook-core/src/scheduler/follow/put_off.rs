//! What keeps the rules about closed pull requests from deciding now, although no person has to
//! solve it: GitHub could not read something, or a drop did not work and is tried again.
//!
//! This is only in memory, because it would be an event in each round otherwise. The details of
//! the task show it as long as it lasts, and after a restart the next round finds it again. A
//! client that follows the project hears each time that it begins, changes, or ends.

use std::collections::{BTreeSet, HashMap};

use tokio::sync::watch;

use super::LONGEST_PAUSE;
use crate::Error;
use crate::error::describe;
use crate::event::NotDropped;
use crate::project::ProjectName;
use crate::protocol::RulePutOff;
use crate::pull_request::{AppliedRule, CloseRule};
use crate::scheduler::Scheduler;
use crate::task::TaskId;

/// What keeps the rules from deciding, for each task that waits for one.
#[derive(Debug, Default)]
pub(crate) struct PutOffs(HashMap<(ProjectName, TaskId), PutOff>);

/// What keeps the rules from deciding about one task.
#[derive(Debug, Default)]
pub(in crate::scheduler) struct PutOff {
    /// What GitHub could not read.
    pub(super) unread: Option<String>,
    /// What asked for a drop that has not been done, also if none was tried yet.
    asked: Option<AppliedRule>,
    /// The drop that did not work.
    drop: Option<DropPutOff>,
    /// The refusal that could not be recorded.
    refused: Option<Unrecorded>,
}

/// A drop that was refused, which the task does not say yet because its events cannot be written.
/// The drop is not tried again, because the refusal can name a commit that the next one would not
/// know of.
#[derive(Debug)]
struct Unrecorded {
    left: NotDropped,
    why: String,
}

#[derive(Debug)]
struct DropPutOff {
    /// What asked for the drop. The rest is only about this.
    rule: AppliedRule,
    why: String,
    /// How often in a row it was put off. The task with the fewest has its turn first.
    tries: u32,
    /// How often in a row it failed, and not only had to wait for something else.
    failures: u32,
    /// How many rounds to leave out, because a try can take long.
    pause: u32,
}

impl PutOffs {
    /// The tasks of `project` that are put off, by their number.
    pub(crate) fn of(&self, project: &ProjectName) -> Vec<RulePutOff> {
        let of_project = self.0.iter().filter(|((name, _), _)| name == project);
        let mut tasks: Vec<_> = of_project
            .filter_map(|((_, task), put_off)| {
                let why = put_off.why()?.to_owned();
                Some(RulePutOff { task: *task, why })
            })
            .collect();
        tasks.sort_unstable_by_key(|put_off| put_off.task);
        tasks
    }

    /// Forgets the tasks of `project` that are not in `waiting`, except for a refusal that could
    /// not be recorded: something can run in the task for a while, and then it waits again.
    pub(super) fn keep(&mut self, project: &ProjectName, waiting: &[TaskId]) {
        self.0.retain(|(name, id), put_off| {
            name != project || waiting.contains(id) || put_off.refused.is_some()
        });
    }

    /// What is known about the task `id`, to be changed.
    pub(super) fn about(&mut self, project: &ProjectName, id: TaskId) -> &mut PutOff {
        self.0.entry((project.clone(), id)).or_default()
    }

    #[cfg(test)]
    pub(super) fn known(&self) -> Vec<(ProjectName, TaskId)> {
        self.0.keys().cloned().collect()
    }
}

impl PutOff {
    /// Whether a rule asked for a drop that is still to be done, or that was refused.
    fn comes_first(&self) -> bool {
        self.asked.is_some() || self.refused.is_some()
    }

    /// What a person is told, if something is in the way.
    fn why(&self) -> Option<&str> {
        let refused = self.refused.as_ref().map(|refused| &refused.why);
        let drop = self.drop.as_ref().map(|drop| &drop.why);
        { refused.or(drop) }
            .or(self.unread.as_ref())
            .map(String::as_str)
    }

    /// Notes that `rule` asks for a drop now. What is known about a drop for another one, or for
    /// the same one because of somebody else, says nothing about that.
    pub(super) fn is_asked_by(&mut self, rule: &AppliedRule) {
        self.asked = Some(rule.clone());
        self.drop.take_if(|drop| drop.rule != *rule);
    }

    /// Notes that no rule asks for a drop now, but that GitHub could not read how the issue was
    /// closed. That may still ask for the drop that it asked for before.
    pub(super) fn may_be_asked_by_issue(&mut self) {
        let asked = self.asked.as_ref().map(|asked| asked.rule);
        if !matches!(asked, Some(CloseRule::IssueNotPlanned { .. })) {
            self.forget_drop();
        }
    }

    /// How often in a row the drop was put off, if it is to be tried in this round.
    pub(super) fn turn(&mut self) -> Option<u32> {
        match &mut self.drop {
            None => Some(0),
            Some(drop) if drop.pause > 0 => {
                drop.pause -= 1;
                None
            }
            Some(drop) => Some(drop.tries),
        }
    }

    /// Notes that the drop for `rule` did not work because of `why`. The next round tries again,
    /// and each further time takes longer.
    pub(super) fn fail(&mut self, rule: AppliedRule, why: &str) {
        let drop = self.put_off(rule, why);
        drop.pause = 2_u32.saturating_pow(drop.failures).min(LONGEST_PAUSE) - 1;
        drop.failures += 1;
    }

    /// Notes that the drop for `rule` would have had to wait because of `why`. The next round tries
    /// again, also if that happens often, because such a try costs nothing but a question to GitHub.
    pub(super) fn wait(&mut self, rule: AppliedRule, why: &str) {
        self.put_off(rule, why);
    }

    fn put_off(&mut self, rule: AppliedRule, why: &str) -> &mut DropPutOff {
        self.is_asked_by(&rule);
        let why = format!("{rule}, but Nook could not drop the task yet, and tries again: {why}");
        let drop = self.drop.get_or_insert(DropPutOff {
            rule,
            why: String::new(),
            tries: 0,
            failures: 0,
            pause: 0,
        });
        drop.why = why;
        drop.tries += 1;
        drop
    }

    /// Notes that the drop was refused, which `left` says, and that this could not be recorded
    /// because of `error`.
    pub(super) fn refuse(&mut self, left: NotDropped, error: &Error) {
        let why = format!(
            "{left}. Nook could not record that yet, and tries again: {}",
            describe(error)
        );
        self.refused = Some(Unrecorded { left, why });
    }

    /// Forgets the refusal that could not be recorded, because it is now, or because it is about
    /// nothing anymore.
    pub(super) fn forget_refusal(&mut self) {
        self.refused = None;
    }

    /// Forgets the drop, because it was done or because no rule asks for it now.
    pub(super) fn forget_drop(&mut self) {
        self.drop = None;
        self.asked = None;
    }
}

impl Scheduler {
    /// What keeps the rules from deciding, for a client that shows it.
    pub(crate) fn put_offs(&self) -> watch::Receiver<PutOffs> {
        self.0.put_offs.subscribe()
    }

    /// Changes what keeps the rules from deciding about the tasks of `project`, and tells those who
    /// follow it if a person is told something else then.
    pub(super) fn change_put_offs<T>(
        &self,
        project: &ProjectName,
        change: impl FnOnce(&mut PutOffs) -> T,
    ) -> T {
        let mut changed = None;
        self.0.put_offs.send_if_modified(|put_offs| {
            let before = put_offs.of(project);
            changed = Some(change(put_offs));
            put_offs.of(project) != before
        });
        changed.expect("the change is made at once")
    }

    /// The refusals of drops in `project` that could not be recorded.
    pub(super) fn unrecorded_refusals(&self, project: &ProjectName) -> Vec<(TaskId, NotDropped)> {
        let put_offs = self.0.put_offs.borrow();
        let of_project = put_offs.0.iter().filter(|((name, _), _)| name == project);
        let refused = of_project.filter_map(|((_, id), put_off)| {
            let refused = put_off.refused.as_ref()?;
            Some((*id, refused.left.clone()))
        });
        refused.collect()
    }

    /// Whether a rule about its closed pull request comes before what Nook would start by itself in
    /// the task `id`: one asked for a drop that is still to be done or that was refused, or this
    /// daemon has not heard yet whether one does.
    pub(in crate::scheduler) fn is_to_be_dropped(
        &self,
        project: &ProjectName,
        id: TaskId,
    ) -> Result<bool, Error> {
        {
            let put_offs = self.0.put_offs.borrow();
            if let Some(put_off) = put_offs.0.get(&(project.clone(), id)) {
                return Ok(put_off.comes_first());
            }
        }
        // The first answer about it makes an entry. Nobody asks about any other task.
        Ok(self.open_store(project)?.task(id)?.waits_for_a_rule())
    }

    /// The tasks of `project` that were asked about, and for which that is not so. A task that waits
    /// for a slot starts only then, see [`Limits::no_rule`](crate::hold::Limits::no_rule).
    pub(in crate::scheduler) fn without_a_rule(&self, project: &ProjectName) -> BTreeSet<TaskId> {
        let put_offs = self.0.put_offs.borrow();
        let of_project = put_offs.0.iter().filter(|((name, _), _)| name == project);
        let without = of_project.filter(|(_, put_off)| !put_off.comes_first());
        without.map(|((_, id), _)| *id).collect()
    }

    /// Why no rule has decided about the task `id` yet, if something is in the way that Nook
    /// tries again.
    pub(in crate::scheduler) fn why_put_off(
        &self,
        project: &ProjectName,
        id: TaskId,
    ) -> Option<String> {
        let put_offs = self.0.put_offs.borrow();
        put_offs
            .0
            .get(&(project.clone(), id))?
            .why()
            .map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::PutOff;
    use crate::pull_request::closing::samples::{sample_label, sample_not_dropped};
    use crate::pull_request::{AppliedRule, CloseRule};

    /// The rounds of 30 in which a drop that never works is tried.
    #[test]
    fn a_drop_that_fails_is_tried_less_and_less_often_until_it_is_forgotten() {
        let mut put_off = PutOff::default();
        let mut tried = Vec::new();
        for round in 0..30 {
            if let Some(times) = put_off.turn() {
                assert_eq!(times as usize, tried.len());
                tried.push(round);
                put_off.fail(sample_label(), "the disk is full");
            }
        }
        assert_eq!(tried, [0, 1, 3, 7, 15, 25]);

        put_off.forget_drop();
        assert_eq!(put_off.turn(), Some(0));
    }

    /// A person can work in the project for hours.
    #[test]
    fn a_drop_that_only_had_to_wait_is_tried_in_each_round_but_after_the_others() {
        let mut put_off = PutOff::default();
        for times in 0..30 {
            assert_eq!(put_off.turn(), Some(times));
            put_off.wait(sample_label(), "a push goes on");
        }
        let says = |put_off: &PutOff, why| put_off.why().unwrap().ends_with(why);
        assert!(says(&put_off, "tries again: a push goes on"));
        // That is no reason for a long pause after the first failure.
        put_off.fail(sample_label(), "the disk is full");
        assert_eq!(put_off.turn(), Some(31));
        assert!(says(&put_off, "tries again: the disk is full"));
    }

    #[test]
    fn a_drop_for_the_issue_stays_put_off_while_the_issue_cannot_be_read() {
        let by_issue = sample_not_dropped().rule;
        assert!(matches!(by_issue.rule, CloseRule::IssueNotPlanned { .. }));
        for (rule, stays) in [(by_issue, true), (sample_label(), false)] {
            let mut put_off = PutOff::default();
            put_off.fail(rule.clone(), "the disk is full");
            put_off.may_be_asked_by_issue();
            assert_eq!(put_off.why().is_some(), stays, "{rule}");
            assert_eq!(put_off.asked.is_some(), stays, "{rule}");
        }
    }

    #[test]
    fn a_drop_that_somebody_else_asks_for_begins_anew() {
        let mut put_off = PutOff::default();
        for _ in 0..3 {
            put_off.fail(sample_label(), "the disk is full");
        }
        put_off.is_asked_by(&sample_label());
        assert_eq!(put_off.turn(), None, "it is the same one");

        let other = AppliedRule {
            by: Some("noor".to_owned()),
            ..sample_label()
        };
        put_off.is_asked_by(&other);
        assert_eq!(put_off.why(), None);
        assert_eq!(put_off.turn(), Some(0));

        // GitHub can say it only right before the drop.
        put_off.fail(sample_label(), "the disk is full");
        put_off.wait(other, "a push goes on");
        assert_eq!(put_off.turn(), Some(1));
    }
}
