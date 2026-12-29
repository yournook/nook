//! The UI with the daemon of another machine.

use nook_client::Address;
use nook_client::ssh::Host;
use nook_core::init::NookToml;
use nook_core::issue::agreement::Agreement;
use nook_core::paths::NookDir;
use nook_core::protocol::ErrorCode;

use super::*;
use crate::app::{App, Bottom, Update};
use crate::golden::{TWO, golden_of};
use crate::machine::Machine;
use crate::theme::Scheme;

/// The narrowest screen of the golden files, the usual one, the narrowest with the list of
/// projects beside the board, and a wide one.
const SIZES: [(u16, u16); 4] = [(60, 24), (80, 24), (118, 34), (160, 40)];

const LONG_NAME: &str = "deploy@build-server-17.europe.example.com";

/// What `ssh` says without a network.
const NO_NETWORK: &str = "could not reach nook on build: ssh: connect to host build port 22: \
                          Operation timed out";

/// The machine that the user calls `name`.
pub(crate) fn machine(name: &str) -> Machine {
    let host = Host::new(name, &NookDir::new("/home/me/.nook")).unwrap();
    Machine::from(&Address::Ssh(host))
}

fn on(name: &str, mut app: App) -> App {
    app.machine = machine(name);
    app
}

fn lose(app: &mut App) {
    from_daemon(app, Update::Lost(NO_NETWORK.to_owned()));
}

fn come_back(app: &mut App) {
    let tasks = vec![task(1, TaskState::Running, "started", 1)];
    let snapshot = Response::Snapshot(Snapshot { seq: 9, tasks });
    from_daemon(app, Update::Message(snapshot));
}

pub(crate) fn machine_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let after = |name, keys| {
        let mut app = on(name, managing(scheme));
        render(&mut app, size.0, size.1);
        press_keys(&mut app, keys);
        app
    };
    let mut lost = after("build", "");
    lose(&mut lost);
    let mut lost_list = after(LONG_NAME, "\u{10}");
    lose(&mut lost_list);
    let (tasks, results) = like_the_design();
    let mut lost_task = on("build", app(scheme, tasks));
    render(&mut lost_task, size.0, size.1);
    open(&mut lost_task, results, &text_like_the_design);
    lose(&mut lost_task);
    vec![
        ("machine-board", after("build", "")),
        ("machine-list", after("build", "\u{10}")),
        ("machine-long-name", after(LONG_NAME, "")),
        ("machine-lost", lost),
        ("machine-lost-list", lost_list),
        ("machine-lost-task", lost_task),
    ]
}

/// The dialogs that say on which machine something is or runs.
fn machine_dialogs(name: &str, scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let mut add = on(name, managing(scheme));
    render(&mut add, size.0, size.1);
    press_keys(&mut add, "\u{10}n");
    let mut failed = on(name, trying(scheme));
    tells(&mut failed, ended(gate("test"), Some("1 failed\n")));
    tells(&mut failed, over(false));
    let mut agree = on(name, synced(scheme, size));
    type_keys(&mut agree, "A\n");
    give_plan(&mut agree, plan_of("Fix it.", Agreement::Missing));
    let mut help = on(name, managing(scheme));
    help.help = Some(crate::help::Topic::Gates);
    vec![
        ("machine-add-project", add),
        ("machine-trial-offer", on(name, created(scheme, &["rust"]))),
        ("machine-trial-over", failed),
        ("machine-agree", agree),
        ("machine-help", help),
    ]
}

#[test]
fn the_machine_and_a_broken_connection_are_on_every_screen() {
    for size in SIZES {
        for (at, (name, _)) in machine_screens(Scheme::Dark, size).iter().enumerate() {
            golden_of(name, &TWO, size, || {
                machine_screens(Scheme::Dark, size).swap_remove(at).1
            });
        }
    }
}

#[test]
fn a_dialog_says_on_which_machine_something_is() {
    for size in [(60, 24), (80, 24)] {
        let dialogs = || machine_dialogs("build", Scheme::Dark, size);
        for (at, (name, _)) in dialogs().iter().enumerate() {
            golden_of(name, &["dark"], size, || dialogs().swap_remove(at).1);
        }
    }
}

