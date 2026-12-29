//! Tests of `nook self update` and `nook self rollback`, and of the line that says that there
//! is a newer version. The releases are fake ones in a directory, which `scripts/release.sh`
//! makes. No test uses the network.

mod common;

use std::env::consts::ARCH;
use std::fs::{self, File, Permissions};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use common::own_nook::OwnNook;
use common::{LONG, StopDaemon, is_alive, pid_in_lock};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::protocol::{ErrorCode, PROTOCOL_VERSION, Response};
use nook_core::store::EventStore;
use nook_test_support::{
    FakeAgent, Step, TempHome, Terminal, TerminalOptions, TestRepo, stderr_of, stdout_of,
    wait_until, wait_until_exists, write_executable,
};
use rusqlite::Connection;
use rustix::process::Pid;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

const RELEASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/release.sh");
const VERSION: &str = env!("CARGO_PKG_VERSION");
const NEW: &str = "99.0.0";
const OLD: &str = "0.0.9";
const TARGETS: [&str; 4] = [
    "aarch64-apple-darwin",
    "aarch64-unknown-linux-musl",
    "x86_64-apple-darwin",
    "x86_64-unknown-linux-musl",
];
/// The script of [`RELEASE`] and what it reads.
const READ: [&str; 5] = [
    "Cargo.toml",
    "LICENSE",
    "scripts/install.sh",
    "scripts/nook.rb",
    "scripts/release.sh",
];
const LICENSES: &str = "The licenses\n";

fn succeeded(output: &Output) -> String {
    let said = stdout_of(output);
    assert!(output.status.success(), "{said}{}", stderr_of(output));
    said
}

fn names_in(directory: &Path) -> Vec<String> {
    let entries = fs::read_dir(directory).expect("the directory should be read");
    let names = entries.map(|entry| entry.expect("it should be read").file_name());
    let mut names: Vec<_> = names.map(|name| name.display().to_string()).collect();
    names.sort();
    names
}

/// The archive for this system.
fn archive() -> String {
    let system = if cfg!(target_os = "macos") {
        "apple-darwin"
    } else {
        "unknown-linux-musl"
    };
    format!("nook-{ARCH}-{system}.tar.gz")
}

/// The directory with the files of a release that `fill` made for these `parts`, which are all that
/// it depends on, besides the code of this file. Only the first test with them runs `fill`, on an empty directory, also in a later run
/// of the tests. The files are only for copies, so no test sees what another one does to its own.
fn release_of(parts: &[&[u8]], fill: impl FnOnce(&Path)) -> PathBuf {
    let shared = Path::new(env!("CARGO_TARGET_TMPDIR")).join("releases");
    fs::create_dir_all(&shared).expect("the directory should be created");
    let mut hasher = Sha256::new();
    for part in [&[include_bytes!("update.rs").as_slice()], parts].concat() {
        hasher.update(part.len().to_le_bytes());
        hasher.update(part);
    }
    let made = shared.join(format!("{:x}", hasher.finalize()));
    let lock = File::create(made.with_extension("lock")).expect("the lock should be opened");
    lock.lock().expect("the lock should be free at some time");
    // The cache of the CI keeps the directories in `target/tmp` without their files.
    let is_made = fs::read_dir(&made).is_ok_and(|mut files| files.next().is_some());
    if !is_made {
        // With a name that no other has, because the script of a killed test can still write.
        let new = tempfile::tempdir_in(&shared).expect("the directory should be created");
        fill(new.path());
        fs::rename(new.keep(), &made).expect("the release should get its name");
    }
    made
}

#[test]
fn a_shared_release_whose_files_are_gone_is_made_again() {
    let home = TempHome::new();
    // No other test has this release.
    let parts = [home.path().as_os_str().as_encoded_bytes(), b"gone"];
    let fill = |new: &Path| fs::write(new.join("whole"), "").expect("the file should be written");
    let made = release_of(&parts, fill);
    fs::remove_file(made.join("whole")).expect("the file should be removed");

    let again = release_of(&parts, fill);

    assert_eq!(again, made);
    assert_eq!(names_in(&made), ["whole"]);
    fs::remove_dir_all(&made).expect("the directory should be removed");
    fs::remove_file(made.with_extension("lock")).expect("the lock should be removed");
}

#[test]
fn a_shared_release_has_nothing_of_a_test_that_was_killed_while_it_made_it() {
    let home = TempHome::new();
    // No other test has this release.
    let parts = [home.path().as_os_str().as_encoded_bytes()];
    let mut of_killed = PathBuf::new();
    let killed = catch_unwind(AssertUnwindSafe(|| {
        release_of(&parts, |new| {
            new.clone_into(&mut of_killed);
            panic!("the test ends here");
        })
    }));
    assert!(killed.is_err());

    let made = release_of(&parts, |new| {
        fs::write(new.join("whole"), "").expect("the file should be written");
        // What the script of the killed test still does.
        fs::create_dir_all(&of_killed).expect("the directory should be created");
        fs::write(of_killed.join("late"), "").expect("the file should be written");
    });
    let again = release_of(&parts, |_| panic!("it is there"));

    assert_eq!(names_in(&made), ["whole"]);
    assert_eq!(again, made);
    for left in [&made, &of_killed] {
        fs::remove_dir_all(left).expect("the directory should be removed");
    }
    fs::remove_file(made.with_extension("lock")).expect("the lock should be removed");
}

