use std::time::Duration;

use nook_client::clock::{Now, TimeZone};
use nook_core::protocol::{Lead, LeadDid, LeadKey, Response};
use nook_core::ui_settings::Keys;

use super::{lines, news};
use crate::app::App;
use crate::doc::LineKind;
use crate::fixtures::*;
use crate::lead_talk::{Asked, Over, Phase};
use crate::machine::Machine;
use crate::theme::Scheme;

const SIZE: (u16, u16) = (80, 24);

fn talking(of: LeadKey, lead: Lead) -> App {
    let mut app = grouped(Scheme::Plain);
    talk_to_lead(&mut app, of, SIZE, (lead, ""));
    app
}

fn texts(app: &App, machine: &Machine) -> Vec<String> {
    let lines = lines(open_lead(app), machine, &Keys::default(), true, clock()).into_iter();
    lines.map(|(_, text)| text).collect()
}

/// It is 08:00 where the user is.
fn clock() -> Now<'static> {
    static UTC: TimeZone = TimeZone::UTC;
    Now {
        at: now(),
        zone: &UTC,
    }
}

/// So many minutes ago.
fn done(minutes: u64, text: &str, is_new: bool) -> LeadDid {
    LeadDid {
        at: now() - Duration::from_mins(minutes),
        text: text.to_owned(),
        is_new,
    }
}

/// docs/terminal-ui/lead.md
#[test]
fn what_the_lead_did_by_itself_has_its_time_and_what_is_new_stays_so_until_they_come_again() {
    let did = |is_new| Lead {
        did: vec![
            done(3, "+ task 7", false),
            done(2, "+ task 8", is_new),
            done(1, "left out #9:\nit is not clear", is_new),
        ],
        ..lead_of_projects(&["app"])
    };
    let mut app = talking(of_project("app"), did(true));
    let here = Machine::default();
    let expected = [
        "The lead did this by itself since you looked last:",
        "07:59  left out #9: it is not clear",
        "07:58  + task 8",
        "",
        "It did this by itself before:",
        "07:57  + task 7",
        "",
    ];
    assert_eq!(texts(&app, &here)[..7], expected);
    let newest = Some(("07:59  left out #9: it is not clear".to_owned(), 2));
    assert_eq!(news(open_lead(&app), &here, clock()), newest);

    // The daemon counts them as seen as soon as somebody is there.
    later(&mut app);
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(did(false))));
    assert_eq!(texts(&app, &here)[..7], expected);
    assert_eq!(news(open_lead(&app), &here, clock()), newest);
    let app = talking(of_project("app"), did(false));
    assert_eq!(news(open_lead(&app), &here, clock()), None);
    assert_eq!(texts(&app, &here)[0], "It did this by itself before:");
}

/// Everything that a lead can have to say.
fn all() -> Lead {
    Lead {
        said: vec!["A new conversation has begun.".to_owned()],
        plans: vec!["Plan 1 waits.".to_owned(), "Plan 2 waits.".to_owned()],
        still_runs: Some("a process of it still runs".to_owned()),
        changes: vec![
            taken_away(1, "app", "first.rs"),
            taken_away(2, "app", "second.rs"),
        ],
        tasks: vec![made(7, "app", "One"), made(8, "app", "Two")],
        ..lead_of_projects(&["app"])
    }
}

#[test]
fn the_notes_have_all_that_the_command_line_says_with_the_newest_first() {
    let app = talking(of_project("app"), all());
    let here = Machine::default();
    let change = |number: u32, file: &str| {
        format!(
            "Nook took away what the lead changed: {file}; it is kept in \
             /home/dev/.nook/leads/changes/{number}"
        )
    };
    assert_eq!(
        texts(&app, &here),
        [
            "A new conversation has begun.",
            "",
            "Plan 1 waits.",
            "Plan 2 waits.",
            "",
            "Nook could not stop the program of the lead, and a process of it still runs. The next \
             start tries that again, and starts the lead only once it is over.",
            "",
            &change(2, "second.rs"),
            &change(1, "first.rs"),
            "",
            "+ task 8 for app · Two · queued",
            "+ task 7 for app · One · queued",
            "",
            "This is conversation 1, with claude.",
            "It reads app: main at 1f0c2a9b8d7e",
            "",
            "The lead is given a copy of each project to read, without what is not committed and \
             without other branches. What it changes there is taken away, kept, and shown here.",
            "",
            "In the directory of the project, `nook lead list` lists its conversations.",
        ]
    );
}