#[test]
fn the_first_row_names_the_machine_at_every_size_and_behind_every_dialog() {
    for size in SIZES {
        let screens = machine_screens(Scheme::Plain, size).into_iter();
        for (name, mut app) in screens.chain(machine_dialogs("build", Scheme::Plain, size)) {
            let screen = text(&render(&mut app, size.0, size.1));
            let first = screen.lines().next().unwrap();
            let is_long = ["machine-long-name", "machine-lost-list"].contains(&name);
            let named = match size.0 {
                _ if !is_long => "build",
                60 => "deploy@build-server…",
                _ => "deploy@build-server-17.…",
            };
            let mark = if name.contains("lost") { " !" } else { "" };
            let expected = format!(" nook on {named}{mark} · ");
            assert!(first.starts_with(&expected), "{name} {size:?}: {first:?}");
        }
    }
    for size in [(60, 24), (80, 24)] {
        let opened = |keys| {
            let mut app = managing(Scheme::Plain);
            render(&mut app, size.0, size.1);
            press_keys(&mut app, keys);
            app
        };
        let (menu, number) = (opened(" "), opened("P"));
        assert!(menu.menu.is_some() && number.number.is_some());
        let (mut closed, mut usage) = (opened(""), opened(""));
        closed.closed = Some(crate::closed::Closed::default());
        usage.shows_usage = true;
        let others = vec![
            ("menu", menu),
            ("number", number),
            ("closed", closed),
            ("usage", usage),
            ("talk", talking_like_the_design(Scheme::Plain, size)),
        ];
        let all = dialogs().into_iter().map(|(name, make)| (name, make(size)));
        for (name, app) in all.chain(others) {
            let screen = text(&render(&mut on("build", app), size.0, size.1));
            let shows = screen.starts_with(" nook on build · ");
            assert!(shows, "{name} {size:?}: {screen}");
            // Its last row is still there.
            assert!(screen.contains(['╰', '┗']), "{name} {size:?}: {screen}");
        }
    }
}

#[test]
fn the_numbers_of_the_first_row_leave_twelve_columns_to_the_project() {
    let mut app = on("build", managing(Scheme::Plain));
    let mut first_row = |label: &str, width| {
        app.spaces.shown_mut().label = label.to_owned();
        let screen = text(&render(&mut app, width, 24));
        screen.lines().next().unwrap().to_owned()
    };
    // " nook on build · " and the last cell take 18 columns, "  6 need you" takes 12, and the
    // help takes 9. Two more are for the name if nothing is before the number.
    let row = first_row("price-importer-app", 44);
    assert_eq!(row, " nook on build · price-importe…  6 need you");
    let row = first_row("price-importer-app", 43);
    assert_eq!(row, " nook on build · price-importer-…  ? help");
    // Without room for it beside twelve columns of the name, there is no help.
    let row = first_row("price-importer-app", 42);
    assert_eq!(row, " nook on build · price-importer-app");
    // A short name needs no more than its own columns.
    let row = first_row("app", 35);
    assert_eq!(row, " nook on build · app    6 need you");
    let row = first_row("app", 34);
    assert_eq!(row, " nook on build · app  ? help");
}

#[test]
fn a_mark_in_the_first_row_says_that_the_connection_is_lost_also_above_a_dialog() {
    let mut app = on("build", app(Scheme::Dark, Vec::new()));
    press_keys(&mut app, "n");
    let first = |app: &mut App| {
        let buffer = render(app, 60, 24);
        let first = text(&buffer).lines().next().unwrap().to_owned();
        (first, buffer[(9, 0)].fg)
    };
    let (row, live) = first(&mut app);
    assert!(row.starts_with(" nook on build · app"), "{row}");
    lose(&mut app);
    let (row, lost) = first(&mut app);
    assert!(row.starts_with(" nook on build ! · app"), "{row}");
    assert_ne!(live, lost);
}

