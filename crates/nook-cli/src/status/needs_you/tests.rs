use std::time::{Duration, UNIX_EPOCH};

use nook_client::Address;
use nook_client::clock::{Now, TimeZone};
use nook_client::ssh::Host;
use nook_core::cause::{Action, ActionKind, Cause, CauseKind, NeedsYou, Place};
use nook_core::next_start::StartReport;
use nook_core::paths::NookDir;
use nook_core::status::TaskReport;
use nook_core::task::TaskState;

use super::super::tests::ended;
use super::{in_the_list, sections};

fn cause(kind: CauseKind, text: &str, detail: Option<&str>) -> Cause {
    Cause {
        kind,
        text: text.to_owned(),
        detail: detail.map(str::to_owned),
        over_at: None,
        look_at: Vec::new(),
    }
}

/// Task 1, whose reason is `the reason`.
fn task(needs_you: Option<NeedsYou>) -> TaskReport {
    let mut task = ended(TaskState::Failed, "the reason", StartReport::default());
    task.needs_you = needs_you.map(Box::new);
    task
}

fn text_for(daemon: &Address, causes: Vec<Cause>, actions: Vec<Action>) -> String {
    static UTC: TimeZone = TimeZone::UTC;
    let now = Now {
        at: UNIX_EPOCH + Duration::from_hours(1),
        zone: &UTC,
    };
    sections(daemon, &task(Some(NeedsYou { causes, actions })), now)
}

fn here() -> Address {
    Address::Local(NookDir::new("/home/me/.nook"))
}

fn text(causes: Vec<Cause>) -> String {
    text_for(&here(), causes, Vec::new())
}

#[test]
fn a_task_that_needs_nobody_says_nothing() {
    static UTC: TimeZone = TimeZone::UTC;
    let now = Now {
        at: UNIX_EPOCH,
        zone: &UTC,
    };
    assert_eq!(sections(&here(), &task(None), now), "");
    assert_eq!(in_the_list(&task(None)), None);
}

#[test]
fn a_cause_says_what_was_recorded_unless_the_reason_above_does() {
    let kind = CauseKind::GateFailed;
    assert_eq!(
        text(vec![cause(kind, "it failed", Some("the reason"))]),
        "\nwhy it needs you\n  it failed\n"
    );
    assert_eq!(
        text(vec![
            cause(kind, "it failed", Some("a\u{1b}[2J\nb")),
            cause(kind, "it stopped", None),
        ]),
        "\nwhy it needs you\n  it failed: a\\u{1b}[2J b\n  it stopped\n"
    );
}

#[test]
fn a_cause_that_ends_by_itself_says_when() {
    let over = |seconds| {
        let over_at = Some(UNIX_EPOCH + Duration::from_secs(seconds));
        text(vec![Cause {
            over_at,
            ..cause(CauseKind::LimitReached, "a limit", None)
        }])
    };
    assert_eq!(
        over(3660),
        "\nwhy it needs you\n  a limit, which is over at 01:01\n"
    );
    for past in [3599, 3600] {
        assert_eq!(
            over(past),
            "\nwhy it needs you\n  a limit, which is over now\n"
        );
    }
    // No calendar has that year, so nothing is said about it.
    assert_eq!(over(1 << 60), "\nwhy it needs you\n  a limit\n");
}

#[test]
fn each_place_is_something_to_open_or_to_type() {
    let shown = |place| {
        let all = text(vec![Cause {
            look_at: vec![place],
            ..cause(CauseKind::Review, "x", None)
        }]);
        let place = all.strip_prefix("\nwhy it needs you\n  x\n    see ");
        place.unwrap_or(&all).to_owned()
    };
    let log = |run, files: &[&str]| Place::Log {
        name: "a\u{1b}".to_owned(),
        run,
        files: files.iter().map(Into::into).collect(),
    };
    let file = |line| Place::File {
        path: "src/a\nb".to_owned(),
        line,
    };
    let url = "https://github.com/yournook/app/pull/1".to_owned();
    for (place, expected) in [
        (
            log(Some(2), &["/l/t.stdout", "/l/t.stderr"]),
            r"a\u{1b} (run 2): /l/t.{stdout,stderr}",
        ),
        (
            log(Some(1), &["/l/t.stdout", "/l/t.stderr"]),
            r"a\u{1b}: /l/t.{stdout,stderr}",
        ),
        (log(None, &["/l/2.log"]), r"a\u{1b}: /l/2.log"),
        (file(Some(12)), "src/a b:12"),
        (file(None), "src/a b"),
        (Place::Message { run: 2 }, "`nook task message 1 --run 2`"),
        (Place::Diff, "`nook task diff 1`"),
        (
            Place::Page { url: url.clone() },
            "https://github.com/yournook/app/pull/1",
        ),
        (
            Place::Worktree {
                path: "/w/1".into(),
            },
            "/w/1",
        ),
        (
            Place::FromLead {
                label: "a\u{1b}".to_owned(),
                text: "the test\nis old\u{1b}".to_owned(),
            },
            r"what the lead of a\u{1b} found out: the test is old\u{1b}",
        ),
    ] {
        assert_eq!(shown(place), format!("{expected}\n"));
    }
}