/// A home with the nook of this build in `~/.local/bin`, a directory `files` for a release,
/// and a directory `bin` for programs that come first in `PATH`.
struct Machine {
    home: TempHome,
    /// `None` if the nook in `~/.local/bin` is a link to the build, which nothing may replace. Fields
    /// go in their order, so the names of the file in the home are gone before it.
    own: Option<OwnNook>,
}

impl Machine {
    fn new() -> Self {
        let own = OwnNook::new();
        let machine = Self::without_nook(Some(own));
        machine.place_nook(&machine.installed());
        // What the fake nook starts. Another name of the file would let macOS check it again.
        symlink(machine.own().path(), machine.path("real")).expect("the link should be made");
        machine
    }

    /// For tests that neither update nor go back, so that they need not wait for a nook of their own.
    fn with_the_build() -> Self {
        let machine = Self::without_nook(None);
        let build = env!("CARGO_BIN_EXE_nook");
        symlink(build, machine.installed()).expect("the link should be made");
        machine
    }

    fn without_nook(own: Option<OwnNook>) -> Self {
        let machine = Self {
            home: TempHome::new(),
            own,
        };
        for name in ["files", "bin", "tmp", ".local/bin"] {
            fs::create_dir_all(machine.path(name)).expect("the directory should be created");
        }
        machine
    }

    fn own(&self) -> &OwnNook {
        self.own.as_ref().expect("it has a nook of its own")
    }

    /// Puts the nook of this build at `place`. An update replaces files and writes into none, so the
    /// file of [`OwnNook`] stays as it is.
    fn place_nook(&self, place: &Path) {
        self.own().place(place);
    }

    /// Copies `program` to `place`. Another process writes the file, because Linux runs none
    /// that a child of another test may still hold open.
    fn place(&self, program: &Path, place: &Path) {
        let mut install = self.home.command("install");
        let copied = install.args(["-m", "755"]).args([program, place]).output();
        succeeded(&copied.expect("install should run"));
    }

    /// Writes the program `text` to `place` as one file, unlike [`write_executable`], because
    /// nook copies it.
    fn place_text(&self, text: &str, place: &Path) {
        let program = self.path("program");
        fs::write(&program, text).expect("the program should be written");
        self.place(&program, place);
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn installed(&self) -> PathBuf {
        self.path(".local/bin/nook")
    }

    fn kept(&self) -> PathBuf {
        self.home.nook_dir().join("replaced-nook")
    }

    fn command(&self, program: impl AsRef<Path>) -> Command {
        let tools = std::env::var("PATH").expect("PATH is set");
        let mut command = self.home.command(program.as_ref());
        command
            .env("PATH", format!("{}:{tools}", self.path("bin").display()))
            .env("REAL_PATH", tools)
            .env("TMPDIR", self.path("tmp"))
            .env(
                "NOOK_DOWNLOAD_URL",
                format!("file://{}", self.path("files").display()),
            )
            // The tests may run in a task of nook.
            .env_remove("NOOK_TASK_ID")
            .current_dir(self.home.path())
            .stdin(Stdio::null());
        command
    }

    fn nook(&self, args: &[&str]) -> Output {
        let mut nook = self.command(self.installed());
        nook.args(args).output().expect("nook should run")
    }

    /// What the installed nook says that it is.
    fn version(&self) -> String {
        succeeded(&self.nook(&["--version"]))
    }

    /// The text of a nook of `version`, which writes down how it is started and otherwise is
    /// that of this build. It names no home, so all tests can have the same release of it.
    fn fake_nook(version: &str) -> String {
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo nook {version}; exit; fi\n\
             echo \"$*\" >> \"$HOME/runs-{version}\"\nexec \"$HOME/real\" \"$@\"\n"
        )
    }

    /// Where the fake nook of `version` writes how it was started.
    fn runs(&self, version: &str) -> PathBuf {
        self.path(&format!("runs-{version}"))
    }

    fn release(&self, args: &[&str]) {
        let mut script = self.command("bash");
        succeeded(&script.arg(RELEASE).args(args).output().expect("it runs"));
    }

    /// Makes a release of `version` whose program for every system is `program`.
    fn publish(&self, version: &str, program: &str) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let read = READ.map(|name| fs::read(root.join(name)).expect("the file should be read"));
        let mut parts: Vec<&[u8]> = read.iter().map(Vec::as_slice).collect();
        parts.extend([version, program, LICENSES].map(str::as_bytes));

