use std::path::PathBuf;

use nook_client::Address;
use nook_client::ssh::Host;
use nook_core::paths::NookDir;
use nook_core::protocol::{ClearedLead, Lead, LeadChange, LeadState, LeadStatus, LeadTask};
use nook_core::task::{TaskId, TaskState};
use serde_json::json;

use super::{Shown, to_json};

fn here() -> Address {
    (&NookDir::new("/home/me/.nook")).into()
}

fn there() -> Address {
    let nook = NookDir::new("/home/me/.nook");
    Host::new("build", &nook).unwrap().into()
}

fn lead() -> Lead {
    Lead {
        conversation: 2,
        agent: "claude".to_owned(),
        branch: "main".to_owned(),
        commit: Some("0123456789abcdef".to_owned()),
        is_running: true,
        still_runs: None,
        said: Vec::new(),
        can_make_tasks: true,
        changes: Vec::new(),
        tasks: Vec::new(),
    }
}

fn task(id: u64) -> LeadTask {
    LeadTask {
        id: TaskId::new(id).unwrap(),
        project: "app".parse().unwrap(),
        label: "my app".to_owned(),
        title: format!("Title {id}"),
        state: TaskState::Queued,
    }
}

fn change(number: u32) -> LeadChange {
    LeadChange {
        number,
        paths: vec![format!("file{number}")],
        more_paths: 0,
        not_compared: None,
        repositories: Vec::new(),
        problems: Vec::new(),
        more_problems: 0,
        files: PathBuf::from(format!("/kept/{number}")),
    }
}

fn status() -> LeadStatus {
    LeadStatus {
        project: "app".parse().unwrap(),
        label: "my app".to_owned(),
        state: Some(LeadState::Waiting),
        lead: None,
        cleared: Vec::new(),
        error: None,
    }
}

#[test]
fn the_opening_says_what_the_lead_reads_and_how_to_leave_it() {
    let here = here();
    let shown = Shown::new(&here, "app");
    let mut lead = lead();
    lead.said = vec!["it begins\u{1b} anew".to_owned()];
    lead.changes = vec![change(1)];
    lead.tasks = vec![task(24)];
    let text = shown.opening(&lead);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(
        lines,
        [
            "the lead of app is the agent \"claude\", and changes nothing: what it writes is \
             taken away and kept",
            "it is given a copy of main at 0123456789ab to read, without what is not committed \
             and without other branches",
            "ask it for a task, and it adds one to the queue",
            lines[3],
            "Nook took away what the lead changed: file1; it is kept in /kept/1",
            "+ task 24 for my app · Title 24 · queued",
            "it gets every key but ctrl+g: ctrl+g q leaves it, and ctrl+g ctrl+g sends ctrl+g",
            "`nook lead` comes back to it",
        ]
    );
    assert!(lines[3].starts_with("it begins"), "{text}");
    assert!(!text.contains('\u{1b}'), "{text:?}");

    lead.can_make_tasks = false;
    let offer = "ask it for a task, and it adds one to the queue\n";
    assert_eq!(shown.opening(&lead), text.replace(offer, ""));

    lead.commit = None;
    let text = shown.opening(&lead);
    let says = "its copy of main is not complete now, and the next talk repairs that\n";
    assert!(text.contains(says), "{text}");
}

