use nook_words::{Language, with_language};

use super::super::Target;
use super::*;

fn version(text: &str) -> Version {
    text.parse().unwrap()
}

fn new() -> Version {
    version("0.2.0")
}

fn known() -> News {
    News {
        newer: Some(new()),
        ..News::default()
    }
}

fn newer() -> Newer {
    Newer {
        version: new(),
        notes: Some("Faster".to_owned()),
    }
}

fn updated(active_tasks: u32, problem: Option<&str>) -> Told {
    Told::Step(Step::Updated {
        version: new(),
        active_tasks,
        terminals: Vec::new(),
        problem: problem.map(str::to_owned),
    })
}

/// Of a screen of nook 0.1.0 that knows of 0.2.0.
fn offered(active: Option<u32>) -> Dialog {
    let mut dialog = Dialog::new(version("0.1.0"), true);
    dialog.looked(known());
    assert_eq!(dialog.open(), ASKS);
    dialog.told(Told::Active(active));
    dialog.told(Told::Newer(Ok(Some(newer()))));
    dialog
}

fn updating() -> Dialog {
    let mut dialog = offered(None);
    assert_eq!(
        dialog.choose(Choice::Update),
        Some(Next::Work(Work::Update))
    );
    dialog
}

const TRIES: Option<Next> = Some(Next::Work(Work::TryToOpen));
const ASKS: Option<Next> = Some(Next::Work(Work::Ask));

#[test]
fn one_press_leads_to_the_new_version() {
    let mut dialog = updating();
    for (step, part) in [
        (
            Step::Downloading {
                version: new(),
                of: Target::Nook,
            },
            Part::Download,
        ),
        (Step::Checking, Part::Check),
        (Step::Replacing { of: Target::Nook }, Part::Replace),
    ] {
        dialog.told(Told::Step(step));
        assert_eq!(dialog.stage(), &Stage::Updating(part));
        assert_eq!(dialog.go_on(false), None, "{part:?}");
    }
    dialog.told(updated(1, None));

    assert_eq!(dialog.go_on(false), TRIES);
    assert_eq!(dialog.go_on(false), None, "once");
    dialog.told(Told::CanOpen(Ok(new())));
    assert_eq!(dialog.go_on(false), Some(Next::StartAgain));
}

#[test]
fn nothing_is_updated_without_a_press() {
    let mut dialog = offered(None);
    assert_eq!(dialog.go_on(true), None);
    assert_eq!(dialog.choose(Choice::Close), None);
    assert_eq!(dialog.go_on(true), None);
    // Somebody else has installed it.
    dialog.looked(News {
        installed: Some(new()),
        ..News::default()
    });
    assert_eq!(dialog.go_on(true), None);
    assert_eq!(dialog.open(), None);
    assert_eq!(dialog.stage(), &Stage::Installed(new()));
    assert_eq!(dialog.go_on(true), None);
    assert_eq!(dialog.choose(Choice::StartAgain), TRIES);
}

#[test]
fn a_screen_with_something_that_was_typed_waits() {
    let mut dialog = updating();
    dialog.close();
    dialog.told(updated(0, None));
    assert_eq!(dialog.go_on(false), None);
    assert_eq!(dialog.go_on(true), TRIES);
    dialog.told(Told::CanOpen(Ok(new())));
    // They began to type meanwhile.
    assert_eq!(dialog.go_on(false), None);
    assert_eq!(dialog.go_on(true), Some(Next::StartAgain));
}

#[test]
fn a_new_version_that_does_not_fit_the_daemon_is_tried_again_after_it_has_changed() {
    let mut dialog = updating();
    dialog.told(updated(1, None));
    let waits = News {
        waits: Some(new()),
        ..News::default()
    };
    dialog.looked(waits);
    assert_eq!(dialog.go_on(true), TRIES);
    dialog.told(Told::CanOpen(Err("it is older".to_owned())));
    assert!(matches!(dialog.stage(), Stage::Waiting(..)));
    dialog.looked(waits);
    assert_eq!(dialog.go_on(true), None);

    dialog.looked(News::default());

    assert_eq!(dialog.go_on(true), TRIES);
    dialog.told(Told::CanOpen(Err("it is older".to_owned())));
    // Nothing tells when a daemon on another machine has changed.
    for _ in 1..ASKS_AGAIN_AFTER {
        dialog.looked(News::default());
        assert_eq!(dialog.go_on(true), None);
    }
    dialog.looked(News::default());
    assert_eq!(dialog.go_on(true), TRIES);
}