        let made = release_of(&parts, |new| {
            fs::write(self.path("program"), program).expect("the program should be written");
            fs::write(self.path("licenses"), LICENSES).expect("the licenses should be written");
            let files = new.to_str().expect("the path is UTF-8");
            for target in TARGETS {
                self.release(&["package", "program", target, files, "licenses"]);
            }
            self.assemble_in(new, version);
        });
        for name in names_in(&made) {
            let place = self.path("files").join(&name);
            fs::copy(made.join(name), place).expect("the file should be copied");
        }
    }

    fn assemble(&self, version: &str) {
        self.assemble_in(&self.path("files"), version);
    }

    fn assemble_in(&self, files: &Path, version: &str) {
        self.release(&["assemble", files.to_str().expect("the path is UTF-8")]);
        let formula = files.join("nook.rb");
        let text = fs::read_to_string(&formula).expect("the formula should be read");
        let own = format!("version \"{VERSION}\"");
        assert!(text.contains(&own), "{text}");
        let text = text.replace(&own, &format!("version \"{version}\""));
        fs::write(formula, text).expect("the formula should be written");
    }

    fn publish_new(&self) {
        self.publish(NEW, &Self::fake_nook(NEW));
    }

    /// Lets `script` run before the real `curl`. It has the address in `$url` and the file to
    /// write in `$file`.
    fn before_curl(&self, script: &str) {
        let curl = format!(
            "#!/bin/sh\nfor url; do\n[ \"$last\" = --output ] && file=$url\nlast=$url\ndone\n\
             {script}\nPATH=\"$REAL_PATH\" exec curl \"$@\"\n"
        );
        write_executable(&self.path("bin/curl"), &curl);
    }

    /// Runs `nook self <action>`, which has to fail and say `says`, and checks that nothing
    /// changed and that the old nook still runs.
    #[track_caller]
    fn assert_refused(&self, action: &str, says: &str) {
        let kept = fs::read(self.kept()).ok();

        let output = self.nook(&["self", action]);

        let error = stderr_of(&output);
        assert!(!output.status.success(), "{says}: {}", stdout_of(&output));
        assert!(error.contains(says), "{says}: {error}");
        assert_eq!(self.version(), format!("nook {VERSION}\n"), "{says}");
        assert_eq!(names_in(&self.path(".local/bin")), ["nook"], "{says}");
        assert_eq!(names_in(&self.path("tmp")), [""; 0], "{says}");
        assert!(fs::read(self.kept()).ok() == kept, "{says}");
    }

    /// Puts a nook of an older version where that of the last update is kept.
    fn keep_an_old_one(&self) {
        fs::create_dir_all(self.home.nook_dir()).expect("the directory should be created");
        self.place_text(&Self::fake_nook(OLD), &self.kept());
    }

    /// Waits until the nook of `version` runs the daemon, and the process `before` has ended.
    #[track_caller]
    fn wait_for_daemon_of(&self, version: &str, before: Pid) {
        wait_until(LONG, || {
            let runs = fs::read_to_string(self.runs(version)).unwrap_or_default();
            let pid = pid_in_lock(&self.home).filter(|&pid| pid != before && is_alive(pid));
            match (is_alive(before), pid) {
                (false, Some(_)) if runs.contains("daemon run --new-session") => Ok(()),
                found => Err((found, runs)),
            }
        });
    }

    fn start_daemon(&self) -> Pid {
        succeeded(&self.nook(&["daemon", "start"]));
        pid_in_lock(&self.home).expect("the daemon should run")
    }
}

#[test]
fn an_update_puts_the_new_program_in_place_and_keeps_the_one_before() {
    let machine = Machine::new();
    machine.publish_new();
    // Later releases have more files, in any order.
    let files = machine.path("files");
    let staging = machine.path("staging");
    fs::create_dir_all(staging.join("licenses")).expect("the directory should be created");
    fs::write(staging.join("licenses/clap"), "text").expect("the file should be written");
    machine.place_text(&Machine::fake_nook(NEW), &staging.join("nook"));
    let mut tar = machine.command("tar");
    tar.arg("-czf").arg(files.join(archive()));
    let tar = tar.arg("-C").arg(&staging).args(["licenses", "nook"]);
    succeeded(&tar.output().expect("tar should run"));
    machine.assemble(NEW);
    // It may be started through a link, which stays one.
    let link = machine.path("bin/nook");
    symlink(machine.installed(), &link).expect("the link should be made");
    let before = fs::read(machine.installed()).expect("nook should be read");

    let mut update = machine.command(&link);
    let output = update.args(["self", "update"]).output();

    let said = succeeded(&output.expect("nook should run"));
    let updated = format!("Updated nook from {VERSION} to {NEW}.");
    assert!(said.contains(&updated), "{said}");
    assert!(!said.contains("daemon"), "none runs: {said}");
    assert!(link.is_symlink());
    assert_eq!(machine.version(), format!("nook {NEW}\n"));
    assert_eq!(names_in(&machine.path(".local/bin")), ["nook"]);
    assert_eq!(names_in(&machine.path("tmp")), [""; 0]);
    let kept = fs::read(machine.kept()).expect("the program before should be kept");
    assert!(kept == before, "the program before should be kept");
    let mode = fs::metadata(machine.installed()).expect("nook is there");
    assert_eq!(mode.permissions().mode() & 0o777, 0o755);
}

#[test]
fn without_a_newer_release_an_update_changes_nothing() {
    let machine = Machine::new();
    for newest in [VERSION, OLD] {
        machine.publish(newest, &Machine::fake_nook(newest));

        let said = succeeded(&machine.nook(&["self", "update"]));

        let up_to_date = format!("nook {VERSION} is up to date. The newest release is {newest}.\n");
        assert_eq!(said, up_to_date);
        assert_eq!(machine.version(), format!("nook {VERSION}\n"));
        assert!(!machine.kept().exists());
    }
}

