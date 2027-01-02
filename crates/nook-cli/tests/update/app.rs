//! Tests of `nook self update --app` and `nook self rollback --app`. The app is a script in the
//! directories of a `nook.app`, so they also run where there is no app.

use super::*;

const APP_ARCHIVE: &str = "nook-app-aarch64-apple-darwin.tar.gz";
const ID: &str = "dev.yournook.nook";
const MARK: &str = "<key>NookRelease</key>\n\t<string>1</string>";

/// What is in a `nook.app` of this version, as `gui/apps/desktop/bundle.sh` writes it.
fn write_app(machine: &Machine, place: &Path, version: &str, id: &str, mark: &str) {
    let contents = place.join("Contents");
    fs::create_dir_all(contents.join("MacOS")).expect("the directory should be created");
    fs::create_dir_all(contents.join("Resources")).expect("the directory should be created");
    fs::write(contents.join("Resources/of"), version).expect("the file should be written");
    let about = format!(
        "<plist version=\"1.0\">\n<dict>\n\t<key>CFBundleIdentifier</key>\n\t<string>{id}</string>\n\
         \t<key>CFBundleShortVersionString</key>\n\t<string>{version}</string>\n\t{mark}\n</dict>\n\
         </plist>\n"
    );
    fs::write(contents.join("Info.plist"), about).expect("the file should be written");
    let program = format!("#!/bin/sh\n[ \"$*\" = --version ] && echo nook {version}\n");
    machine.place_text(&program, &contents.join("MacOS/nook"));
}

/// With an installed app, whose path has a space in it.
struct WithApp {
    machine: Machine,
    app: PathBuf,
}

impl WithApp {
    fn new(version: &str) -> Self {
        let machine = Machine::new();
        let app = machine.path("My Apps/nook.app");
        write_app(&machine, &app, version, ID, MARK);
        Self { machine, app }
    }

    /// Adds the app of the `version` to the files of the release.
    fn publish_app(&self, version: &str) {
        let staging = self.machine.path("staging");
        write_app(&self.machine, &staging.join("nook.app"), version, ID, MARK);
        fs::write(staging.join("LICENSE"), "text").expect("the file should be written");
        let archive = self.machine.path("files").join(APP_ARCHIVE);
        let mut tar = self.machine.command("tar");
        tar.arg("-czf").arg(&archive).arg("-C").arg(&staging);
        let tar = tar.args(["LICENSE", "nook.app"]).output();
        succeeded(&tar.expect("tar should run"));
        fs::remove_dir_all(staging).expect("the directory should be removed");
        self.sum_up();
    }

    /// The checksum of the app is right then.
    fn sum_up(&self) {
        let files = self.machine.path("files");
        let archive = fs::read(files.join(APP_ARCHIVE)).expect("the archive should be read");
        let sums = files.join("SHA256SUMS");
        let others = fs::read_to_string(&sums).expect("the sums should be read");
        let others = others.lines().filter(|line| !line.ends_with(APP_ARCHIVE));
        let mut lines: Vec<_> = others.map(str::to_owned).collect();
        lines.push(format!("{:x}  {APP_ARCHIVE}\n", Sha256::digest(archive)));
        fs::write(sums, lines.join("\n")).expect("the sums should be written");
    }

    fn publish_new(&self) {
        self.machine.publish_new();
        self.publish_app(NEW);
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut nook = self.machine.command(self.machine.installed());
        nook.arg("self").args(args).arg("--app").arg(&self.app);
        nook.output().expect("nook should run")
    }

    fn kept(&self) -> PathBuf {
        self.machine.home.nook_dir().join("replaced-app")
    }

    /// Nothing but the app is in its directory, and nothing is left of an update elsewhere.
    #[track_caller]
    fn assert_apps(&self, installed: &str, kept: Option<&str>) {
        let version_in = |app: &Path| {
            let of = fs::read_to_string(app.join("Contents/Resources/of")).ok()?;
            let about = fs::read_to_string(app.join("Contents/Info.plist")).ok()?;
            assert!(about.contains(&format!("<string>{of}</string>")), "{about}");
            Some(of)
        };
        assert_eq!(version_in(&self.app).as_deref(), Some(installed));
        assert_eq!(version_in(&self.kept()).as_deref(), kept);
        assert_eq!(names_in(&self.machine.path("My Apps")), ["nook.app"]);
        assert_eq!(names_in(&self.app), ["Contents"]);
        let mode = fs::metadata(&self.app).expect("the app is there");
        assert_eq!(mode.permissions().mode() & 0o777, 0o755);
        assert_eq!(names_in(&self.machine.path("tmp")), [""; 0]);
        let left = names_in(&self.machine.home.nook_dir());
        assert!(!left.iter().any(|name| name.starts_with("replaced-app-")));
    }

