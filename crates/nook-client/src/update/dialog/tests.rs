use nook_words::{Language, with_language};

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
        problem: problem.map(str::to_owned),
    })
}

/// Of a screen of nook 0.1.0 that knows of 0.2.0.
fn offered(active: Option<u32>) -> Dialog {
    let mut dialog = Dialog::new(version("0.1.0"), None);
    dialog.looked(known());
    let than = version("0.1.0");
    assert_eq!(dialog.open(), Some(Next::Work(Work::Read { than })));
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

#[test]
fn one_press_leads_to_the_new_version() {
    let mut dialog = updating();
    for (step, part) in [
        (Step::Downloading { version: new() }, Part::Download),
        (Step::Checking, Part::Check),
        (Step::Replacing, Part::Replace),
    ] {
        dialog.told(Told::Step(step));
        assert_eq!(dialog.stage(), &Stage::Updating(part));
        assert_eq!(dialog.go_on(false), None, "{part:?}");
    }
    dialog.told(updated(1, None));

    assert_eq!(dialog.go_on(false), TRIES);
    assert_eq!(dialog.go_on(false), None, "once");
    dialog.told(Told::CanOpen(Ok(())));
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
    dialog.told(Told::CanOpen(Ok(())));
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
    assert!(matches!(dialog.open(), Some(Next::Work(Work::Read { .. }))));

    dialog.told(Told::Newer(Err("no network".to_owned())));
    let than = version("0.1.0");
    let again = dialog.choose(Choice::TryAgain);
    assert_eq!(again, Some(Next::Work(Work::Ask { than })));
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
    assert!(says(None).starts_with("Tasks and leads that are active go on"));
    assert!(says(Some(0)).starts_with("Nothing is active"));
    for (active, begins) in [
        (1, "1 task or lead is active on this computer. It goes on"),
        (
            2,
            "2 tasks or leads are active on this computer. They go on",
        ),
    ] {
        let said = says(Some(active));
        assert!(said.starts_with(begins), "{said}");
        let ends = "the daemon changes to nook 0.2.0 when nothing is active anymore.";
        assert!(said.ends_with(ends), "{said}");
    }
}

#[test]
fn a_nook_that_another_program_has_installed_is_not_updated_from_here() {
    let mut dialog = Dialog::new(version("0.1.0"), Some("brew upgrade nook"));
    dialog.looked(known());
    dialog.open();
    dialog.told(Told::Newer(Ok(Some(newer()))));

    assert_eq!(dialog.choices(), [Choice::Later, Choice::Close]);
    assert_eq!(dialog.choose(Choice::Update), None);
    assert!(dialog.sentences()[1].contains("Run `brew upgrade nook`"));
}

#[test]
fn a_dialog_without_a_newer_version_says_what_the_daemon_waits_for() {
    let mut dialog = Dialog::new(new(), None);
    dialog.looked(News {
        waits: Some(new()),
        ..News::default()
    });
    let than = new();
    assert_eq!(dialog.open(), Some(Next::Work(Work::Ask { than })));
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
    let why = "the daemon is still the version before, and 2 task(s) or lead(s) are active";
    dialog.told(Told::CanOpen(Err(why.to_owned())));
    let why = "Die neue Version meldet: der Daemon hat noch die vorherige Version; aktive Aufgaben \
               oder Leads: 2";
    assert_eq!(said(&dialog)[1], why);
}