#[test]
fn a_name_is_shown_as_text() {
    let mut app = on("a\u{202e}b", managing(Scheme::Plain));
    for size in SIZES {
        let screen = text(&render(&mut app, size.0, size.1));
        assert!(screen.contains("nook on a\\u{202e}b · app"), "{screen}");
        assert!(!screen.contains('\u{202e}'), "{screen}");
    }
}

#[test]
fn the_list_of_projects_begins_with_the_machine_and_has_no_new_row() {
    let list = |mut app: App| {
        press_keys(&mut app, "\u{10}");
        let screen = text(&render(&mut app, 80, 24));
        let rows = screen.lines().map(|row| row.chars().take(20).collect());
        rows.collect::<Vec<String>>()
    };
    let here = list(managing(Scheme::Plain));
    let there = list(on("build", managing(Scheme::Plain)));
    assert_eq!(here[1].trim(), "");
    assert_eq!(there[1].trim(), "build");
    assert_eq!(here[2..23], there[2..23]);
}

#[test]
fn a_broken_connection_says_why_and_that_nook_tries_again() {
    let build = machine("build");
    let whole = "No connection to build, trying again: ssh: connect to host build port 22: \
                 Operation timed out. Tasks may be out of date.";
    assert_eq!(build.lost(NO_NETWORK, 160), whole);
    let other = "No connection to build, trying again: the connection ended. Tasks may be out \
                 of date.";
    assert_eq!(build.lost("the connection ended", 160), other);
    // A long name leaves room for the reason.
    let narrow = machine(LONG_NAME).lost("the connection ended", 60);
    let expected = "No connection to deploy@build-s…, trying again: the connection ended.";
    assert!(narrow.starts_with(expected), "{narrow}");
    // Beside the list of projects in a narrow window, the reason needs the columns of the name.
    let named = build.lost("the connection ended", 50);
    assert!(named.starts_with("No connection to build, "), "{named}");
    let beside = build.lost("the connection ended", 49);
    let expected = "No connection, trying again: the connection ended. Tasks may be out of date.";
    assert_eq!(beside, expected);
    let here = Machine::default().lost("it is gone", 60);
    assert_eq!(
        here,
        "Connection lost: it is gone. Tasks may be out of date."
    );
}

#[test]
fn a_project_that_the_daemon_refuses_is_no_broken_connection() {
    let refuse = |mut app: App| {
        let gone = "no project named \"app\" is registered";
        let refusal = Response::error(ErrorCode::RequestFailed, gone);
        from_daemon(&mut app, Update::Message(refusal));
        press_keys(&mut app, "\u{10}");
        text(&render(&mut app, 118, 34))
    };
    let there = refuse(on("build", blank_app(Scheme::Plain)));
    let says = "The daemon on build says: no project named \"app\" is registered. Tasks may be";
    assert!(there.contains(says), "{there}");
    assert!(there.contains("not followed"), "{there}");
    assert!(there.starts_with(" nook on build · "), "{there}");
    assert!(!there.to_lowercase().contains("connection"), "{there}");
    assert!(!there.contains("No open tasks."), "{there}");

    let here = refuse(blank_app(Scheme::Plain));
    let says = "Connection lost: no project named \"app\" is registered. Tasks may be";
    assert!(here.contains(says), "{here}");
    assert!(here.contains("connection lost"), "{here}");

    // The tasks that were there can be old, which the list of projects marks.
    let mut app = on("build", managing(Scheme::Plain));
    let refusal = Response::error(ErrorCode::RequestFailed, "the disk is full");
    from_daemon(&mut app, Update::Message(refusal));
    press_keys(&mut app, "\u{10}");
    let screen = text(&render(&mut app, 118, 34));
    assert!(screen.contains("1 app !"), "{screen}");
    assert!(!screen.contains("not followed"), "{screen}");
}

#[test]
fn that_the_connection_is_back_is_not_said_of_a_project_that_still_has_none() {
    let mut app = on("build", managing(Scheme::Plain));
    lose(&mut app);
    app.daemon(2, Update::Lost("gone".to_owned()));
    come_back(&mut app);
    assert!(is_said(&mut app));
    let other = app.spaces.by_number_mut(2).unwrap().project.clone();
    app.show(&other);
    assert!(!is_said(&mut app));

    let mut both = on("build", managing(Scheme::Plain));
    let other = both.spaces.by_number_mut(2).unwrap().project.clone();
    lose(&mut both);
    come_back(&mut both);
    both.show(&other);
    assert!(is_said(&mut both), "this one is connected");
}