#[test]
fn after_a_failure_the_person_can_try_again_or_read_it_later() {
    let mut dialog = updating();
    dialog.close();
    dialog.told(Told::Step(Step::Failed {
        why: "no network".to_owned(),
    }));
    assert_eq!(dialog.go_on(true), None);
    assert_eq!(dialog.open(), None);
    let said = "The update did not work, and nook 0.1.0 stays: no network";
    assert_eq!(dialog.sentences(), [said]);
    assert_eq!(dialog.choices(), [Choice::TryAgain, Choice::Close]);

    let again = dialog.choose(Choice::TryAgain);

    assert_eq!(again, Some(Next::Work(Work::Update)));
    dialog.told(Told::Step(Step::Failed { why: String::new() }));
    dialog.choose(Choice::Close);
    assert_eq!(dialog.open(), ASKS);

    dialog.told(Told::Newer(Err("no network".to_owned())));
    assert_eq!(dialog.choose(Choice::TryAgain), ASKS);
}

#[test]
fn a_daemon_that_could_not_be_told_is_read_about_before_the_screen_ends() {
    let mut dialog = updating();

    dialog.told(updated(0, Some("Run `nook daemon stop`")));

    assert_eq!(dialog.go_on(true), None);
    assert_eq!(dialog.sentences()[1], "Run `nook daemon stop`");
    assert_eq!(dialog.choose(Choice::StartAgain), TRIES);
}

#[test]
fn another_screen_can_be_faster() {
    let mut dialog = updating();
    dialog.told(Told::Step(Step::UpToDate {
        version: new(),
        newest: new(),
    }));
    assert_eq!(dialog.go_on(true), TRIES);

    let mut dialog = updating();
    dialog.told(Told::Step(Step::UpToDate {
        version: version("0.1.0"),
        newest: version("0.1.0"),
    }));
    assert_eq!(dialog.go_on(true), None);
    assert_eq!(dialog.sentences(), ["nook 0.1.0 is the newest version."]);
}

#[test]
fn an_answer_that_comes_after_the_press_does_not_end_the_update() {
    let mut dialog = updating();
    let before = dialog.clone();
    for late in [Ok(None), Ok(Some(newer())), Err("no network".to_owned())] {
        dialog.told(Told::Newer(late));
        assert_eq!(dialog, before);
    }
}

#[test]
fn later_hides_the_version_that_was_shown() {
    let mut dialog = offered(None);
    let hides = Some(Next::Work(Work::Hide(new())));
    assert_eq!(dialog.choose(Choice::Later), hides);
    assert!(!dialog.is_open());
    assert_eq!(dialog.choose(Choice::Later), None, "it has no such button");
}

#[test]
fn a_person_reads_what_an_update_means_for_the_tasks_before_they_press() {
    let says = |active| offered(active).sentences()[1].clone();
    assert!(says(None).starts_with("Tasks, leads, and terminals that are active go on"));
    assert!(says(Some(0)).starts_with("Nothing is active"));
    for (active, begins) in [
        (
            1,
            "1 task, lead, or terminal is active on this computer. It goes on",
        ),
        (
            2,
            "2 tasks, leads, or terminals are active on this computer. They go on",
        ),
    ] {
        let said = says(Some(active));
        assert!(said.starts_with(begins), "{said}");
        let ends = "the daemon changes to nook 0.2.0 when nothing is active anymore.";
        assert!(said.ends_with(ends), "{said}");
    }
    for (active, begins) in [
        (
            None,
            "Each lead and each terminal that is open ends then, with what",
        ),
        (Some(0), "A lead or a terminal that is open ends, with what"),
        (
            Some(2),
            "Each lead and each terminal that is open ends then, with what",
        ),
    ] {
        let said = &offered(active).sentences()[2];
        assert!(said.starts_with(begins), "{said}");
    }
}

