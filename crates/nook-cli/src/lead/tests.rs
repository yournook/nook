use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, UNIX_EPOCH};

use nook_client::Address;
use nook_client::clock::{Now, TimeZone};
use nook_client::ssh::Host;
use nook_core::paths::NookDir;
use nook_core::project::lead_may::{FromIssues, LeadMay};
use nook_core::protocol::{
    ClearedLead, Lead, LeadChange, LeadCopy, LeadDid, LeadKey, LeadState, LeadStatus, LeadTask,
};
use nook_core::reach::Reached;
use nook_core::task::{TaskId, TaskState};
use serde_json::json;

use super::{Made, Shown, is_plain, refusal, to_json};

static APP: LazyLock<LeadKey> = LazyLock::new(|| LeadKey::Project("app".parse().unwrap()));

static SHOP: LazyLock<LeadKey> = LazyLock::new(|| LeadKey::Group("group-k3x9".parse().unwrap()));

/// The lead of the project `app`.
fn of_app(daemon: &Address) -> Shown<'_> {
    Shown::new(daemon, &APP, "app", noon())
}

/// It is 12:00 where the person is.
fn noon() -> Now<'static> {
    static UTC: TimeZone = TimeZone::UTC;
    Now {
        at: UNIX_EPOCH + Duration::from_hours(12),
        zone: &UTC,
    }
}

/// What a lead did by itself so many minutes ago.
fn did(minutes: u64, text: &str, is_new: bool) -> LeadDid {
    LeadDid {
        at: noon().at - Duration::from_mins(minutes),
        text: text.to_owned(),
        is_new,
    }
}

fn status_of(daemon: &Address, leads: &[LeadStatus]) -> String {
    super::status(daemon, leads, noon())
}

/// The lead of the group `shop`.
fn of_shop(daemon: &Address) -> Shown<'_> {
    Shown::new(daemon, &SHOP, "shop", noon())
}

fn here() -> Address {
    (&NookDir::new("/home/me/.nook")).into()
}

fn there() -> Address {
    let nook = NookDir::new("/home/me/.nook");
    Host::new("build", &nook).unwrap().into()
}

fn copy(name: &str) -> LeadCopy {
    LeadCopy {
        project: name.parse().unwrap(),
        label: format!("my {name}"),
        branch: "main".to_owned(),
        commit: Some("0123456789abcdef".to_owned()),
        why: None,
    }
}

/// The copy of a project that cannot be read.
fn missing(name: &str) -> LeadCopy {
    LeadCopy {
        branch: String::new(),
        commit: None,
        why: Some("The lead cannot read it now: it is gone.".to_owned()),
        ..copy(name)
    }
}

fn lead() -> Lead {
    Lead {
        conversation: 2,
        agent: "claude".to_owned(),
        copies: vec![copy("app")],
        is_running: true,
        still_runs: None,
        said: Vec::new(),
        plans: Vec::new(),
        can_make_tasks: true,
        changes: Vec::new(),
        tasks: Vec::new(),
        may: LeadMay::default(),
        did: Vec::new(),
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
        label: Some("my app".to_owned()),
        paths: vec![format!("file{number}")],
        more_paths: 0,
        not_compared: None,
        repositories: Vec::new(),
        problems: Vec::new(),
        more_problems: 0,
        files: PathBuf::from(format!("/kept/{number}")),
    }
}

fn reads(name: &str) -> Reached {
    Reached {
        name: name.parse().unwrap(),
        label: format!("my {name}"),
    }
}

fn status() -> LeadStatus {
    LeadStatus {
        of: APP.clone(),
        label: "my app".to_owned(),
        reads: vec![reads("app")],
        state: Some(LeadState::Waiting),
        lead: None,
        plans: Vec::new(),
        cleared: Vec::new(),
        ends: Vec::new(),
        error: None,
    }
}