#[test]
fn a_path_in_the_home_folder_is_one_of_the_other_machine() {
    let warned = |make: fn(App) -> App| {
        let dialogs = dialogs().into_iter();
        let (_, issue) = { dialogs }.find(|(name, _)| *name == "issue").unwrap();
        let mut app = make(issue((100, 40)));
        app.home = Some("/home/me".into());
        app.form.as_mut().unwrap().text.insert(" /home/me/x ");
        text(&render(&mut app, 100, 40))
    };
    let there = warned(|app| on("build", app));
    let says = "It names a path in your home folder on build: /home/me/x.";
    assert!(there.contains(says), "{there}");
    let here = warned(|app| app);
    let says = "It names a path in your home folder: /home/me/x.";
    assert!(here.contains(says), "{here}");
}

#[test]
fn another_version_and_a_first_connection_name_the_machine() {
    let mut app = on("build", blank_app(Scheme::Plain));
    let screen = text(&render(&mut app, 100, 24));
    assert!(screen.contains("Connecting to build…"), "{screen}");
    from_daemon(&mut app, Update::OtherVersion);
    let screen = text(&render(&mut app, 100, 24));
    let expected = "The nook on build has another version than this one. Open nook again.";
    assert!(screen.contains(expected), "{screen}");
}

fn is_said(app: &mut App) -> bool {
    text(&render(app, 80, 24)).contains("Connected to build again.")
}

#[test]
fn a_connection_that_is_back_is_told_and_the_notice_goes() {
    let mut app = on("build", app(Scheme::Plain, Vec::new()));
    come_back(&mut app);
    assert!(!is_said(&mut app), "it was never lost");
    lose(&mut app);
    let screen = text(&render(&mut app, 80, 24));
    assert!(screen.contains("No connection to build"), "{screen}");

    come_back(&mut app);
    assert!(is_said(&mut app));
    let screen = text(&render(&mut app, 80, 24));
    assert!(!screen.contains("No connection"), "{screen}");

    // It is not said beside the notice that the connection is lost again.
    lose(&mut app);
    assert!(!is_said(&mut app));
}

#[test]
fn only_the_shown_project_of_another_machine_says_that_it_is_back() {
    let mut here = app(Scheme::Plain, Vec::new());
    lose(&mut here);
    come_back(&mut here);
    assert_eq!(here.bottom, Bottom::Keys);
    lose(&mut here);
    assert_eq!(here.bottom, Bottom::Keys);

    let mut there = on("build", managing(Scheme::Plain));
    there.daemon(2, Update::Lost("gone".to_owned()));
    let snapshot = Response::Snapshot(Snapshot {
        seq: 9,
        tasks: Vec::new(),
    });
    there.daemon(2, Update::Message(snapshot));
    assert_eq!(there.bottom, Bottom::Keys);
    lose(&mut there);
    from_daemon(&mut there, Update::OtherVersion);
    assert_eq!(there.bottom, Bottom::Keys);
}

#[test]
fn what_was_typed_and_what_is_said_stay_while_the_connection_breaks_and_comes_back() {
    let mut app = on("build", app(Scheme::Plain, Vec::new()));
    press_keys(&mut app, "n");
    type_keys(&mut app, "quote commas");
    lose(&mut app);
    let screen = text(&render(&mut app, 80, 24));
    assert!(screen.contains("quote commas"), "{screen}");
    assert!(screen.contains("nook on build !"), "{screen}");
    come_back(&mut app);
    let screen = text(&render(&mut app, 80, 24));
    assert!(screen.contains("quote commas"), "{screen}");
    assert!(!screen.contains("nook on build !"), "{screen}");
    assert!(!screen.contains("Connected to build"), "{screen}");
    assert!(app.later.is_some(), "it is said after the dialog");
    // What waits is taken back too.
    lose(&mut app);
    assert_eq!(app.later, None);

    let mut app = on("build", super::app(Scheme::Plain, Vec::new()));
    let wrong = Bottom::Wrong("No new task: the disk is full".to_owned());
    app.bottom = wrong.clone();
    let earlier = Bottom::Message("Something else waits.".to_owned());
    app.later = Some(earlier.clone());
    for _ in 0..2 {
        lose(&mut app);
        come_back(&mut app);
        assert_eq!(app.bottom, wrong);
        assert_eq!(app.later, Some(earlier.clone()));
    }
}