#[test]
fn a_copy_says_why_it_is_behind_or_cannot_be_read() {
    let mut lead = lead_of_projects(&["app", "api"]);
    lead.copies[0].why = Some("The remote could not be reached.".to_owned());
    lead.copies[1].commit = None;
    lead.copies[1].why = Some("The lead cannot read it now: it is gone.".to_owned());
    let app = talking(of_group("shop"), lead);
    let all = texts(&app, &Machine::default()).join("\n");
    let expected = "It reads app: main at 1f0c2a9b8d7e\nThe remote could not be reached.\n\
                    It cannot read api now.\nThe lead cannot read it now: it is gone.";
    assert!(all.contains(expected), "{all}");
}

#[test]
fn on_another_machine_the_commands_and_the_paths_are_those_of_it() {
    let mut app = talking(of_group("shop"), all());
    let there = machine("dev@build");
    tell_lead(
        &mut app,
        crate::session::What::Message(Response::SessionEnded),
    );
    let all = texts(&app, &there).join("\n");
    assert!(all.contains("changes/2 on dev@build"), "{all}");
    let command = "nook --host dev@build lead --group shop log 1";
    assert!(all.contains(command), "{all}");
}

/// Whoever got the error from the daemon has written it so already.
#[test]
fn the_reason_of_a_refusal_names_the_other_machine_only_once() {
    let mut app = grouped(Scheme::Plain);
    app.asks.clear();
    app.open_lead(of_project("app"));
    let why = "app is stopped; `nook --host dev@build project start` starts it";
    answer_lead(&mut app, Asked::Start, Err(why));
    let all = texts(&app, &machine("dev@build")).join("\n");
    let expected = "App is stopped; `nook --host dev@build project start` starts it";
    assert!(all.contains(expected), "{all}");
}

#[test]
fn the_news_is_what_matters_most_and_counts_the_rest() {
    let here = Machine::default();
    let of = |app: &App| news(open_lead(app), &here, clock());
    let plain = talking(of_project("app"), lead_of_projects(&["app"]));
    assert_eq!(of(&plain), None);

    let mut app = talking(of_project("app"), all());
    let runs = "a process of it still runs".to_owned();
    assert_eq!(of(&app), Some((runs, 6)));

    let mut changed = all();
    changed.still_runs = None;
    let quiet = Lead {
        changes: Vec::new(),
        ..changed.clone()
    };
    let changed = talking(of_project("app"), changed);
    let (newest, count) = of(&changed).unwrap();
    assert!(newest.contains("second.rs"), "{newest}");
    assert_eq!(count, 5);
    let quiet = talking(of_project("app"), quiet);
    assert_eq!(of(&quiet), Some(("Plan 2 waits.".to_owned(), 3)));

    later(&mut app);
    answer_lead(&mut app, Asked::Show, Err("no\nanswer"));
    assert_eq!(of(&app), Some(("no answer".to_owned(), 7)));
    let first = lines(open_lead(&app), &here, &Keys::default(), true, clock()).remove(0);
    let why = "The daemon cannot say how the lead stands: no answer";
    assert_eq!(first, (LineKind::Failure, why.to_owned()));
}

#[test]
fn a_conversation_that_was_cleared_is_said_to_be_in_the_list_if_there_is_a_board() {
    let mut app = talking(of_project("app"), all());
    press_keys(&mut app, "c");
    app.lead.as_mut().unwrap().phase = Phase::Over(Over::Cleared(Box::new(cleared(1))));
    let texts = |has_board| {
        let lines = lines(
            open_lead(&app),
            &Machine::default(),
            &Keys::default(),
            has_board,
            clock(),
        );
        let all: Vec<_> = lines.into_iter().map(|(_, text)| text).collect();
        all.join("\n")
    };
    let there = texts(true);
    assert!(there.contains("On the board of app, v lists it"), "{there}");
    assert!(!there.contains("log 1"), "{there}");
    let gone = texts(false);
    let why = "app is not in Nook anymore. What was on its screen is kept in the directory of Nook, \
               in leads/projects/app/conversations/1.";
    assert!(gone.contains(why), "{gone}");
    assert!(
        !gone.contains("log 1") && !gone.contains("v lists"),
        "{gone}"
    );
}
