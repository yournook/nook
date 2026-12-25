//! `nook issue agree`: read the text of an issue that somebody else wrote, and agree to it.

use std::io;

use clap::Args;
use nook_client::text::{everything, one_line};
use nook_client::{self as client, Address};
use nook_core::issue::agreement::{Agreement, AgreementPlan};
use nook_core::protocol::{Request, Response};

use crate::{Here, host, terminal};

/// Read the text of an issue of somebody else, and agree to it.
///
/// Anyone can write an issue in a public repository, and the agent does what it says. So
/// the label makes no task of an issue whose author is no owner, member, or collaborator
/// of the repository until you agree to its text.
///
/// Prints what the agent would get, with every character that a terminal does not show
/// written out, such as \u{200b}, and asks. Only `y` or `yes` agrees, and only to the
/// text that was printed. If the title or the text changes on GitHub afterwards, the
/// issue waits again. The agent never gets the comments.
#[derive(Debug, Clone, Copy, Args)]
pub struct AgreeArgs {
    /// The number of the issue.
    number: u64,
}

pub fn agree(daemon: &Address, args: AgreeArgs) -> anyhow::Result<()> {
    let AgreeArgs { number } = args;
    let mut here = Here::open(daemon)?;
    let project = here.name();
    let plan = Request::PlanAgreement { project, number };
    let plan = match here.connection.request(&plan)? {
        Response::AgreementPlan(plan) => *plan,
        other => return Err(client::unexpected(other)),
    };
    terminal::print(&shown(daemon, &plan))?;
    if plan.agreement.is_enough() {
        return Ok(());
    }
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
        return terminal::print(&format!(
            "You did not agree, so issue #{number} gets no task.\n"
        ));
    }
    let agreed = Request::AgreeToIssue {
        project: here.name(),
        issue: plan.issue,
    };
    match here.connection.request(&agreed)? {
        Response::AgreementRecorded => terminal::print(&agreed_to(daemon, number)),
        other => Err(client::unexpected(other)),
    }
}

fn agreed_to(daemon: &Address, number: u64) -> String {
    let sync = host::command_for(daemon, "issue sync");
    format!(
        "Agreed to this text of issue #{number}. If the issue has the label, it gets a task when \
         Nook reads the issues next, or now with `{sync}`.\n"
    )
}

/// The text with a line at the left, so that nothing in it looks like what Nook says, and
/// then the question, or why there is none.
fn shown(daemon: &Address, plan: &AgreementPlan) -> String {
    let AgreementPlan { issue, author, .. } = plan;
    let machine = match daemon {
        Address::Local(_) => "your computer".to_owned(),
        Address::Ssh(host) => one_line(&host.to_string()),
    };
    let author = one_line(author);
    let text = everything(&issue.text());
    let quoted = format!("│ {}", text.replace('\n', "\n│ "));
    let end = match plan.agreement {
        Agreement::NotNeeded => {
            format!("{author} is a member of the repository, so nobody has to agree.\n")
        }
        Agreement::Given => "You have agreed to this text already.\n".to_owned(),
        Agreement::Missing => question(&author, &text, &machine),
        Agreement::Outdated => {
            let question = question(&author, &text, &machine);
            format!("You agreed to another text before.\n{question}")
        }
    };
    format!(
        "issue #{} by {author}: {}\n\n{quoted}\n\n{end}",
        issue.number,
        one_line(&issue.url)
    )
}

/// Says how long the text is, because its beginning may have left the screen.
fn question(author: &str, text: &str, machine: &str) -> String {
    let count = text.split('\n').count();
    let lines = if count == 1 { "line" } else { "lines" };
    format!(
        "{author} is no member of the repository. An agent would do what this text of {count} \
         {lines} says, on {machine}.\nAgree to it? [y/N] "
    )
}

#[cfg(test)]
mod tests {
    use nook_client::ssh::Host;
    use nook_core::paths::NookDir;

    use nook_core::issue::Issue;
    use nook_core::issue::agreement::{Agreement, AgreementPlan};

    use super::{agreed_to, shown};

    #[test]
    fn the_question_names_the_machine_on_which_the_agent_works() {
        let nook = NookDir::new("/home/me/.nook");
        let build = Host::new("build", &nook).expect("the name is valid");
        let mut plan = AgreementPlan {
            issue: Issue {
                number: 53,
                url: "https://github.com/octo/app/issues/53".to_owned(),
                title: "Fix it".to_owned(),
                body: String::new(),
            },
            author: "mallory".to_owned(),
            agreement: Agreement::Missing,
            agreed_before: None,
        };
        let here = shown(&(&nook).into(), &plan);
        assert!(here.contains(" says, on your computer.\n"), "{here}");
        let build = build.into();
        let there = shown(&build, &plan);
        assert!(there.contains(" says, on build.\n"), "{there}");
        assert!(!there.contains("You agreed"), "{there}");

        plan.agreement = Agreement::Outdated;
        let again = shown(&build, &plan);
        let expected = "You agreed to another text before.\nmallory is no member";
        assert!(again.contains(expected), "{again}");
        assert!(again.contains(" says, on build.\n"), "{again}");
    }

    #[test]
    fn the_command_that_reads_the_issues_now_is_for_the_same_machine() {
        let nook = NookDir::new("/home/me/.nook");
        let here = agreed_to(&(&nook).into(), 53);
        assert!(here.ends_with("or now with `nook issue sync`.\n"), "{here}");
        let build = Host::new("build", &nook).expect("the name is valid");
        let there = agreed_to(&build.into(), 53);
        let expected = "or now with `nook --host build issue sync`.\n";
        assert!(there.ends_with(expected), "{there}");
    }
}