#[test]
fn after_a_session_the_user_reads_how_the_lead_is_now() {
    let here = here();
    let shown = Shown::new(&here, "app");
    let before = lead();
    let ended = || Lead {
        is_running: false,
        ..lead()
    };
    let left = || Lead {
        still_runs: Some("its process group 7 may still run".to_owned()),
        ..ended()
    };
    let other = Lead {
        conversation: 3,
        ..lead()
    };
    let failed = anyhow::anyhow!("no\nway").context("it broke");
    let cases = [
        (
            true,
            Ok(Some(lead())),
            "left the lead of app, which goes on; `nook lead` comes back to it\n",
        ),
        (
            true,
            Ok(Some(ended())),
            "left the lead of app; the program of the lead of app has ended, and `nook lead` starts \
             it again\n",
        ),
        (
            false,
            Ok(Some(lead())),
            "the session has ended, but the lead of app runs again; `nook lead` goes to it\n",
        ),
        (
            false,
            Ok(Some(ended())),
            "the session has ended; the program of the lead of app has ended, and `nook lead` \
             starts it again\n",
        ),
        (
            false,
            Ok(Some(left())),
            "the session has ended\nNook could not stop the program of the lead, and its process \
             group 7 may still run; `nook lead` tries that again, and starts the lead only once it \
             is over\n",
        ),
        (
            false,
            Ok(None),
            "the session has ended; the daemon has stopped\n",
        ),
        (
            false,
            Ok(Some(other)),
            "the session has ended; the conversation is over, and a new one has begun; \
             `nook lead log 2` prints the old one\n",
        ),
    ];
    for (is_detached, now, expected) in cases {
        assert_eq!(shown.parting(&before, is_detached, now), expected);
    }
    let text = shown.parting(&before, true, Err(failed));
    assert!(
        text.starts_with("left the lead of app; it broke: no"),
        "{text}"
    );
    assert_eq!(text.lines().count(), 1, "{text}");
}

#[test]
fn after_a_session_only_what_is_new_is_said() {
    let here = here();
    let shown = Shown::new(&here, "app");
    let with = |said: &[&str], changes: &[u32]| Lead {
        said: said.iter().map(|it| (*it).to_owned()).collect(),
        changes: changes.iter().map(|number| change(*number)).collect(),
        ..lead()
    };
    let before = with(&["old"], &[1, 2]);
    let now = with(&["old", "new"], &[1, 2, 3]);
    let text = shown.parting(&before, true, Ok(Some(now)));
    assert_eq!(
        text,
        "left the lead of app, which goes on; `nook lead` comes back to it\nnew\n\
         Nook took away what the lead changed: file3; it is kept in /kept/3\n"
    );
}

#[test]
fn after_a_session_each_new_task_is_named_however_many_there_are() {
    let there = there();
    let shown = Shown::new(&there, "app");
    let old = Lead {
        tasks: vec![task(4)],
        ..lead()
    };
    assert_eq!(shown.new_tasks(&old, Some(vec![task(4)])), "");
    let line = |id: u64| format!("+ task {id} for my app · Title {id} · queued\n");
    let lines: Vec<_> = (5..=16).map(line).collect();
    let now = Some((4..=16).map(task).collect());
    assert_eq!(shown.new_tasks(&old, now), lines.concat());
    assert_eq!(
        shown.new_tasks(&old, None),
        "Nook cannot say now which tasks the lead has made; `nook --host build status` lists all \
         tasks\n"
    );
}

#[test]
fn the_last_tasks_are_listed_and_the_others_are_counted() {
    let here = here();
    let shown = Shown::new(&here, "app");
    let listed = |count: u64| shown.tasks(&(1..=count).map(task).collect::<Vec<_>>());
    let line = |id: u64| format!("+ task {id} for my app · Title {id} · queued\n");
    let lines = |ids: std::ops::RangeInclusive<u64>| ids.map(line).collect::<Vec<_>>().concat();
    assert_eq!(listed(0), "");
    assert_eq!(listed(10), lines(1..=10));
    let earlier = "tasks that it made before these: 2; `nook lead status --json` has them\n";
    assert_eq!(listed(12), earlier.to_owned() + &lines(3..=12));
}

#[test]
fn the_last_changes_are_listed_and_the_others_are_counted() {
    let here = here();
    let shown = Shown::new(&here, "app");
    let listed = |count: u32| shown.changes(&(1..=count).map(change).collect::<Vec<_>>());
    let line = |number: u32| {
        format!(
            "Nook took away what the lead changed: file{number}; it is kept in /kept/{number}\n"
        )
    };
    assert_eq!(listed(0), "");
    assert_eq!(listed(3), [1, 2, 3].map(line).concat());
    let earlier = "2 earlier changes were taken away too; `nook lead status --json` has them\n";
    assert_eq!(
        listed(5),
        earlier.to_owned() + &[3, 4, 5].map(line).concat()
    );
}