#[test]
fn after_a_failed_update_the_old_version_still_runs() {
    let machine = Machine::new();
    machine.assert_refused("update", "could not download file://");

    machine.publish_new();
    let files = machine.path("files");
    let sums = fs::read_to_string(files.join("SHA256SUMS")).expect("the sums should be read");
    let archive = archive();

    let without = sums.replace(&archive, "nook-other.tar.gz");
    fs::write(files.join("SHA256SUMS"), without).expect("the sums should be written");
    machine.assert_refused("update", &format!("the release {NEW} has no {archive}"));
    fs::write(files.join("SHA256SUMS"), &sums).expect("the sums should be written");

    let whole = fs::read(files.join(&archive)).expect("the archive should be read");
    fs::write(files.join(&archive), &whole[1..]).expect("the archive should be written");
    machine.assert_refused("update", &format!("the checksum of {archive} is wrong"));

    machine.assemble(NEW);
    machine.assert_refused("update", &format!("could not unpack {archive}"));

    fs::write(files.join(&archive), &whole).expect("the archive should be written");
    machine.assemble(NEW);
    machine.before_curl(
        "case \"$url\" in *.tar.gz) echo part > \"$file\"; echo 'it broke off' >&2; exit 18 ;; esac",
    );
    machine.assert_refused("update", &format!("{archive}: it broke off"));
    fs::remove_file(machine.path("bin/curl")).expect("curl should be removed");

    let bin = machine.path(".local/bin");
    let set_mode = |mode| fs::set_permissions(&bin, Permissions::from_mode(mode));
    set_mode(0o555).expect("the mode should be set");
    machine.assert_refused("update", "nothing can be written to");
    set_mode(0o755).expect("the mode should be set");

    fs::write(files.join("nook.rb"), "class Nook").expect("the formula should be written");
    machine.assert_refused("update", "nook.rb names no version");

    machine.publish(NEW, &Machine::fake_nook("98.0.0"));
    machine.assert_refused("update", "has the program of nook 98.0.0");
    machine.publish(NEW, "#!/bin/sh\necho 'for another system' >&2\nexit 1\n");
    machine.assert_refused("update", "for another system");
    assert!(!machine.kept().exists());
}

/// Protects `docs/security-model.md#what-nook-protects`,
/// "No repository decides where an update comes from."
#[test]
fn neither_a_task_nor_an_address_without_encryption_updates_nook() {
    let machine = Machine::new();
    machine.keep_an_old_one();
    machine.publish_new();
    for (action, variable, value, says) in [
        (
            "update",
            "NOOK_TASK_ID",
            "1",
            "cannot be updated from a task",
        ),
        (
            "rollback",
            "NOOK_TASK_ID",
            "1",
            "cannot be updated from a task",
        ),
        (
            "update",
            "NOOK_DOWNLOAD_URL",
            "http://localhost/files",
            "has to begin with https:// or file:///",
        ),
    ] {
        let mut nook = machine.command(machine.installed());
        let output = nook.args(["self", action]).env(variable, value).output();

        let output = output.expect("nook should run");
        assert!(!output.status.success(), "{says}");
        assert!(stderr_of(&output).contains(says), "{}", stderr_of(&output));
        assert_eq!(machine.version(), format!("nook {VERSION}\n"));
    }
}

#[test]
fn a_nook_from_homebrew_is_left_to_homebrew() {
    let machine = Machine::new();
    machine.keep_an_old_one();
    machine.publish_new();
    let cellar = machine.path("Cellar/nook/0.1.0/bin");
    fs::create_dir_all(&cellar).expect("the directory should be created");
    fs::rename(machine.installed(), cellar.join("nook")).expect("nook should be moved");
    symlink(cellar.join("nook"), machine.installed()).expect("the link should be made");

    for action in ["update", "rollback"] {
        machine.assert_refused(action, "Run `brew upgrade nook`");
        assert!(machine.installed().is_symlink());
        assert_eq!(names_in(&cellar), ["nook"]);
    }
}

#[test]
fn an_idle_daemon_starts_again_with_the_new_version() {
    let machine = Machine::new();
    let _stop = StopDaemon(&machine.home);
    machine.publish_new();
    let before = machine.start_daemon();

    let said = succeeded(&machine.nook(&["self", "update"]));

    let again = format!("The daemon starts again with nook {NEW}.\n");
    assert!(said.ends_with(&again), "{said}");
    machine.wait_for_daemon_of(NEW, before);
}

#[test]
fn a_daemon_that_starts_again_first_finishes_its_answers() {
    let machine = Machine::new();
    let _stop = StopDaemon(&machine.home);
    machine.publish_new();
    let before = machine.start_daemon();
    let socket = NookDir::new(machine.home.nook_dir()).socket();
    let mut client = UnixStream::connect(&socket).expect("the daemon should accept");
    // The answer repeats the name, which is more than fits into the socket.
    let name = "x".repeat(900 * 1024);
    writeln!(client, "{{\"type\":\"{name}\"}}").expect("the request should be sent");
    let mut answer = [0];
    client.read_exact(&mut answer).expect("it is being sent");

    succeeded(&machine.nook(&["self", "update"]));

    // From here on, the daemon only waits for this client.
    wait_until(LONG, || (!socket.exists()).then_some(()).ok_or(&socket));
    let mut rest = String::new();
    let read = BufReader::new(client).read_line(&mut rest);
    read.expect("the answer should be read");
    assert!(rest.contains(&name) && rest.ends_with('\n'), "it is cut");
    machine.wait_for_daemon_of(NEW, before);
}

