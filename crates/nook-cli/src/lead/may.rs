//! `nook lead may`: what the lead may do without being asked.

use clap::{Args, ValueEnum};
use nook_client::unexpected;
use nook_core::project::lead_may::{FromIssues, LeadMay};
use nook_core::protocol::{Request, Response};

use super::Whose;
use crate::terminal::print;

/// Show or set what the lead may do without being asked. Both parts are off until you turn them on.
///
/// With `--issues suggest`, Nook tells the lead when an issue is new or has changed, and the lead
/// writes a list of tasks from which you choose. With `--issues add`, Nook adds the tasks of that
/// list itself, at most 5 that have not started. It never merges, approves, or drops.
///
/// Only a person can change this, and no agent. Turning a part off works at once.
#[derive(Debug, Args)]
pub struct MayArgs {
    /// What the lead does with issues that are new or have changed.
    #[arg(long, value_name = "WHAT")]
    issues: Option<Issues>,
    /// What the lead does about tasks that need you. This version of Nook only remembers it.
    #[arg(long, value_name = "WHAT")]
    needs_you: Option<NeedsYou>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Issues {
    /// It does nothing before you ask.
    Off,
    /// It suggests tasks, from which you choose.
    Suggest,
    /// It adds the tasks itself.
    Add,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum NeedsYou {
    /// It does nothing before you ask.
    Off,
    /// It deals with small things.
    SmallThings,
}

pub(super) fn run(mut whose: Whose, args: &MayArgs) -> anyhow::Result<()> {
    let request = Request::LetLead {
        lead: whose.lead.clone(),
        issues: args.issues.map(|issues| match issues {
            Issues::Off => FromIssues::Off,
            Issues::Suggest => FromIssues::Suggest,
            Issues::Add => FromIssues::Add,
        }),
        small_things: args.needs_you.map(|it| it == NeedsYou::SmallThings),
    };
    match whose.connection.request(&request)? {
        Response::LeadMay(may) => print(&says(&whose.shown().lead(), may)),
        other => Err(unexpected(other)),
    }
}

/// What a person reads who asks what `lead` may do.
fn says(lead: &str, may: LeadMay) -> String {
    let issues = match may.issues {
        FromIssues::Off => "off",
        FromIssues::Suggest => "suggest tasks",
        FromIssues::Add => "add tasks",
    };
    let needs_you = if may.small_things {
        "deal with small things (this version of Nook only remembers it)"
    } else {
        "off"
    };
    format!(
        "{lead} may, without being asked\nissues     {issues}\nneeds you  {needs_you}\n           never \
         merges, approves, or drops\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// docs/lead.md#what-it-may-do-without-being-asked
    #[test]
    fn a_person_reads_both_parts_as_they_are() {
        for (issues, small_things, first, second) in [
            (FromIssues::Off, false, "off", "off"),
            (FromIssues::Suggest, false, "suggest tasks", "off"),
            (
                FromIssues::Add,
                true,
                "add tasks",
                "deal with small things (this version of Nook only remembers it)",
            ),
        ] {
            let may = LeadMay {
                issues,
                small_things,
            };
            let expected = format!(
                "the lead of app may, without being asked\nissues     {first}\nneeds you  {second}\n\
                 \x20          never merges, approves, or drops\n"
            );
            assert_eq!(says("the lead of app", may), expected);
        }
    }
}