#[test]
fn a_change_says_what_is_known_of_it_and_where_it_is_kept() {
    let (here, there) = (here(), there());
    let more = LeadChange {
        more_paths: 4,
        paths: vec!["a\u{1b}[2J".to_owned(), "b".to_owned()],
        ..change(1)
    };
    let text = Shown::new(&here, "app").change(&more);
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(
        text.ends_with(", b, 4 more; it is kept in /kept/1\n"),
        "{text}"
    );
    let unknown = LeadChange {
        not_compared: Some("its index is broken".to_owned()),
        repositories: vec![".git.kept".to_owned(), "a/.git.kept".to_owned()],
        ..change(1)
    };
    assert_eq!(
        Shown::new(&there, "app").change(&unknown),
        "Nook took away all that was in the copy, because nobody can tell what the lead changed: \
         its index is broken; it is kept in /kept/1 on build, and Git does not see .git.kept, \
         a/.git.kept there\n"
    );
    let closed = LeadChange {
        problems: vec!["It is\u{1b} closed.".to_owned(), "So is this.".to_owned()],
        more_problems: 7,
        ..change(1)
    };
    let text = Shown::new(&here, "app").change(&closed);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 4, "{text}");
    assert!(
        lines[1].starts_with("It is") && lines[1].ends_with(" closed."),
        "{text}"
    );
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert_eq!(lines[2], "So is this.");
    assert_eq!(lines[3], "There are 7 more problems of this kind.");
}

#[test]
fn a_change_where_claude_code_keeps_answers_can_be_of_the_person() {
    let here = here();
    for (path, can_be) in [
        // Git names a new directory and not what is in it.
        (".claude/", true),
        (".claude/settings.local.json", true),
        (".claude/settings.json", false),
        ("a/.claude/", false),
    ] {
        let changed = LeadChange {
            paths: vec!["a".to_owned(), path.to_owned()],
            problems: vec!["It is closed.".to_owned()],
            ..change(1)
        };
        let text = Shown::new(&here, "app").change(&changed);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), if can_be { 3 } else { 2 }, "{text}");
        let says = "So that change can be yours, and Claude Code asks again.";
        assert_eq!(lines[1].ends_with(says), can_be, "{text}");
        assert_eq!(lines.last(), Some(&"It is closed."), "{path}");
    }
}

#[test]
fn a_cleared_conversation_can_be_found_again() {
    let there = there();
    let cleared = ClearedLead {
        conversation: 2,
        said: vec!["it did not end".to_owned()],
        changes: vec![change(1)],
        tasks: vec![task(5)],
    };
    assert_eq!(
        Shown::new(&there, "app").cleared(&cleared),
        "cleared the conversation 2 with the lead of app; `nook --host build lead log 2` prints \
         it, and `nook --host build lead` begins a new one\nit did not end\n\
         Nook took away what the lead changed: file1; it is kept in /kept/1 on build\n\
         + task 5 for my app · Title 5 · queued\n"
    );
}

#[test]
fn the_conversations_are_listed_from_the_last_one() {
    let here = here();
    let shown = Shown::new(&here, "app");
    let mut status = status();
    assert_eq!(
        shown.conversations(&status),
        "nobody has talked with the lead of app yet; `nook lead` does\n"
    );
    status.cleared = vec![1, 2];
    let words = |text: String| -> Vec<String> {
        let lines = text.lines();
        lines
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    };
    assert_eq!(
        words(shown.conversations(&status)),
        ["2 is over", "1 is over"]
    );
    status.lead = Some(Lead {
        conversation: 3,
        ..lead()
    });
    for (state, word) in [
        (LeadState::Waiting, "3 waiting"),
        (LeadState::Answered, "3 answered"),
        (LeadState::Working, "3 working"),
        (LeadState::Asking, "3 needs you"),
    ] {
        status.state = Some(state);
        assert_eq!(
            words(shown.conversations(&status)),
            [word, "2 is over", "1 is over"]
        );
    }
}