#[test]
fn without_another_address_the_files_are_those_of_one_release_on_github() {
    let machine = Machine::new();
    machine.publish_new();
    let requests = machine.path("requests");
    // Takes the files from the directory, so nothing reaches the network.
    machine.before_curl(&format!(
        "echo \"$url\" >> '{}'; exec cp '{}'/\"${{url##*/}}\" \"$file\"",
        requests.display(),
        machine.path("files").display()
    ));
    let mut nook = machine.command(machine.installed());
    let nook = nook
        .args(["self", "update"])
        .env_remove("NOOK_DOWNLOAD_URL");

    succeeded(&nook.output().expect("nook should run"));

    let releases = "https://github.com/yournook/nook/releases";
    let one = format!("{releases}/download/v{NEW}");
    let expected = [
        format!("{releases}/latest/download/nook.rb"),
        format!("{one}/SHA256SUMS"),
        format!("{one}/{}", archive()),
    ];
    let requests = fs::read_to_string(requests).expect("the requests should be read");
    assert_eq!(requests.lines().collect::<Vec<_>>(), expected);
    assert_eq!(machine.version(), format!("nook {NEW}\n"));
}

/// Starts a task whose agent waits for the file `go`, and then has a gate. Returns `nook`, which
/// waits for the result, once the agent runs.
fn start_task(machine: &Machine, go: &Path) -> Child {
    start_task_with(machine, go, machine.command(machine.installed()))
}

/// Like [`start_task`], with `run` as the `nook` that starts the daemon.
fn start_task_with(machine: &Machine, go: &Path, mut run: Command) -> Child {
    let agent = FakeAgent::new()
        .step(Step::RecordArgs)
        .step(Step::WaitForFile(go.to_owned()))
        .write("new.txt", "text")
        .write_to(machine.home.path());
    let repo = TestRepo::init(machine.path("repo"));
    repo.set_user();
    repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
        agent.path().display()
    ));
    repo.commit("initial commit");
    machine.home.register_project("app", repo.path());
    let run = run
        .args(["run", "a prompt", "--wait"])
        .current_dir(repo.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("nook should run");
    let started = machine.path("agent-records/args");
    wait_until(LONG, || started.exists().then_some(()).ok_or(&started));
    run
}

/// The older version does not know how a step of the newer one starts.
#[test]
fn the_steps_of_an_active_task_still_start_after_going_back_to_an_older_version() {
    let machine = Machine::new();
    let _stop = StopDaemon(&machine.home);
    let older = Machine::fake_nook(OLD).replace(
        "#!/bin/sh\n",
        "#!/bin/sh\nif [ \"$1\" = __launch ]; then exit 2; fi\n",
    );
    fs::create_dir_all(machine.home.nook_dir()).expect("the directory should be created");
    machine.place_text(&older, &machine.kept());
    let go = machine.path("go");
    let run = start_task(&machine, &go);
    let before = pid_in_lock(&machine.home).expect("the daemon should run");

    let said = succeeded(&machine.nook(&["self", "rollback"]));

    assert!(said.contains("1 task(s) or lead(s) are active."), "{said}");
    assert_eq!(machine.version(), format!("nook {OLD}\n"));
    fs::write(go, "").expect("the file should be written");
    // The gate starts only now.
    let result = succeeded(&run.wait_with_output().expect("nook should end"));
    assert!(result.contains("task 1 passed"), "{result}");
    machine.wait_for_daemon_of(OLD, before);
}

/// The login shell and the recovery can take many seconds, in which an update can end.
#[test]
fn the_steps_start_also_if_another_version_took_the_place_while_the_daemon_started() {
    let machine = Machine::new();
    let _stop = StopDaemon(&machine.home);
    let older = machine.path("older");
    machine.place_text("#!/bin/sh\nexit 2\n", &older);
    let shell = machine.path("shell");
    let replaces = format!(
        "#!/bin/sh\nmv -f '{}' '{}'\nexec /bin/sh \"$@\"\n",
        older.display(),
        machine.installed().display()
    );
    machine.place_text(&replaces, &shell);
    let go = machine.path("go");
    fs::write(&go, "").expect("the file should be written");
    let mut run = machine.command(machine.installed());
    run.env("SHELL", &shell);

    let run = start_task_with(&machine, &go, run);

    let result = succeeded(&run.wait_with_output().expect("nook should end"));
    assert!(result.contains("task 1 passed"), "{result}");
    assert!(!older.exists(), "the shell did not run");
}

#[test]
fn an_update_leaves_an_active_task_alone_and_the_new_version_runs_afterwards() {
    let machine = Machine::new();
    let _stop = StopDaemon(&machine.home);
    machine.publish_new();
    let go = machine.path("go");
    let run = start_task(&machine, &go);
    let before = pid_in_lock(&machine.home).expect("the daemon should run");

    let said = succeeded(&machine.nook(&["self", "update"]));

    let waits = format!(
        "1 task(s) or lead(s) are active. The daemon goes on with the version before until they \
         have ended, and then starts again with nook {NEW}. If you do not want to wait for a lead, \
         go to it with `nook lead`, or end its conversation with `nook lead clear`. If they cannot \
         reach the daemon now, `nook daemon stop` ends all that is active.\n"
    );
    assert!(said.ends_with(&waits), "{said}");
    assert_eq!(pid_in_lock(&machine.home), Some(before));
    assert!(is_alive(before));
    fs::write(go, "").expect("the file should be written");
    // The one who waits still gets the result from the daemon before.
    let result = succeeded(&run.wait_with_output().expect("nook should end"));
    assert!(result.contains("task 1 passed"), "{result}");
    machine.wait_for_daemon_of(NEW, before);
}

