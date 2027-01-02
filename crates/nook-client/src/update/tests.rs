use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;

use nook_test_support::TempHome;

use super::*;

fn version(text: &str) -> Version {
    text.parse().unwrap()
}

struct Here {
    home: TempHome,
    nook: NookDir,
    program: PathBuf,
}

impl Here {
    fn new() -> Self {
        let home = TempHome::new();
        fs::create_dir(home.nook_dir()).unwrap();
        let nook = NookDir::new(home.nook_dir());
        let program = home.path().join("nook");
        let here = Self {
            home,
            nook,
            program,
        };
        here.install(&Version::own().to_string());
        here
    }

    /// Like an update, it puts another file in the place.
    fn install(&self, version: &str) {
        self.install_script(&format!("echo nook {version}"));
    }

    fn install_script(&self, script: &str) {
        let [text, new] = ["text", "new"].map(|name| self.home.path().join(name));
        fs::write(&text, format!("#!/bin/sh\n{script}\n")).unwrap();
        // A file of its own, and written by another process, because Linux runs none that a child
        // of another test may still hold open.
        let mut install = self.home.command("install");
        install.args(["-m", "755"]).args([text, new.clone()]);
        assert!(install.status().unwrap().success());
        fs::rename(new, &self.program).unwrap();
    }

    fn watch(&self) -> Watch {
        Watch::new(self.nook.clone(), self.program.clone(), Version::own())
    }

    fn worker(&self) -> Worker {
        Worker::new(self.nook.clone(), self.program.clone(), None)
    }

    fn told(&self, work: Work) -> Vec<Told> {
        let mut all = Vec::new();
        self.worker().perform(work, |told| all.push(told));
        all
    }

    fn settings(&self, text: &str) {
        fs::write(self.nook.config_file(), text).unwrap();
    }
}

#[test]
fn only_settings_without_a_mistake_in_them_let_nook_ask() {
    let here = Here::new();
    assert!(is_checked(&here.nook));
    for (text, asks) in [
        ("", true),
        ("max_parallel = 2", true),
        ("[update]", true),
        ("[update]\ncheck = true", true),
        ("[update]\ncheck = false", false),
        ("[update]\ncheck = \"no\"", false),
        ("[update\ncheck = false", false),
        ("update = 1", true),
    ] {
        here.settings(text);
        assert_eq!(is_checked(&here.nook), asks, "{text}");
    }
    let file = here.nook.config_file();
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(here.home.path().join("gone"), &file).unwrap();
    assert!(!is_checked(&here.nook));
}

#[test]
fn a_line_is_there_until_the_person_wants_to_hear_of_it_later() {
    let here = Here::new();
    let mut watch = here.watch();
    assert_eq!(watch.look().line(), None);
    keep_answer(&here.nook, version("99.0.0"), None).unwrap();

    let line = watch.look().line().unwrap();

    assert_eq!(line, Line::New(version("99.0.0")));
    assert_eq!(line.text(), "nook 99.0.0 is there");
    look(&here.nook, SystemTime::now()).unwrap();
    assert_eq!(watch.look().line(), Some(line), "a command has told of it");
    here.settings("[update]\ncheck = false");
    assert_eq!(watch.look().line(), None, "it is turned off");
    here.settings("");
    assert_eq!(here.told(Work::Hide(version("99.0.0"))), []);
    assert_eq!(watch.look().line(), None, "it was for later");
    keep_answer(&here.nook, version("99.1.0"), None).unwrap();
    assert_eq!(watch.look().line(), Some(Line::New(version("99.1.0"))));
}

#[test]
fn another_program_in_the_place_is_found_and_an_older_one_is_no_news() {
    let here = Here::new();
    keep_answer(&here.nook, version("99.0.0"), None).unwrap();
    let mut watch = here.watch();
    here.install(&Version::own().to_string());
    assert_eq!(watch.look().installed, None);

    here.install("99.0.0");

    let news = watch.look();
    assert_eq!(news.newer, None, "it is there already");
    assert_eq!(news.line(), Some(Line::Installed(version("99.0.0"))));
    here.install("0.0.9");
    assert_eq!(watch.look().installed, None);
}

