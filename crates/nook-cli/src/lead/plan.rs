//! `nook lead plan`: a plan of several tasks that the lead has drafted, which the person sees in full
//! and agrees to or turns down.
//!
//! Only somebody at a terminal can agree. So there is no option for it, and a script that wants the
//! tasks takes the file and gives it to `nook run --file` under its own name.

use std::collections::BTreeSet;
use std::io::{self, IsTerminal};

use anyhow::bail;
use nook_client::text::{everything, one_line};
use nook_client::unexpected;
use nook_core::issue::Issue;
use nook_core::protocol::{LeadPlan, PlanState, Request, Response, tasks_in_words};
use nook_core::scheduler::{PlannedTask, RequestedTask};
use nook_core::task_file::TaskFile;

use super::Whose;
use crate::run::file::{ask, confirm, list, warn_of_closed};
use crate::run::said;
use crate::terminal::print;

/// Shows the plan with this `number`, or the first one that waits for the person, and asks whether to
/// create its tasks if that is possible. Without a terminal, prints only the file.
pub(super) fn run(
    mut whose: Whose,
    conversation: Option<u32>,
    number: Option<u32>,
) -> anyhow::Result<()> {
    let show = Request::ShowLeadPlan {
        lead: whose.lead.clone(),
        conversation,
        number,
    };
    let plan = plan_of(&mut whose, &show)?;
    let how = stands(&whose, &plan);
    if !io::stdout().is_terminal() {
        eprintln!("{how}");
        return print(&plan.toml);
    }
    let (number, lead) = (plan.number, whose.shown().lead());
    let head = format!("plan {number} of {lead} for {}", one_line(&plan.label));
    let text = everything(plan.toml.trim_end());
    print(&format!("{head}\n\n{text}\n\n"))?;
    let can_be_added = matches!(plan.state, PlanState::Open | PlanState::TurnedDown);
    if !can_be_added || !io::stdin().is_terminal() {
        return print(&format!("{how}\n"));
    }

    let tasks = TaskFile::parse(&plan.toml).tasks;
    let checked = check(&mut whose, &plan, &tasks, text.lines().count());
    let (issues, planned) = match checked {
        Ok(checked) => checked,
        // Without an answer it would wait for ever, before each later one.
        Err(error) if plan.state == PlanState::Open => {
            let error = one_line(&format!("{error:#}"));
            print(&format!("its tasks cannot be created now: {error}\n"))?;
            if ask("Turn the plan down?", false)? {
                return turn_down(&mut whose, &plan);
            }
            bail!("created no task; the plan still waits for you");
        }
        Err(error) => return Err(error),
    };
    print(&list(&tasks, &planned))?;
    if !confirm(planned.len())? {
        return turn_down(&mut whose, &plan);
    }
    // Something can have changed since the check, so everything is checked again.
    let created = add(&mut whose, &plan, issues, false)?;
    let named = tasks.iter().zip(&created);
    let lines = named.map(|(task, it)| said(&it.task, task.name.as_deref()) + "\n");
    print(&lines.collect::<String>())
}

/// Shows each issue that the `tasks` of `plan` name, whose text their agents get too, and how long all
/// of it is with the `lines` of the plan, because its beginning can be out of sight. Returns the issues,
/// and the tasks as they would be.
fn check(
    whose: &mut Whose,
    plan: &LeadPlan,
    tasks: &[PlannedTask],
    mut lines: usize,
) -> anyhow::Result<(Vec<Issue>, Vec<RequestedTask>)> {
    let mut issues = Vec::new();
    let numbers: BTreeSet<_> = tasks.iter().filter_map(|task| task.issue).collect();
    for number in numbers {
        let project = plan.project.clone();
        let request = Request::ReadIssue { project, number };
        let issue = match whose.connection.request(&request)? {
            Response::Issue(named) => named.issue.cleaned(),
            other => return Err(unexpected(other)),
        };
        let text = format!("issue #{number}, {}\n\n{}", issue.url, issue.text());
        let text = everything(&text);
        lines += text.lines().count();
        print(&format!("{text}\n\n"))?;
        issues.push(issue);
    }
    let what = if issues.is_empty() {
        "the plan has"
    } else {
        "the plan and its issues have"
    };
    print(&format!("{what} {lines} lines\n\n"))?;
    let planned = add(whose, plan, issues.clone(), true)?;
    warn_of_closed(tasks, &planned);
    for limit in planned.iter().filter_map(RequestedTask::limit) {
        eprintln!("warning: {}", one_line(&limit));
    }
    Ok((issues, planned))
}

fn turn_down(whose: &mut Whose, plan: &LeadPlan) -> anyhow::Result<()> {
    let turn_down = Request::TurnDownLeadPlan {
        lead: whose.lead.clone(),
        conversation: plan.conversation,
        number: plan.number,
    };
    let now = plan_of(whose, &turn_down)?;
    // Somebody else can have been there meanwhile.
    let next = if now.state == PlanState::TurnedDown {
        "created no task; tell the lead what to change, and it drafts another plan\n"
    } else {
        ""
    };
    print(&format!("{next}{}\n", stands(whose, &now)))
}

/// How the `plan` stands, with the command that shows it, or the one that counts instead.
fn stands(whose: &Whose, plan: &LeadPlan) -> String {
    let command = |number: u32| {
        let of = plan.conversation;
        let arguments = format!("plan {number} --conversation {of}");
        whose.shown().command(&arguments)
    };
    let again = command(plan.number);
    match &plan.state {
        PlanState::Open => {
            format!("no task of it is created yet; {again} asks you in a terminal")
        }
        PlanState::TurnedDown => {
            format!("you turned it down; {again} asks you again in a terminal")
        }
        PlanState::Replaced { by } => format!(
            "the lead has drafted another one since, which counts instead; {} shows it",
            command(*by)
        ),
        PlanState::Added { tasks } => format!("it was added as {}", tasks_in_words(tasks)),
    }
}

fn plan_of(whose: &mut Whose, request: &Request) -> anyhow::Result<LeadPlan> {
    match whose.connection.request(request)? {
        Response::LeadPlan(plan) => Ok(plan),
        other => Err(unexpected(other)),
    }
}

/// Creates the tasks of `plan`, whose issues the person has `read`, or lets the daemon only check them.
fn add(
    whose: &mut Whose,
    plan: &LeadPlan,
    read: Vec<Issue>,
    only_check: bool,
) -> anyhow::Result<Vec<RequestedTask>> {
    let request = Request::AddLeadPlan {
        lead: whose.lead.clone(),
        conversation: plan.conversation,
        number: plan.number,
        read,
        only_check,
    };
    match whose.connection.request(&request)? {
        Response::TasksRequested { tasks } => Ok(tasks),
        other => Err(unexpected(other)),
    }
}