#[test]
fn going_back_works_once() {
    let machine = Machine::new();
    let _stop = StopDaemon(&machine.home);
    machine.assert_refused("rollback", "there is no earlier version");
    machine.keep_an_old_one();
    let before = machine.start_daemon();

    let said = succeeded(&machine.nook(&["self", "rollback"]));

    let back = format!(
        "Went back from nook {VERSION} to {OLD}.\nThe daemon starts again with nook {OLD}.\n"
    );
    assert_eq!(said, back);
    assert_eq!(machine.version(), format!("nook {OLD}\n"));
    machine.wait_for_daemon_of(OLD, before);
    // The one that was replaced is kept, but it is not an earlier one.
    let kept = machine.command(machine.kept()).arg("--version").output();
    let kept = succeeded(&kept.expect("nook should run"));
    assert_eq!(kept, format!("nook {VERSION}\n"));
    machine.place_nook(&machine.installed());
    machine.assert_refused("rollback", "there is no earlier version");
}

#[test]
fn going_back_is_refused_if_the_older_version_cannot_read_the_database() {
    let machine = Machine::new();
    machine.keep_an_old_one();
    let repo = TestRepo::init(machine.path("repo"));
    machine.home.register_project("app", repo.path());
    let nook = NookDir::new(machine.home.nook_dir());
    let app: ProjectName = "app".parse().expect("the name is valid");
    drop(EventStore::create(&nook, &app).expect("the store should open"));
    let database = machine.home.nook_dir().join("projects/app/nook.db");
    let database = Connection::open(database).expect("the database should open");
    let version = |step: i64| {
        let now: i64 = database
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("the version should be read");
        let next = now + step;
        database
            .pragma_update(None, "user_version", next)
            .expect("the version should be written");
        next
    };

    let changed = version(1);

    let says = format!("nook stays at {VERSION}, because nook {OLD} cannot read what is there now");
    machine.assert_refused("rollback", &says);
    machine.assert_refused("rollback", &format!("has schema version {changed}"));

    version(-1);
    succeeded(&machine.nook(&["self", "rollback"]));
    assert_eq!(machine.version(), format!("nook {OLD}\n"));
}

/// Answers every client like a daemon of another version with so many active tasks.
fn other_daemon(home: &TempHome, active_tasks: u32) {
    fs::create_dir_all(home.nook_dir()).expect("the directory should be created");
    let socket = NookDir::new(home.nook_dir()).socket();
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(socket).expect("the socket should bind");
    let code = ErrorCode::VersionMismatch {
        daemon_protocol: PROTOCOL_VERSION - 1,
        client_protocol: PROTOCOL_VERSION,
        active_tasks,
    };
    let answer = serde_json::to_string(&Response::error(code, "another version"));
    let answer = answer.expect("a response is JSON");
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.expect("a client should connect"));
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|read| read > 0) {
                // The client may be gone already.
                let _ = writeln!(reader.get_mut(), "{answer}");
            }
        }
    });
}

#[test]
fn there_is_no_second_update_while_tasks_run_with_the_version_before() {
    let machine = Machine::new();
    machine.publish_new();
    other_daemon(&machine.home, 2);
    machine.assert_refused(
        "update",
        "2 task(s) or lead(s) are still active with the version before",
    );

    // Going back is possible, and the daemon goes on until then too.
    machine.keep_an_old_one();
    let said = succeeded(&machine.nook(&["self", "rollback"]));
    assert!(said.contains("2 task(s) or lead(s) are active."), "{said}");

    machine.place_nook(&machine.installed());
    other_daemon(&machine.home, 0);
    let said = succeeded(&machine.nook(&["self", "update"]));
    assert!(said.contains("The daemon starts again"), "{said}");
}

#[test]
fn the_agent_of_an_older_daemon_asks_through_the_program_that_was_replaced() {
    let machine = Machine::new();
    other_daemon(&machine.home, 1);
    let message = json!({
        "session_id": "s", "transcript_path": "/t", "cwd": "/w", "hook_event_name": "PreToolUse",
        "tool_name": "Bash", "tool_input": { "command": "true" }, "tool_use_id": "call-1",
    })
    .to_string();
    let input = machine.path("input.json");
    fs::write(&input, &message).expect("the input should be written");
    let ask = |program: PathBuf| {
        let mut hook = machine.command(program);
        hook.args(["hook", "claude-code", "--limit-ms", "20000"])
            .env("NOOK_HOOK_DIR", machine.home.nook_dir())
            .env("NOOK_HOOK_SECRET", "secret")
            .stdin(fs::File::open(&input).expect("the input should open"));
        hook.output().expect("nook should run")
    };
    let is_refused = |output: &Output| {
        let error = stderr_of(output);
        assert_eq!(output.status.code(), Some(2), "{error}");
        let reason = "the daemon is of another version of nook.";
        assert!(error.contains(reason), "{error}");
    };
    is_refused(&ask(machine.installed()));

    write_executable(
        &machine.kept(),
        "#!/bin/sh\necho \"$* $NOOK_HOOK_SECRET\"\ncat >&2\nexit 7\n",
    );
    let answer = ask(machine.installed());
    assert_eq!(answer.status.code(), Some(7), "{}", stderr_of(&answer));
    assert_eq!(
        stdout_of(&answer),
        "hook claude-code --limit-ms 20000 secret\n"
    );
    assert_eq!(stderr_of(&answer), message);
    for option in ["--at-end", "--at-prompt"] {
        let mut hook = machine.command(machine.installed());
        hook.args(["hook", "claude-code", option, "--limit-ms", "20000"])
            .env("NOOK_HOOK_DIR", machine.home.nook_dir())
            .env("NOOK_HOOK_SECRET", "secret")
            .stdin(fs::File::open(&input).expect("the input should open"));
        let answer = hook.output().expect("nook should run");
        assert_eq!(
            stdout_of(&answer),
            format!("hook claude-code --limit-ms 20000 {option} secret\n")
        );
    }

    // The replaced one does not ask itself without an end.
    fs::remove_file(machine.kept()).expect("the link should be removed");
    machine.place_nook(&machine.kept());
    is_refused(&ask(machine.kept()));
    is_refused(&ask(machine.installed()));
}