#[test]
fn a_dialog_names_the_machine_where_it_would_name_this_computer() {
    let size = (80, 40);
    let shown = |name: &str| {
        let mut dialogs = machine_dialogs(LONG_NAME, Scheme::Plain, size).into_iter();
        let (_, mut app) = dialogs.find(|(dialog, _)| *dialog == name).unwrap();
        let screen = text(&render(&mut app, size.0, size.1));
        // A sentence can go on in the next row.
        let words = screen.split_whitespace().filter(|word| *word != "│");
        words.collect::<Vec<_>>().join(" ")
    };
    let cut = "deploy@build-server-17.…";
    for (name, says) in [
        (
            "machine-add-project",
            format!("On {cut}: find a repository, or write its path."),
        ),
        (
            "machine-trial-offer",
            format!("commands of the project on {cut}, in a worktree"),
        ),
        // The command has the whole name.
        (
            "machine-trial-over",
            format!("try again with `nook init --try` on {LONG_NAME}."),
        ),
        ("machine-trial-over", format!("On {cut}, in ~/shop/api:")),
        (
            "machine-agree",
            format!("do what this text says, on {cut}."),
        ),
        (
            "machine-help",
            "deploy@build-server-17.europe.exam… is for every project.".to_owned(),
        ),
    ] {
        let screen = shown(name);
        assert!(screen.contains(&says), "no {says:?} on {name}: {screen}");
        assert!(!screen.contains("computer"), "{name}: {screen}");
    }
    // The path can be cut, but not what to do.
    let note = machine(LONG_NAME).repository(52);
    assert_eq!(note, "On deploy@bu…: find a repository, or write its path.");
}

#[test]
fn what_only_works_on_the_other_machine_is_said_to_be_there() {
    let mut app = on("build", choosing(Scheme::Plain, &["rust"]));
    type_keys(&mut app, "n");
    let (form, _) = answers::asked(app.asks.pop().unwrap());
    let answer = was_added(&app, form, NookToml::Declined);
    app.answered(answer);
    let said = "Added shop. It has no nook.toml. `nook init` on build creates one.";
    assert_eq!(app.bottom, Bottom::Message(said.to_owned()));

    let mut later = on("build", created(Scheme::Plain, &["rust"]));
    press_keys(&mut later, "n");
    let screen = text(&render(&mut later, 80, 24));
    let says = "`nook init --try` on build tries its gates later.";
    assert!(screen.contains(says), "{screen}");

    let mut lost = on("build", trying(Scheme::Plain));
    let number = lost.new_project.as_ref().unwrap().number;
    lost.trial(number, Err("the connection ended".to_owned()));
    let screen = text(&render(&mut lost, 80, 24));
    let says = "`nook init --try` on build tries the gates again.";
    assert!(screen.contains(says), "{screen}");
}

#[test]
fn a_pull_request_that_is_too_early_names_the_command_for_the_other_machine() {
    let screens = earlier_screens(Scheme::Plain, (100, 34)).into_iter();
    let (_, early) = { screens }
        .find(|(name, _)| *name == "earlier_pull_request")
        .unwrap();
    let mut early = on("build", early);
    let form = early.form.as_mut().unwrap();
    let plan = form.pull_request.plan.said.as_mut().unwrap();
    let why = "`nook task update 3` brings it up to date";
    plan.as_mut().unwrap().target.early = Some(why.to_owned());
    let screen = text(&render(&mut early, 100, 34));
    let says = "`nook --host build task update 3`";
    assert!(screen.contains(says), "{screen}");
}