    #[track_caller]
    fn assert_refused(&self, args: &[&str], says: &str) {
        let (installed, program) = (self.machine.version(), fs::read(self.machine.kept()).ok());

        let output = self.run(args);

        let error = stderr_of(&output);
        assert!(!output.status.success(), "{says}: {}", stdout_of(&output));
        assert!(error.contains(says), "{says}: {error}");
        assert_eq!(self.machine.version(), installed, "{says}");
        assert!(fs::read(self.machine.kept()).ok() == program, "{says}");
    }
}

#[test]
fn an_update_replaces_the_program_and_the_app() {
    let with = WithApp::new(VERSION);
    with.publish_new();

    let said = succeeded(&with.run(&["update"]));

    let expected = [
        format!("Downloading nook {NEW} ..."),
        format!("Downloading the app of nook {NEW} ..."),
        format!("Updated nook from {VERSION} to {NEW}. `nook self rollback` goes back."),
        format!(
            "Updated the app from {VERSION} to {NEW}. `nook self rollback --app PATH` goes back \
             with both."
        ),
    ];
    assert_eq!(said.lines().collect::<Vec<_>>(), expected);
    assert_eq!(with.machine.version(), format!("nook {NEW}\n"));
    with.assert_apps(NEW, Some(VERSION));
}

#[test]
fn a_screen_reads_which_of_the_two_a_step_is_about() {
    let with = WithApp::new(VERSION);
    with.publish_new();

    let steps = steps_of(&with.run(&["update", "--steps"]));

    let expected = [
        json!({ "step": "downloading", "version": NEW, "of": "nook" }),
        json!({ "step": "downloading", "version": NEW, "of": "app" }),
        json!({ "step": "checking" }),
        json!({ "step": "replacing", "of": "nook" }),
        json!({ "step": "replacing", "of": "app" }),
        json!({ "step": "updated", "version": NEW, "active_tasks": 0, "problem": null }),
    ];
    assert_eq!(steps, expected);
}

#[test]
fn only_what_is_older_is_replaced() {
    for (app, kept) in [(OLD, Some(OLD)), (VERSION, None), (NEW, None)] {
        let with = WithApp::new(app);
        with.machine.publish(VERSION, &Machine::fake_nook(VERSION));
        with.publish_app(VERSION);

        let steps = steps_of(&with.run(&["update", "--steps"]));

        let last = steps.last().expect("it has an end");
        let end = match kept {
            Some(_) => {
                json!({ "step": "updated", "version": VERSION, "active_tasks": 0, "problem": null })
            }
            // The screen is that of the app, which may still run in an older version.
            None => json!({ "step": "up_to_date", "version": app, "newest": VERSION }),
        };
        assert_eq!(*last, end);
        let is_about = |of: &str| steps.iter().any(|step| step["of"] == of);
        assert_eq!((is_about("nook"), is_about("app")), (false, kept.is_some()));
        assert_eq!(with.machine.version(), SAYS);
        assert!(!with.machine.kept().exists());
        with.assert_apps(if kept.is_some() { VERSION } else { app }, kept);
        let said = succeeded(&with.run(&["update"]));
        let up_to_date = format!(
            "nook {VERSION} and the app are up to date. The newest release is {VERSION}.\n"
        );
        assert_eq!(said, up_to_date);
    }

    let with = WithApp::new(NEW);
    with.publish_new();
    let said = succeeded(&with.run(&["update"]));
    assert!(!said.contains("the app"), "{said}");
    assert_eq!(with.machine.version(), format!("nook {NEW}\n"));
    with.assert_apps(NEW, None);
}