#[test]
fn the_opening_says_what_the_lead_reads_and_how_to_leave_it() {
    let here = here();
    let shown = of_app(&here);
    let mut lead = lead();
    lead.said = vec!["it begins\u{1b} anew".to_owned()];
    lead.plans = vec!["plan 1 waits".to_owned()];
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
            "ask it for a task, and it adds one to the queue; it drafts several for you to agree to",
            lines[3],
            "plan 1 waits",
            "Nook took away what the lead changed: file1; it is kept in /kept/1",
            "+ task 24 for my app · Title 24 · queued",
            "it gets every key but ctrl+g: ctrl+g q leaves it, and ctrl+g ctrl+g sends ctrl+g",
            "`nook lead` comes back to it",
        ]
    );
    assert!(lines[3].starts_with("it begins"), "{text}");
    assert!(!text.contains('\u{1b}'), "{text:?}");

    lead.can_make_tasks = false;
    let offer = "ask it for a task, and it adds one to the queue; it drafts several for you to agree \
                 to\n";
    assert_eq!(shown.opening(&lead), text.replace(offer, ""));

    lead.copies[0].commit = None;
    let text = shown.opening(&lead);
    let says = "its copy of main is not complete now, and the next talk repairs that\n";
    assert!(text.contains(says), "{text}");
}

#[test]
fn the_opening_of_the_lead_of_a_group_has_a_line_for_each_project() {
    let here = here();
    let lead = Lead {
        copies: vec![copy("app"), missing("api")],
        said: vec!["my api: The lead cannot read it now: it is gone.".to_owned()],
        ..lead()
    };
    let text = of_shop(&here).opening(&lead);
    assert_eq!(
        text.lines().collect::<Vec<_>>(),
        [
            "the lead of shop is the agent \"claude\", and changes nothing: what it writes is \
             taken away and kept",
            "it is given a copy of each project to read, without what is not committed and \
             without other branches",
            "my app: main at 0123456789ab",
            "my api: cannot be read now",
            "ask it for a task, and it adds one to the queue; it drafts several for you to agree to",
            "my api: The lead cannot read it now: it is gone.",
            "it gets every key but ctrl+g: ctrl+g q leaves it, and ctrl+g ctrl+g sends ctrl+g",
            "`nook lead --group shop` comes back to it",
        ]
    );
}

/// The commands that a person reads have to work in every shell.
#[test]
fn a_command_for_the_lead_of_a_group_names_the_group() {
    let (here, there) = (here(), there());
    let status = LeadStatus {
        of: SHOP.clone(),
        cleared: vec![1],
        ends: Vec::new(),
        ..status()
    };
    let none = LeadStatus {
        cleared: Vec::new(),
        ends: Vec::new(),
        ..status
    };
    assert_eq!(
        of_shop(&there).conversations(&none),
        "nobody has talked with the lead of shop yet; `nook --host build lead --group shop` does\n"
    );
    assert_eq!(
        Shown::new(&here, &SHOP, "my shop", noon()).command("log 2"),
        "`nook lead --group group-k3x9 log 2`"
    );
    for (name, expected) in [
        ("shop", true),
        ("Shop-2_a.b", true),
        ("2", true),
        ("-shop", false),
        ("my shop", false),
        ("shop;", false),
        ("店", false),
        ("", false),
    ] {
        assert_eq!(is_plain(name), expected, "{name:?}");
    }
}

#[test]
fn what_is_no_command_says_how_to_name_a_project_or_a_group() {
    let words = |words: &[&str]| words.iter().map(|it| (*it).to_owned()).collect::<Vec<_>>();
    let both = "a lead is that of a project or of a group, not of both; leave out either \"app\" or \
                `--group`";
    assert_eq!(refusal(Some("shop"), &words(&["app"])), both);
    assert_eq!(refusal(None, &words(&["app", "--group", "shop"])), both);
    assert_eq!(refusal(None, &words(&["app", "--group=shop"])), both);
    assert_eq!(
        refusal(None, &words(&["app", "--groups"])),
        "`nook lead` has no command \"app\"; for the lead of a project, run it in the directory of \
         the project, and for that of a group, name the group with `--group`"
    );
}

