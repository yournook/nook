//! Nook merges a task by itself if the settings ask for it. Here a person holds it back from that,
//! or lets it go on.

use nook_client::merge_hold;
use nook_protocol::pull_request::HoldChange;
use nook_protocol::status::TaskReport;
use nook_protocol::task::Task;
use nook_words::say;

use super::{Plan, Question};
use crate::action::Do;
use crate::clean::one_line;

pub(super) fn hold(task: &Task) -> Question {
    let title = merge_hold::title(HoldChange::Hold, task.id);
    let question = Question::new(task, Do::HoldMerge, title, say!("Hold it back"));
    if let Some(too_late) = merge_hold::too_late(task) {
        let mut question = question.says(&[say!("If GitHub does not merge it, it waits for you.")]);
        question.warns.push(too_late.to_owned());
        return question;
    }
    question.says(&[say!(
        "It waits for you then. You can merge it, or let nook do it again."
    )])
}

pub(super) fn release(task: &Task) -> Question {
    let shown = task.merge_holds();
    let title = merge_hold::title(HoldChange::Release, task.id);
    let mut question = Question::new(task, Do::LetNookMerge, title, say!("Let nook merge it"));
    question.says.push(merge_hold::before_release().to_owned());
    let reasons = merge_hold::reasons(&shown);
    question.says.extend(reasons.iter().map(|it| one_line(it)));
    question.says.push(merge_hold::after_release().to_owned());
    question.plan = Plan::Release(shown);
    question
}

pub(super) fn said(change: HoldChange, task: &TaskReport) -> String {
    one_line(&merge_hold::said(change, task).text)
}