#[test]
fn what_is_no_app_of_a_release_is_not_replaced() {
    let with = WithApp::new(VERSION);
    with.publish_new();
    let no_mark = "<key>CFBundleName</key>\n\t<string>nook</string>";
    for (id, mark, says) in [
        ("com.example.other", MARK, "is not the app of nook"),
        (
            "dev.yournook.nook.trial",
            MARK,
            "is an app to try something",
        ),
        (ID, no_mark, "is a build for developers"),
    ] {
        write_app(&with.machine, &with.app, VERSION, id, mark);
        for action in ["update", "rollback"] {
            with.assert_refused(&[action], says);
        }
        with.assert_apps(VERSION, None);
    }
    fs::remove_dir_all(&with.app).expect("the app should be removed");
    with.assert_refused(&["update"], "could not find the app");
    fs::create_dir(&with.app).expect("the directory should be created");
    with.assert_refused(&["update"], "is not the app of nook");
}

#[test]
fn if_the_app_cannot_be_updated_the_program_stays_too() {
    let with = WithApp::new(VERSION);
    with.machine.publish_new();
    with.assert_refused(
        &["update"],
        &format!("the release {NEW} has no {APP_ARCHIVE}"),
    );

    with.publish_app("98.0.0");
    let says = format!("the app of nook {NEW} says that it is 98.0.0");
    with.assert_refused(&["update"], &says);

    with.publish_app(NEW);
    let archive = with.machine.path("files").join(APP_ARCHIVE);
    fs::write(&archive, "damaged").expect("the archive should be written");
    let says = format!("the checksum of {APP_ARCHIVE} is wrong");
    with.assert_refused(&["update"], &says);
    with.sum_up();
    with.assert_refused(&["update"], &format!("could not unpack {APP_ARCHIVE}"));

    with.publish_app(NEW);
    for place in [with.app.clone(), with.machine.path("My Apps")] {
        let set_mode = |mode| fs::set_permissions(&place, Permissions::from_mode(mode));
        set_mode(0o555).expect("the mode should be set");
        with.assert_refused(
            &["update"],
            "nothing was changed, because you cannot write to",
        );
        set_mode(0o755).expect("the mode should be set");
    }
    with.assert_apps(VERSION, None);
}

/// It was made ready, and only the last step did not work.
#[test]
fn a_person_reads_that_the_program_is_new_and_the_app_is_not() {
    let with = WithApp::new(VERSION);
    with.publish_new();
    let kept = with.kept();
    fs::create_dir_all(kept.join("full")).expect("the directory should be created");
    fs::write(kept.join("full/file"), "").expect("the file should be written");
    let set_mode = |mode| {
        let full = kept.join("full");
        fs::set_permissions(full, Permissions::from_mode(mode)).expect("the mode should be set");
    };
    set_mode(0o555);

    let output = with.run(&["update", "--steps"]);

    set_mode(0o755);
    assert!(!output.status.success());
    let steps = steps_of(&output);
    let last = steps.last().expect("it has an end");
    assert_eq!(last["step"], "failed");
    let why = last["why"].as_str().expect("it says why");
    let only = format!("only the program `nook` was updated, to {NEW}, and not the app: could not");
    assert!(why.starts_with(&only), "{why}");
    assert_eq!(with.machine.version(), format!("nook {NEW}\n"));
    fs::remove_dir_all(kept).expect("the directory should be removed");
    with.assert_apps(VERSION, None);
}

#[test]
fn going_back_takes_both_or_the_app_alone_after_the_program() {
    let with = WithApp::new(VERSION);
    with.assert_refused(&["rollback"], "there is no earlier version of the app");
    with.machine.keep_an_old_one();
    with.assert_refused(&["rollback"], "there is no earlier version of the app");
    write_app(&with.machine, &with.kept(), OLD, ID, MARK);

    let said = succeeded(&with.run(&["rollback"]));

    let back = format!(
        "Went back from nook {VERSION} to {OLD}.\nThe app went back from {VERSION} to {OLD}.\n"
    );
    assert_eq!(said, back);
    assert_eq!(with.machine.version(), format!("nook {OLD}\n"));
    with.assert_apps(OLD, Some(VERSION));

    let with = WithApp::new(NEW);
    write_app(&with.machine, &with.kept(), VERSION, ID, MARK);
    let said = succeeded(&with.run(&["rollback"]));
    assert_eq!(
        said,
        format!("The app went back from {NEW} to {VERSION}.\n")
    );
    assert_eq!(with.machine.version(), SAYS);
    with.assert_apps(VERSION, Some(NEW));
    with.assert_refused(&["rollback"], "there is no earlier version of the app");
}