#[test]
fn after_a_session_the_user_reads_how_the_lead_is_now() {
    let here = here();
    let shown = of_app(&here);
    let before = lead();
    let ended = || Lead {
        is_running: false,
        ..lead()
    };
    let left = || Lead {
        still_runs: Some("its process group 7 may still run".to_owned()),
        ..ended()
    };
    // A plan of the conversation that is over can still wait.
    let other = Lead {
        conversation: 3,
        plans: vec!["a plan\nwaits".to_owned()],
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
             `nook lead log 2` prints the old one\na plan waits\n",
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

/// docs/lead.md#what-it-may-do-without-being-asked
#[test]
fn what_the_lead_may_do_and_did_by_itself_is_said_with_its_time() {
    let here = here();
    let shown = of_app(&here);
    let quiet = shown.opening(&lead());
    assert!(!quiet.contains("being asked") && !quiet.contains("by itself"));
    let before = Lead {
        may: LeadMay {
            issues: FromIssues::Add,
            small_things: true,
        },
        did: vec![did(9, "+ task 5", false), did(8, "+ task\n6", true)],
        ..lead()
    };
    let text = shown.opening(&before);
    let says = "\nwithout being asked, it adds tasks from issues and deals with small things; \
                `nook lead may` shows and changes that\n";
    assert!(text.contains(says), "{text}");
    let says = "\nit did this by itself since somebody looked last:\n11:52  + task 6\nit gets";
    assert!(text.contains(says), "{text}");

    // They have read the others already.
    let mut now = before.clone();
    now.did = vec![
        did(9, "+ task 5", false),
        did(8, "+ task\n6", false),
        did(7, "+ task\n6", true),
        did(7, "left out #9: why", true),
    ];
    let text = shown.parting(&before, true, Ok(Some(now)));
    let says = "comes back to it\n11:53  + task 6\n11:53  left out #9: why\n";
    assert!(text.ends_with(says), "{text}");

    let mut many = status();
    many.lead = Some(Lead {
        did: (1..=11).rev().map(|it| did(it, "+ task", false)).collect(),
        ..lead()
    });
    let text = status_of(&here, &[many]);
    let times: Vec<_> = { text.lines() }
        .filter_map(|line| line.strip_suffix("  + task"))
        .collect();
    assert_eq!(times.len(), 10, "{text}");
    assert_eq!((times[0], times[9]), ("  11:50", "  11:59"));
}

#[test]
fn after_a_session_only_what_is_new_is_said() {
    let here = here();
    let shown = of_app(&here);
    let with = |said: &[&str], changes: &[u32]| Lead {
        said: said.iter().map(|it| (*it).to_owned()).collect(),
        plans: said.iter().map(|it| format!("{it} plan")).collect(),
        changes: changes.iter().map(|number| change(*number)).collect(),
        ..lead()
    };
    let before = with(&["old"], &[1, 2]);
    let now = with(&["old", "new"], &[1, 2, 3]);
    let text = shown.parting(&before, true, Ok(Some(now)));
    assert_eq!(
        text,
        "left the lead of app, which goes on; `nook lead` comes back to it\nnew\nnew plan\n\
         Nook took away what the lead changed: file3; it is kept in /kept/3\n"
    );
}

#[test]
fn after_a_session_each_new_task_is_named_however_many_there_are() {
    let there = there();
    let shown = of_app(&there);
    let old = Lead {
        tasks: vec![task(4)],
        ..lead()
    };
    let made = |tasks| {
        let unread = Vec::new();
        Some(Made { tasks, unread })
    };
    assert_eq!(shown.new_tasks(&old, made(vec![task(4)])), "");
    let line = |id: u64| format!("+ task {id} for my app · Title {id} · queued\n");
    let lines: Vec<_> = (5..=16).map(line).collect();
    let now = made((4..=16).map(task).collect());
    assert_eq!(shown.new_tasks(&old, now), lines.concat());
    // That of another project of a group can have the same number.
    let other = LeadTask {
        project: "api".parse().unwrap(),
        label: "my api".to_owned(),
        ..task(4)
    };
    assert_eq!(
        shown.new_tasks(&old, made(vec![task(4), other])),
        "+ task 4 for my api · Title 4 · queued\n"
    );
    // One that cannot be read hides those of no other project.
    let partly = Made {
        tasks: vec![task(5)],
        unread: vec!["api: no\ndisk".to_owned()],
    };
    let says = "Nook cannot say now which tasks the lead has made for api: no disk\n";
    assert_eq!(shown.new_tasks(&old, Some(partly)), line(5) + says);
    assert_eq!(
        shown.new_tasks(&old, None),
        "Nook cannot say now which tasks the lead has made; `nook --host build status` lists all \
         tasks\n"
    );
}

#[test]
fn the_last_tasks_are_listed_and_the_others_are_counted() {
    let here = here();
    let shown = of_app(&here);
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
    let shown = of_app(&here);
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
    let text = of_app(&here).change(&more);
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
        of_app(&there).change(&unknown),
        "Nook took away all that was in the copy, because nobody can tell what the lead changed: \
         its index is broken; it is kept in /kept/1 on build, and Git does not see .git.kept, \
         a/.git.kept there\n"
    );
    let closed = LeadChange {
        problems: vec!["It is\u{1b} closed.".to_owned(), "So is this.".to_owned()],
        more_problems: 7,
        ..change(1)
    };
    let text = of_app(&here).change(&closed);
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
fn a_change_of_the_lead_of_a_group_says_in_which_project_it_was() {
    let here = here();
    let beside = LeadChange {
        label: None,
        paths: vec![".claude/".to_owned()],
        ..change(1)
    };
    let unknown = |change: LeadChange| LeadChange {
        not_compared: Some("it is broken".to_owned()),
        ..change
    };
    for (change, says) in [
        (change(1), "what the lead changed in my app: file1; it"),
        (
            beside.clone(),
            "what the lead wrote beside the copies: .claude/; it",
        ),
        (
            unknown(change(1)),
            "all that was in the copy of my app, because nobody can tell what the lead changed: it \
             is broken; it",
        ),
        (
            unknown(beside.clone()),
            "all that was beside the copies, because nobody can tell what the lead changed: it is \
             broken; it",
        ),
    ] {
        let text = of_shop(&here).change(&change);
        let says = format!("Nook took away {says} is kept in /kept/1\n");
        assert!(text.starts_with(&says), "{text}");
    }
    // The program works there, so that is where Claude Code keeps them.
    let text = of_shop(&here).change(&beside);
    assert!(text.contains("that change can be yours"), "{text}");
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
        let text = of_app(&here).change(&changed);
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
        did: vec![did(9, "+ task 5", false)],
    };
    assert_eq!(
        of_app(&there).cleared(&cleared),
        "cleared the conversation 2 with the lead of app; `nook --host build lead log 2` prints \
         it, and `nook --host build lead` begins a new one\nit did not end\n\
         11:51  + task 5\n\
         Nook took away what the lead changed: file1; it is kept in /kept/1 on build\n\
         + task 5 for my app · Title 5 · queued\n"
    );
}

#[test]
fn the_conversations_are_listed_from_the_last_one() {
    let here = here();
    let shown = of_app(&here);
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
    assert_eq!(
        status_of(&here, &[]),
        "there is no project, so there is no lead\n"
    );
    let talked = LeadStatus {
        lead: Some(Lead {
            said: vec!["it said".to_owned()],
            plans: vec!["plan 2 waits".to_owned()],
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
    // Its conversation is over, and what it drafted there still waits.
    let over = LeadStatus {
        plans: vec!["plan 1\nwaits".to_owned()],
        ..status()
    };
    let text = status_of(&here, &[talked, broken, over]);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 8, "{text}");
    for (line, start, end) in [
        (
            0,
            "my app",
            "conversation 2: it is given a copy of main at 0123456789ab to read, without what is not committed and without other branches",
        ),
        (1, "  it said", "it said"),
        (2, "  plan 2 waits", "plan 2 waits"),
        (3, "  Nook took away", "it is kept in /kept/1"),
        (4, "  + task 5 for my app", "queued"),
        (5, "api", "its record is broken"),
        (6, "my app", "no conversation"),
        (7, "  plan 1 waits", "plan 1 waits"),
    ] {
        let line = lines[line];
        assert!(line.starts_with(start) && line.ends_with(end), "{line}");
    }
    assert!(lines[0].contains(" waiting "), "{text}");
    assert!(lines[5].contains(" unknown "), "{text}");

    let left = LeadStatus {
        lead: Some(Lead {
            is_running: false,
            still_runs: Some("its process group 7 may still run".to_owned()),
            ..lead()
        }),
        ..status()
    };
    let text = status_of(&here, &[left]);
    let says = "\n  Nook could not stop the program of the lead, and its process group 7 may still \
                run; ";
    assert!(text.contains(says), "{text}");
}

#[test]
fn the_status_tells_a_group_from_a_project_and_names_what_its_lead_reads() {
    let shop = LeadStatus {
        of: SHOP.clone(),
        label: "app".to_owned(),
        lead: Some(Lead {
            copies: vec![copy("app"), missing("api")],
            changes: (1..=4).map(change).collect(),
            ..lead()
        }),
        ..status()
    };
    let text = status_of(&here(), &[status(), shop]);
    let lines: Vec<_> = text.lines().collect();
    assert!(lines[0].starts_with("my app "), "{text}");
    assert!(lines[1].starts_with("app (group) "), "{text}");
    let reads = "it is given a copy of each project to read, without what is not committed and \
                 without other branches";
    assert!(lines[1].ends_with(reads), "{text}");
    assert_eq!(
        lines[2..4],
        [
            "  my app: main at 0123456789ab",
            "  my api: cannot be read now"
        ]
    );
    assert!(
        lines[4].contains("`nook lead --group app status --json`"),
        "{text}"
    );
}

#[test]
fn the_json_has_every_field_of_a_lead() {
    let talked = LeadStatus {
        state: Some(LeadState::Answered),
        lead: Some(Lead {
            still_runs: Some("7 may still run".to_owned()),
            said: vec!["it said".to_owned()],
            plans: vec!["plan 2 waits".to_owned()],
            changes: vec![change(1)],
            tasks: vec![task(24)],
            did: vec![did(720, "+ task 24", true)],
            ..lead()
        }),
        cleared: vec![1],
        ends: Vec::new(),
        ..status()
    };
    let asks = LeadStatus {
        state: Some(LeadState::Asking),
        plans: vec!["plan 1 waits".to_owned()],
        ..status()
    };
    let asks: serde_json::Value = serde_json::from_str(&to_json(&[asks]).unwrap()).unwrap();
    assert_eq!(asks["leads"][0]["state"], "asking");
    assert_eq!(asks["leads"][0]["said"], json!(["plan 1 waits"]));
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
                "commit": "0123456789abcdef",
                "copies": [{
                    "project": "app", "label": "my app", "branch": "main",
                    "commit": "0123456789abcdef", "why": null,
                }],
                "is_running": true,
                "still_runs": "7 may still run", "said": ["it said", "plan 2 waits"],
                "changes": [{
                    "number": 1, "label": "my app", "paths": ["file1"], "more_paths": 0, "not_compared": null,
                    "repositories": [], "problems": [], "more_problems": 0, "files": "/kept/1",
                }],
                "tasks": [{
                    "task": 24, "project": "app", "label": "my app", "title": "Title 24",
                    "state": "queued",
                }],
                "did": [{"at_ms": 0, "text": "+ task 24", "is_new": true}],
                "cleared": [1], "error": null,
            },
            {
                "lead": "app", "label": "my app", "kind": "project", "state": null,
                "reads": ["app"], "conversation": null, "agent": null, "branch": null,
                "commit": null, "copies": [], "is_running": false, "still_runs": null, "said": [],
                "changes": [], "tasks": [], "did": [], "cleared": [],
                "error": "its record is broken",
            },
        ]})
    );
}

#[test]
fn the_json_of_a_group_has_no_single_branch_and_names_each_copy() {
    let shop = LeadStatus {
        of: SHOP.clone(),
        label: "shop".to_owned(),
        reads: vec![reads("app"), reads("api")],
        lead: Some(Lead {
            copies: vec![copy("app"), missing("api")],
            ..lead()
        }),
        ..status()
    };
    let json_of: serde_json::Value = serde_json::from_str(&to_json(&[shop]).unwrap()).unwrap();
    let lead = &json_of["leads"][0];
    assert_eq!(
        (&lead["lead"], &lead["label"], &lead["kind"]),
        (&json!("group-k3x9"), &json!("shop"), &json!("group"))
    );
    assert_eq!(lead["reads"], json!(["app", "api"]));
    assert_eq!(
        (&lead["branch"], &lead["commit"]),
        (&json!(null), &json!(null))
    );
    assert_eq!(lead["copies"][0]["commit"], "0123456789abcdef");
    assert_eq!(
        lead["copies"][1],
        json!({
            "project": "api", "label": "my api", "branch": "", "commit": null,
            "why": "The lead cannot read it now: it is gone.",
        })
    );
}