#[test]
fn a_daemon_that_was_told_waits_until_another_one_has_its_lock() {
    let here = Here::new();
    let mut watch = here.watch();
    let lock = fs::File::create(here.nook.daemon_lock()).unwrap();
    let write = |pid: &str| fs::write(here.nook.daemon_lock(), pid).unwrap();
    write("4711");
    keep_waiting(&here.nook, 4711, version("99.0.0")).unwrap();
    assert_eq!(watch.look().waits, None, "the daemon is gone");

    lock.lock().unwrap();

    let line = watch.look().line().unwrap();
    assert_eq!(line.text(), "nook 99.0.0 waits for active tasks");
    write("4712");
    assert_eq!(watch.look().waits, None);
}

#[test]
fn what_the_release_says_is_shown_as_plain_text() {
    let here = Here::new();
    let text = "\r\n# Faster\r\n\u{1b}[31mred \u{202e}back\u{200b}\r\n- [x](https://a.b)\r\n\r\n";
    keep_answer(&here.nook, version("99.0.0"), Some(text)).unwrap();

    let told = here.told(Work::Read {
        than: Version::own(),
    });

    let notes = "# Faster\n\\u{1b}[31mred \\u{202e}back\\u{200b}\n- [x](https://a.b)";
    let newer = Newer {
        version: version("99.0.0"),
        notes: Some(notes.to_owned()),
    };
    assert_eq!(told, [Told::Active(Some(0)), Told::Newer(Ok(Some(newer)))]);
    let page = "https://github.com/yournook/nook/releases/tag/v99.0.0";
    assert_eq!(version("99.0.0").page(), page);
}

#[test]
fn asking_says_why_it_failed() {
    let here = Here::new();
    here.install_script("echo \"Error: no $1 $2\" >&2; echo more >&2; exit 1");
    let than = Version::own();

    let told = here.told(Work::Ask { than });

    let why = "no self ask more".to_owned();
    assert_eq!(told, [Told::Active(Some(0)), Told::Newer(Err(why))]);
    here.install_script("[ \"$*\" = 'self ask' ]");
    let told = here.told(Work::Ask { than });
    assert_eq!(told, [Told::Active(Some(0)), Told::Newer(Ok(None))]);
}

#[test]
fn an_update_tells_its_steps_and_always_an_end() {
    let here = Here::new();
    let failed = |why: &str| {
        Told::Step(Step::Failed {
            why: why.to_owned(),
        })
    };
    here.install_script(
        "[ \"$*\" = 'self update --steps' ] || exit 1\n\
         echo '{\"step\":\"checking\"}'\necho '{\"step\":\"of a later nook\"}'\n\
         echo '{\"step\":\"updated\",\"version\":[99,0,0],\"active_tasks\":2,\"problem\":null}'",
    );
    let updated = Step::Updated {
        version: version("99.0.0"),
        active_tasks: 2,
        problem: None,
    };
    let told = here.told(Work::Update);
    assert_eq!(told, [Told::Step(Step::Checking), Told::Step(updated)]);

    here.install_script("echo '{\"step\":\"checking\"}'; echo 'Error: no room' >&2; exit 1");
    let told = here.told(Work::Update);
    assert_eq!(told, [Told::Step(Step::Checking), failed("no room")]);

    here.install_script("exit 3");
    let told = here.told(Work::Update);
    assert_eq!(
        told,
        [failed("`nook self update` ended with exit status: 3")]
    );

    fs::set_permissions(&here.program, Permissions::from_mode(0o644)).unwrap();
    let told = here.told(Work::Update);
    let [Told::Step(Step::Failed { why })] = told.as_slice() else {
        panic!("{told:?}");
    };
    assert!(why.starts_with("could not run "), "{why}");
}

#[test]
fn the_new_program_is_asked_about_the_machine_of_the_screen() {
    let here = Here::new();
    here.install_script("echo \"Error: $*\" >&2; exit 1");
    let said = |host: Option<&str>| {
        let worker = Worker::new(
            here.nook.clone(),
            here.program.clone(),
            host.map(str::to_owned),
        );
        let mut all = Vec::new();
        worker.perform(Work::TryToOpen, |told| all.push(told));
        all
    };
    let cannot = |why: &str| [Told::CanOpen(Err(why.to_owned()))];
    assert_eq!(said(None), cannot("self can-open"));
    assert_eq!(said(Some("-o")), cannot("self can-open --on=-o"));
}