#[test]
fn the_status_has_a_line_for_each_lead_and_what_it_said_below() {
    let here = here();
    let shown = Shown::new(&here, "");
    assert_eq!(
        shown.status(&[]),
        "there is no project, so there is no lead\n"
    );
    let talked = LeadStatus {
        lead: Some(Lead {
            said: vec!["it said".to_owned()],
            changes: vec![change(1)],
            tasks: vec![task(5)],
            ..lead()
        }),
        ..status()
    };
    let broken = LeadStatus {
        label: "api".to_owned(),
        state: None,
        error: Some("its record is broken".to_owned()),
        ..status()
    };
    let text = shown.status(&[talked, broken, status()]);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 6, "{text}");
    for (line, start, end) in [
        (
            0,
            "my app",
            "conversation 2: it is given a copy of main at 0123456789ab to read, without what is not committed and without other branches",
        ),
        (1, "  it said", "it said"),
        (2, "  Nook took away", "it is kept in /kept/1"),
        (3, "  + task 5 for my app", "queued"),
        (4, "api", "its record is broken"),
        (5, "my app", "no conversation"),
    ] {
        let line = lines[line];
        assert!(line.starts_with(start) && line.ends_with(end), "{line}");
    }
    assert!(lines[0].contains(" waiting "), "{text}");
    assert!(lines[4].contains(" unknown "), "{text}");

    let left = LeadStatus {
        lead: Some(Lead {
            is_running: false,
            still_runs: Some("its process group 7 may still run".to_owned()),
            ..lead()
        }),
        ..status()
    };
    let text = shown.status(&[left]);
    let says = "\n  Nook could not stop the program of the lead, and its process group 7 may still \
                run; ";
    assert!(text.contains(says), "{text}");
}

#[test]
fn the_json_has_every_field_of_a_lead() {
    let talked = LeadStatus {
        state: Some(LeadState::Answered),
        lead: Some(Lead {
            still_runs: Some("7 may still run".to_owned()),
            said: vec!["it said".to_owned()],
            changes: vec![change(1)],
            tasks: vec![task(24)],
            ..lead()
        }),
        cleared: vec![1],
        ..status()
    };
    let asks = LeadStatus {
        state: Some(LeadState::Asking),
        ..status()
    };
    let asks: serde_json::Value = serde_json::from_str(&to_json(&[asks]).unwrap()).unwrap();
    assert_eq!(asks["leads"][0]["state"], "asking");
    let broken = LeadStatus {
        state: None,
        error: Some("its record is broken".to_owned()),
        ..status()
    };
    let text = to_json(&[talked, broken]).unwrap();
    assert!(text.ends_with("}\n"), "{text}");
    let json_of: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        json_of,
        json!({"version": 2, "leads": [
            {
                "lead": "app", "label": "my app", "kind": "project", "state": "answered",
                "reads": ["app"], "conversation": 2, "agent": "claude", "branch": "main",
                "commit": "0123456789abcdef", "is_running": true,
                "still_runs": "7 may still run", "said": ["it said"],
                "changes": [{
                    "number": 1, "paths": ["file1"], "more_paths": 0, "not_compared": null,
                    "repositories": [], "problems": [], "more_problems": 0, "files": "/kept/1",
                }],
                "tasks": [{
                    "task": 24, "project": "app", "label": "my app", "title": "Title 24",
                    "state": "queued",
                }],
                "cleared": [1], "error": null,
            },
            {
                "lead": "app", "label": "my app", "kind": "project", "state": null,
                "reads": ["app"], "conversation": null, "agent": null, "branch": null,
                "commit": null, "is_running": false, "still_runs": null, "said": [], "changes": [],
                "tasks": [], "cleared": [],
                "error": "its record is broken",
            },
        ]})
    );
}