#[test]
fn a_build_for_developers_is_not_updated() {
    let mut dialog = Dialog::new(version("0.1.0"), false);
    dialog.open();
    dialog.told(Told::Newer(Ok(Some(newer()))));

    assert_eq!(dialog.choices(), [Choice::Close]);
    assert_eq!(dialog.choose(Choice::Update), None);
    let said = dialog.sentences();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[1].contains("Build it again"), "{said:?}");
}

#[test]
fn a_dialog_without_a_newer_version_says_what_the_daemon_waits_for() {
    let mut dialog = Dialog::new(new(), true);
    dialog.looked(News {
        waits: Some(new()),
        ..News::default()
    });
    assert_eq!(dialog.open(), ASKS);
    dialog.told(Told::Newer(Ok(None)));

    let said = dialog.sentences();

    assert_eq!(said[0], "nook 0.2.0 is the newest version.");
    assert!(said[1].contains("changes to nook 0.2.0"), "{said:?}");
}

/// The reasons come from the command, which says them in English.
#[test]
fn why_something_did_not_work_is_said_in_the_language_of_the_person() {
    let said = |dialog: &Dialog| with_language(Language::German, || dialog.sentences());

    let mut dialog = updating();
    dialog.told(Told::Step(Step::Failed {
        why: "the checksum of nook.tar.gz is wrong, so nook was not changed. Try again later."
            .to_owned(),
    }));
    let why = "Die Aktualisierung ist gescheitert, und nook 0.1.0 bleibt: die Prüfsumme von \
               nook.tar.gz ist falsch, deshalb blieb nook unverändert. Versuche es später noch \
               einmal.";
    assert_eq!(said(&dialog), [why]);

    let mut dialog = updating();
    let problem = "the daemon goes on with the version before. Run `nook daemon stop` when no task \
                   is active: no answer";
    dialog.told(updated(1, Some(problem)));
    let why = "der Daemon läuft mit der vorherigen Version weiter. Führe `nook daemon stop` aus, \
               wenn keine Aufgabe aktiv ist: no answer";
    assert_eq!(said(&dialog)[1], why);

    let mut dialog = updating();
    dialog.told(updated(2, None));
    assert_eq!(dialog.go_on(false), TRIES);
    let why =
        "the daemon is still the version before, and 2 task(s), lead(s), or terminal(s) are active";
    dialog.told(Told::CanOpen(Err(why.to_owned())));
    let why = "Die neue Version meldet: der Daemon hat noch die vorherige Version; aktive Aufgaben, \
               Leads oder Terminals: 2";
    assert_eq!(said(&dialog)[1], why);
}

fn installed(installed: &str) -> News {
    News {
        installed: Some(version(installed)),
        ..News::default()
    }
}

/// The new version can work with the daemon, and something keeps the screen open.
fn ready() -> Dialog {
    let mut dialog = updating();
    dialog.close();
    dialog.told(updated(0, None));
    assert_eq!(dialog.go_on(true), TRIES);
    dialog.told(Told::CanOpen(Ok(new())));
    dialog
}

#[test]
fn only_a_version_that_has_just_said_that_it_can_open_is_started() {
    for (news, asked) in [
        (News::default(), "0.2.0"),
        (installed("0.2.0"), "0.2.0"),
        (installed("0.3.0"), "0.3.0"),
    ] {
        let mut dialog = ready();
        dialog.looked(news);
        assert_eq!(dialog.stage(), &Stage::Installed(version(asked)));
        assert_eq!(dialog.go_on(false), None);
        assert_eq!(dialog.go_on(true), TRIES, "{asked}");
        dialog.told(Told::CanOpen(Ok(version("0.3.1"))));
        // It was there before a look could find it.
        assert_eq!(dialog.stage(), &Stage::Ready(version("0.3.1")));
        assert_eq!(dialog.go_on(true), Some(Next::StartAgain));
    }
}

#[test]
fn a_version_that_replaces_one_that_does_not_fit_is_asked_at_once() {
    let mut dialog = updating();
    dialog.told(updated(1, None));
    assert_eq!(dialog.go_on(true), TRIES);
    dialog.told(Told::CanOpen(Err("it is older".to_owned())));
    dialog.looked(installed("0.2.0"));
    assert!(matches!(dialog.stage(), Stage::Waiting(..)));
    assert_eq!(dialog.go_on(true), None);

    dialog.looked(installed("0.3.0"));

    assert_eq!(dialog.stage(), &Stage::Installed(version("0.3.0")));
    assert_eq!(dialog.go_on(true), TRIES);
}