#[test]
fn the_lead_of_an_older_daemon_makes_tasks_with_the_program_that_was_replaced() {
    let machine = Machine::new();
    other_daemon(&machine.home, 1);
    let call = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "add_task", "arguments": { "title": "T", "prompt": "P" } },
    });
    let input = machine.path("input.json");
    fs::write(&input, call.to_string()).expect("the input should be written");
    let serve = |program: PathBuf| {
        let mut tools = machine.command(program);
        tools
            .arg("lead-tools")
            .env("NOOK_HOOK_DIR", machine.home.nook_dir())
            .env("NOOK_HOOK_SECRET", "secret")
            .stdin(fs::File::open(&input).expect("the input should open"));
        succeeded(&tools.output().expect("nook should run"))
    };
    let refuses = |answer: &str| {
        let says = "No task was made: the daemon is of another version of nook";
        assert!(answer.contains(says), "{answer}");
    };
    refuses(&serve(machine.installed()));

    write_executable(
        &machine.kept(),
        "#!/bin/sh\necho \"$* $NOOK_HOOK_SECRET\"\ncat\n",
    );
    let answer = serve(machine.installed());
    assert_eq!(answer, format!("lead-tools secret\n{call}"));

    // The replaced one does not start itself without an end.
    fs::remove_file(machine.kept()).expect("the script should be removed");
    machine.place_nook(&machine.kept());
    refuses(&serve(machine.kept()));
    refuses(&serve(machine.installed()));
}

/// The secret of a lead is worth nothing without its daemon, and no other one is started for it.
#[test]
fn a_lead_without_its_daemon_is_told_that_no_task_was_made() {
    let machine = Machine::new();
    let call = json!({
        "id": 1, "method": "tools/call",
        "params": { "name": "add_task", "arguments": { "title": "T", "prompt": "P" } },
    });
    let input = machine.path("input.json");
    fs::write(&input, call.to_string()).expect("the input should be written");
    let serve = |variables: &[(&str, &Path)]| {
        let mut tools = machine.command(machine.installed());
        tools
            .arg("lead-tools")
            .env_remove("NOOK_HOOK_DIR")
            .env_remove("NOOK_HOOK_SECRET")
            .envs(variables.iter().copied())
            .stdin(fs::File::open(&input).expect("the input should open"));
        succeeded(&tools.output().expect("nook should run"))
    };
    // It stays after an update, and is only for a daemon that still runs as that version.
    let kept = machine.kept();
    let its_dir = kept.parent().expect("it is in a directory");
    fs::create_dir_all(its_dir).expect("the directory should be made");
    write_executable(&kept, "#!/bin/sh\necho 'the old one'\n");
    let secret = ("NOOK_HOOK_SECRET", Path::new("secret"));
    let dir = machine.home.nook_dir();
    for (variables, why) in [
        (vec![], "there is no NOOK_HOOK_SECRET"),
        (vec![secret], "there is no NOOK_HOOK_DIR"),
        (
            vec![secret, ("NOOK_HOOK_DIR", &*dir)],
            "the daemon does not run",
        ),
    ] {
        let answer = serve(&variables);
        let says = format!("No task was made: {why}");
        assert!(answer.contains(&says), "{answer}");
    }
    assert!(!NookDir::new(&dir).socket().exists());
}

fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.expect("it is after 1970").as_secs()
}

/// The machine of somebody who types commands. Each request to the source of the releases is a
/// line in the file `asked`.
struct Person(Machine);

impl Person {
    /// `before_answer` runs before each answer.
    fn new(before_answer: &str) -> Self {
        Self::at(Machine::with_the_build(), before_answer)
    }

    fn at(machine: Machine, before_answer: &str) -> Self {
        fs::create_dir_all(machine.home.nook_dir()).expect("the directory should be created");
        fs::write(
            machine.path("files/nook.rb"),
            format!("class Nook < Formula\n  version \"{NEW}\"\nend\n"),
        )
        .expect("the formula should be written");
        let asked = machine.path("asked");
        machine.before_curl(&format!(
            "echo \"$*\" >> '{}'\n{before_answer}",
            asked.display()
        ));
        Self(machine)
    }

    fn state_file(&self) -> PathBuf {
        self.0.home.nook_dir().join("update-check.json")
    }