#[test]
fn only_the_first_places_are_named() {
    let with = |count: u32| {
        let look_at = (1..=count).map(|run| Place::Message { run }).collect();
        text(vec![Cause {
            look_at,
            ..cause(CauseKind::Review, "x", None)
        }])
    };
    let three = with(3);
    assert_eq!(three.matches("see ").count(), 3, "{three}");
    assert!(!three.contains("more"), "{three}");
    let five = with(5);
    assert_eq!(five.matches("see ").count(), 3, "{five}");
    assert!(five.ends_with("--run 3`\n    and 2 more\n"), "{five}");
}

#[test]
fn only_the_command_of_a_place_has_yet_to_name_the_daemon_that_was_asked() {
    let action = |kind, command: Option<&str>, does: &str| Action {
        kind,
        command: command.map(str::to_owned),
        does: does.to_owned(),
        goes_on: false,
    };
    let actions = vec![
        action(ActionKind::Fix, Some("nook task fix 1"), "fixes\u{1b} it"),
        action(ActionKind::OnGitHub, None, "reopen it"),
        action(ActionKind::Wait, None, "wait with it"),
    ];
    let diff = Cause {
        look_at: vec![Place::Diff],
        ..cause(CauseKind::Rejected, "x", None)
    };
    let nook = NookDir::new("/home/me/.nook");
    let there = Host::new("build", &nook).unwrap().into();
    for (daemon, diff_command) in [
        (here(), "nook task diff 1"),
        (there, "nook --host build task diff 1"),
    ] {
        assert_eq!(
            text_for(&daemon, vec![diff.clone()], actions.clone()),
            format!(
                "\nwhy it needs you\n  x\n    see `{diff_command}`\n\n\
                 what you can do, with what helps best first\n  \
                 nook task fix 1  fixes\\u{{1b}} it\n  \
                 by hand          reopen it\n  \
                 later            wait with it\n"
            )
        );
    }
}

#[test]
fn the_list_says_what_the_reason_of_the_task_does_not() {
    let listed = |kinds: &[CauseKind]| {
        let causes = kinds.iter().map(|&kind| cause(kind, "it", Some("a\nb")));
        in_the_list(&task(Some(NeedsYou {
            causes: causes.collect(),
            actions: Vec::new(),
        })))
    };
    // What the state, the reason, or the note about earlier tasks says is not repeated.
    for said in [
        CauseKind::StuckBehind,
        CauseKind::StartConflict,
        CauseKind::NotPlanned,
        CauseKind::Answer,
        CauseKind::Review,
        CauseKind::NoteLeft,
        CauseKind::NothingChanged,
        CauseKind::ResultChanged,
        CauseKind::Rejected,
        CauseKind::ConversationGone,
        CauseKind::GateFailed,
        CauseKind::GateTimedOut,
        CauseKind::LimitReached,
        CauseKind::PreparationFailed,
        CauseKind::AgentFailed,
        CauseKind::AgentTimedOut,
        CauseKind::StoppedByPerson,
        CauseKind::DaemonStopped,
        CauseKind::GitSettingsChanged,
        CauseKind::CommitFailed,
        CauseKind::GateNotRun,
        CauseKind::Unknown,
        CauseKind::StartFailed,
        CauseKind::EarlierChanged,
        CauseKind::UpdateConflict,
    ] {
        assert_eq!(listed(&[said]), None, "{said:?}");
    }
    for new in [
        CauseKind::UpdateFailed,
        CauseKind::PullRequestClosed,
        CauseKind::PullRequestMerged,
        CauseKind::NotClosed,
        CauseKind::PullRequestConflict,
        CauseKind::ChangesRequested,
        CauseKind::CiFailed,
        CauseKind::CiCutOff,
        CauseKind::PushFailed,
    ] {
        assert_eq!(listed(&[new]).as_deref(), Some("it: a b"), "{new:?}");
    }
    let (gate, ci) = (CauseKind::GateFailed, CauseKind::CiFailed);
    let one_more = listed(&[gate, ci, ci]);
    assert_eq!(one_more.as_deref(), Some("it: a b · 1 more reason"));
    let two_more = listed(&[ci, ci, ci]);
    assert_eq!(two_more.as_deref(), Some("it: a b · 2 more reasons"));
}