#[test]
fn a_screen_says_if_an_update_installs_another_version_than_it_has_shown() {
    let downloads = |dialog: &mut Dialog, text: &str| {
        let version = version(text);
        let of = Target::Nook;
        dialog.told(Told::Step(Step::Downloading { version, of }));
        dialog.told(Told::Step(Step::Checking));
        dialog.sentences()
    };
    let mut dialog = updating();
    assert_eq!(downloads(&mut dialog, "0.2.0").len(), 1);

    let said = downloads(&mut dialog, "0.2.1");

    let says = "The newest version is nook 0.2.1 now, so the update installs that, and not nook \
                0.2.0.";
    assert_eq!(said[1], says);
    dialog.told(Told::Step(Step::Failed { why: String::new() }));
    dialog.choose(Choice::TryAgain);
    assert_eq!(dialog.sentences().len(), 1, "nothing is known yet");
    assert_eq!(downloads(&mut dialog, "0.2.1")[1], says);
}

#[test]
fn a_screen_whose_program_has_become_older_says_what_to_do() {
    let mut dialog = updating();

    dialog.told(Told::Older(version("0.0.9")));

    assert_eq!(dialog.choices(), [Choice::Close]);
    let said = dialog.sentences();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("is nook 0.0.9 now"));
    assert!(said[0].contains("Run `nook self update`"));
    dialog.looked(installed("0.2.0"));
    assert_eq!(dialog.go_on(true), None, "nobody has pressed since");
    dialog.looked(News::default());
    dialog.close();
    assert_eq!(dialog.open(), ASKS, "it can have changed");
}

#[test]
fn a_button_that_says_that_it_updates_needs_no_second_press() {
    let mut dialog = Dialog::new(version("0.1.0"), true);
    dialog.looked(known());

    assert_eq!(dialog.update(), Some(Next::Work(Work::Update)));

    assert!(dialog.is_open());
    assert_eq!(dialog.stage(), &Stage::Updating(Part::Download));
    dialog.told(Told::Step(Step::Checking));
    dialog.close();
    assert_eq!(dialog.update(), None, "one runs already");
    assert!(dialog.is_open());
    assert_eq!(dialog.stage(), &Stage::Updating(Part::Check));
    dialog.told(Told::Step(Step::Failed { why: String::new() }));
    assert_eq!(dialog.update(), Some(Next::Work(Work::Update)));
    dialog.told(updated(0, None));
    dialog.close();
    assert_eq!(dialog.update(), None, "it has been done");
    assert_eq!(dialog.stage(), &Stage::Installed(new()));
    assert_eq!(dialog.go_on(true), TRIES);
}

#[test]
fn a_button_that_updates_shows_what_somebody_else_has_installed() {
    let mut dialog = Dialog::new(version("0.1.0"), true);
    dialog.looked(installed("0.2.0"));

    assert_eq!(dialog.update(), None);

    assert_eq!(dialog.stage(), &Stage::Installed(new()));
    assert_eq!(dialog.go_on(true), None, "nobody has pressed `Start again`");
}

#[test]
fn what_is_offered_is_not_said_of_an_update_that_did_not_show_it() {
    let mut dialog = offered(None);
    dialog.choose(Choice::Update);
    dialog.told(Told::Step(Step::Failed { why: String::new() }));
    dialog.update();
    dialog.told(Told::Step(Step::Downloading {
        version: version("0.2.1"),
        of: Target::App,
    }));

    assert_eq!(dialog.sentences().len(), 1);
}

#[test]
fn an_app_that_was_the_newest_version_before_does_not_start_again() {
    let mut dialog = Dialog::new(new(), true);
    dialog.update();

    dialog.told(updated(1, Some("Run `nook daemon stop`")));

    assert_eq!(dialog.stage(), &Stage::Newest);
    assert_eq!(dialog.go_on(true), None);
    let said = [
        "nook 0.2.0 is the newest version.",
        "Run `nook daemon stop`",
    ];
    assert_eq!(dialog.sentences(), said);
    // That is not news forever.
    assert_eq!(dialog.open(), ASKS);
    dialog.told(Told::Newer(Ok(None)));
    assert_eq!(dialog.sentences(), said[..1]);
}