    /// What nook knows about the newest version.
    fn state(&self) -> Value {
        let text = fs::read(self.state_file()).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    /// Makes nook know since `age` seconds that there is a newer version, and not have told it.
    fn knows_since(&self, age: u64) -> Value {
        let state = json!({ "asked_at": now() - age, "newest": [99, 0, 0], "is_told": false });
        fs::write(self.state_file(), state.to_string()).expect("the state should be written");
        state
    }

    /// `nook status`, which fails outside of a project before it needs the daemon.
    fn status(&self) -> Command {
        let mut nook = self.0.command(self.0.installed());
        nook.arg("status").env_remove("NOOK_NO_UPDATE_CHECK");
        nook
    }

    /// What a command prints on a terminal until it ends.
    fn types(command: Command) -> String {
        let mut terminal = Terminal::spawn(command, &TerminalOptions::default().size(24, 200));
        let status = terminal.wait_for_exit(LONG);
        let said = String::from_utf8(terminal.output()).expect("the output is UTF-8");
        assert!(status.code().is_some(), "{status}: {said}");
        said
    }

    fn requests(&self) -> Vec<String> {
        let asked = fs::read_to_string(self.0.path("asked")).unwrap_or_default();
        asked.lines().map(str::to_owned).collect()
    }

    /// Waits until there is an answer that nobody was told yet.
    fn wait_for_answer(&self) {
        wait_until(LONG, || {
            let state = self.state();
            if state["newest"] == json!([99, 0, 0]) && state["is_told"] == false {
                Ok(())
            } else {
                Err(state)
            }
        });
    }
}

const LINE: &str = "nook 99.0.0 is available, and this is ";

#[test]
fn a_newer_version_is_asked_for_once_a_day_and_told_in_one_line() {
    let person = Person::new("");
    let first = Person::types(person.status());
    assert!(first.contains("Error: "), "{first}");
    assert!(!first.contains("available"), "{first}");
    person.wait_for_answer();

    let second = Person::types(person.status());
    let line = format!("{LINE}{VERSION}. Run `nook self update` to get it.\r\n");
    assert!(second.ends_with(&line), "{second}");
    assert_eq!(second.matches("available").count(), 1, "{second}");
    let third = Person::types(person.status());
    assert!(!third.contains("available"), "{third}");
    let requests = person.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    // It says nothing but the address and the name of nook.
    let formula = person.0.path("files/nook.rb");
    let sent = &requests[0];
    assert!(sent.contains("--user-agent nook --output "), "{sent}");
    let address = format!("file://{}", formula.display());
    assert!(sent.ends_with(&address), "{sent}");

    // Whether somebody asks again is written down before the command ends.
    let known = person.knows_since(23 * 60 * 60);
    Person::types(person.status());
    assert_eq!(person.state()["asked_at"], known["asked_at"]);
    let known = person.knows_since(25 * 60 * 60);
    Person::types(person.status());
    assert_ne!(person.state()["asked_at"], known["asked_at"]);
    person.wait_for_answer();
    assert_eq!(person.requests().len(), 2);
}

#[test]
fn a_command_does_not_wait_for_the_answer() {
    let person = Person::new(&wait_until_exists("\"$HOME/go\""));

    Person::types(person.status());

    // The command has ended, and there is no answer yet.
    assert_eq!(person.state()["newest"], Value::Null);
    fs::write(person.0.path("go"), "").expect("the file should be written");
    person.wait_for_answer();
}

#[test]
fn no_setting_no_variable_and_no_script_sees_the_line_or_asks() {
    let person = Person::new("");
    // Each of these would ask, and would tell what is known.
    let known = person.knows_since(25 * 60 * 60);
    let says_nothing = |why: &str, said: &str| {
        assert!(said.contains("Error: "), "{why}: {said}");
        assert!(!said.contains("available"), "{why}: {said}");
        assert_eq!(person.state(), known, "{why}");
    };
    let mut json = person.status();
    json.arg("--json");
    says_nothing("--json", &Person::types(json));
    for (name, value) in [("NOOK_NO_UPDATE_CHECK", "1"), ("NOOK_TASK_ID", "7")] {
        let mut nook = person.status();
        nook.env(name, value);
        says_nothing(name, &Person::types(nook));
    }
    let nook = person.0.installed();
    for (why, script) in [
        ("a script", "\"$NOOK\" status; exit $?"),
        ("the output", "exec \"$NOOK\" status > \"$HOME/out\""),
        // Without the terminal, but with what it would have said there.
        (
            "the errors",
            "echo 'Error: '; exec \"$NOOK\" status 2> \"$HOME/errors\"",
        ),
    ] {
        let mut sh = person.0.command("/bin/sh");
        sh.args(["-c", script])
            .env("NOOK", &nook)
            .env_remove("NOOK_NO_UPDATE_CHECK");
        says_nothing(why, &Person::types(sh));
    }
    let errors = fs::read_to_string(person.0.path("errors")).expect("the errors were written");
    says_nothing("the file of the errors", &errors);

    let settings = person.0.home.nook_dir().join("nook.toml");
    fs::write(&settings, "[update]\ncheck = false\n").expect("the settings should be written");
    says_nothing("the setting", &Person::types(person.status()));
    fs::remove_file(settings).expect("the settings should be removed");

    // An empty variable is as none.
    let mut nook = person.status();
    nook.env("NOOK_NO_UPDATE_CHECK", "");
    let said = Person::types(nook);
    assert!(said.contains(LINE), "{said}");
    person.wait_for_answer();
    assert_eq!(person.requests().len(), 1);
}

#[test]
fn the_line_names_the_command_of_homebrew_for_its_nook() {
    // Where the file itself is decides.
    let person = Person::at(Machine::new(), "");
    person.knows_since(0);
    let cellar = person.0.path("Cellar");
    fs::create_dir(&cellar).expect("the directory should be created");
    fs::rename(person.0.installed(), cellar.join("nook")).expect("nook should be moved");
    symlink(cellar.join("nook"), person.0.installed()).expect("the link should be made");

    let said = Person::types(person.status());

    assert!(
        said.contains("Run `brew upgrade nook` to get it."),
        "{said}"
    );
}
