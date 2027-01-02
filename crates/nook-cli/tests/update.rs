//! Tests of `nook self update` and `nook self rollback`, and of the line that says that there is a
//! newer version. No test uses the network: `scripts/release.sh` makes fake releases in a
//! directory.

mod common;

#[path = "update/app.rs"]
mod app;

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
use nook_core::records::store::EventStore;
use nook_core::repository::project::ProjectName;
use nook_core::service::protocol::{ErrorCode, PROTOCOL_VERSION, Response};
use nook_core::system::paths::NookDir;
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
/// What `nook --version` of this build says.
const SAYS: &str = concat!("nook ", env!("NOOK_SAYS_VERSION"), "\n");
const NEW: &str = "99.0.0";
const OLD: &str = "0.0.9";
/// The file in the data directory about newer versions.
const KNOWN: &str = "update-check.json";
const TARGETS: [&str; 3] = [
    "aarch64-apple-darwin",
    "aarch64-unknown-linux-musl",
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
const APP_ARCHIVE: &str = "nook-app-aarch64-apple-darwin.tar.gz";
/// Names the one build for developers that replaces itself.
const REPLACES_BUILD: &str = "NOOK_TEST_REPLACES_BUILD";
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

fn archive() -> String {
    let system = if cfg!(target_os = "macos") {
        "apple-darwin"
    } else {
        "unknown-linux-musl"
    };
    format!("nook-{ARCH}-{system}.tar.gz")
}

/// The files depend only on these `parts` and the code of this file. Only the first test with them
/// runs `fill`, also in a later run of the tests. The files are only for copies, so no test sees
/// what another one does to its own.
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

/// The nook of this build is in `~/.local/bin`, a release in `files`, and programs that come first
/// in `PATH` in `bin`.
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

    /// An update replaces files and writes into none, so the file of [`OwnNook`] stays as it is.
    fn place_nook(&self, place: &Path) {
        self.own().place(place);
    }

    /// Another process writes the file, because Linux runs none that a child of another test may
    /// still hold open.
    fn place(&self, program: &Path, place: &Path) {
        let mut install = self.home.command("install");
        let copied = install.args(["-m", "755"]).args([program, place]).output();
        succeeded(&copied.expect("install should run"));
    }

    /// The program is one file, unlike that of [`write_executable`], because nook copies it.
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

    /// Without the links.
    fn build(&self) -> PathBuf {
        fs::canonicalize(self.installed()).unwrap_or_default()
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
            .env(REPLACES_BUILD, self.build())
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

    fn version(&self) -> String {
        succeeded(&self.nook(&["--version"]))
    }

    /// It writes down how it is started and otherwise is the nook of this build. It names no home,
    /// so all tests can have the same release of it.
    fn fake_nook(version: &str) -> String {
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo nook {version}; exit; fi\n\
             echo \"$*\" >> \"$HOME/runs-{version}\"\nexec \"$HOME/real\" \"$@\"\n"
        )
    }

    fn runs(&self, version: &str) -> PathBuf {
        self.path(&format!("runs-{version}"))
    }

    fn release(&self, args: &[&str]) {
        let mut script = self.command("bash");
        succeeded(&script.arg(RELEASE).args(args).output().expect("it runs"));
    }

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
            fs::write(new.join(APP_ARCHIVE), "no test opens it").expect("it should be written");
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

    /// What is known of newer versions.
    fn known(&self) -> Value {
        let text = fs::read(self.home.nook_dir().join(KNOWN)).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    fn publish_new(&self) {
        self.publish(NEW, &Self::fake_nook(NEW));
    }

    /// The script has the address in `$url` and the file to write in `$file`.
    fn before_curl(&self, script: &str) {
        let curl = format!(
            "#!/bin/sh\nfor url; do\n[ \"$last\" = --output ] && file=$url\nlast=$url\ndone\n\
             {script}\nPATH=\"$REAL_PATH\" exec curl \"$@\"\n"
        );
        write_executable(&self.path("bin/curl"), &curl);
    }

    #[track_caller]
    fn assert_refused(&self, action: &str, says: &str) {
        let kept = fs::read(self.kept()).ok();

        let output = self.nook(&["self", action]);

        let error = stderr_of(&output);
        assert!(!output.status.success(), "{says}: {}", stdout_of(&output));
        assert!(error.contains(says), "{says}: {error}");
        assert_eq!(self.version(), SAYS, "{says}");
        assert_eq!(names_in(&self.path(".local/bin")), ["nook"], "{says}");
        assert_eq!(names_in(&self.path("tmp")), [""; 0], "{says}");
        assert!(fs::read(self.kept()).ok() == kept, "{says}");
    }

    fn keep_an_old_one(&self) {
        fs::create_dir_all(self.home.nook_dir()).expect("the directory should be created");
        self.place_text(&Self::fake_nook(OLD), &self.kept());
    }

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
        assert_eq!(machine.version(), SAYS);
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
    machine.assert_refused("update", "install nook in a directory of your own");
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
        assert_eq!(machine.version(), SAYS);
    }
}

#[test]
fn a_build_for_developers_says_what_to_do_instead_of_an_update() {
    let machine = Machine::new();
    machine.keep_an_old_one();
    machine.publish_new();
    for action in ["update", "rollback"] {
        for named in [None, Some("/another/build")] {
            let mut nook = machine.command(machine.installed());
            nook.args(["self", action]).env_remove(REPLACES_BUILD);
            nook.envs(named.map(|build| (REPLACES_BUILD, build)));

            let output = nook.output().expect("nook should run");

            let error = stderr_of(&output);
            assert!(!output.status.success(), "{action}: {error}");
            assert!(error.contains("Build it again from newer code"), "{error}");
            assert_eq!(machine.version(), SAYS);
        }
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

/// The agent waits for the file `go`. Returns `nook`, which waits for the result, once the agent
/// runs.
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

    assert!(
        said.contains("1 task(s), lead(s), or terminal(s) are active."),
        "{said}"
    );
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
        "1 task(s), lead(s), or terminal(s) are active. The daemon goes on with the version before \
         until they have ended, and then starts again with nook {NEW}. If you do not want to wait \
         for a lead, go to it with `nook lead`, or end its conversation with `nook lead clear`. \
         `nook terminal --close` ends the terminal of a project, and `nook terminal <task-id> \
         --close` that of a task. If they cannot reach the daemon now, `nook daemon stop` ends all \
         that is active.\n"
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
    assert_eq!(kept, SAYS);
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

/// An older nook that refuses a database that has the version of this one.
#[test]
fn a_person_can_go_back_to_what_was_there_before_the_update() {
    let machine = Machine::new();
    let nook = NookDir::new(machine.home.nook_dir());
    let [app, web] = ["app", "web"].map(|name| {
        let repo = TestRepo::init(machine.path(name));
        machine.home.register_project(name, repo.path());
        let project: ProjectName = name.parse().expect("the name is valid");
        drop(EventStore::create(&nook, &project).expect("the store should open"));
        nook.project_dir(&project)
    });
    fs::write(app.join("nook-before-update.db"), "as it was").expect("it should be written");
    let database = Connection::open(web.join("nook.db")).expect("the database should open");
    let version: i64 = database
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("the version should be read");
    let said_after = |error: &str| {
        let refuse = format!("echo \"Error: nook.db {error}\" >&2; exit 1");
        let kept =
            format!("#!/bin/sh\n[ \"$1\" != --version ] || exec echo nook {OLD}\n{refuse}\n");
        machine.place_text(&kept, &machine.kept());
        let said = stderr_of(&machine.nook(&["self", "rollback"]));
        let (_, more) = said.split_once(error).expect("it says why");
        more.to_owned()
    };

    assert_eq!(said_after("is damaged"), "\n");

    let more = said_after(&format!(
        "has schema version {version}, but this nook supports up to 1; upgrade nook"
    ));
    let (_, copied) = more.split_once("(copied at ").expect("it says when");
    let (time, _) = copied.split_once(')').expect("the time ends");
    let files = "move away `nook.db`, and `nook.db-wal` and `nook.db-shm` if they are there";
    let says = format!(
        "

You can still go back, but you lose every task and every change since the update:

  1. Run `nook daemon stop`. It ends every task that is active.
  2. In each of these directories, {files}. Then rename `nook-before-update.db`, the copy from \
         before the update, to `nook.db`.
     {} (copied at {time})
  3. In each of these directories, {files}. There is no copy, because the database was made after \
         the update, or the copy was deleted. nook {OLD} then knows no task of the project.
     {}
  4. Run `nook self rollback` again. Run no other nook command before that, because it would start \
         the newer daemon, which changes the databases again.
",
        app.display(),
        web.display()
    );
    assert_eq!(more, says);
}

/// 0.1.0 would use `~/.nook`, and show another board.
#[test]
fn going_back_to_a_version_that_looks_for_the_data_elsewhere_is_refused() {
    let machine = Machine::new();
    machine.keep_an_old_one();
    let other = machine.path("other");
    fs::create_dir(&other).expect("the directory should be created");
    let kept = NookDir::new(other.clone()).replaced_program();
    fs::copy(machine.kept(), kept).expect("the program should be copied");
    let rollback = |data_dir: &Path| {
        let mut nook = machine.command(machine.installed());
        nook.args(["self", "rollback"])
            .env("NOOK_DATA_DIR", data_dir);
        nook.output().expect("nook should run")
    };

    let refused = rollback(&other);

    let says = format!(
        "because nook {OLD} does not know NOOK_DATA_DIR. It would use the `.nook` in your home \
         directory, and not {}.",
        other.display()
    );
    assert!(stderr_of(&refused).contains(&says), "{refused:?}");
    assert_eq!(machine.version(), SAYS);
    succeeded(&rollback(&machine.home.nook_dir()));
    assert_eq!(machine.version(), format!("nook {OLD}\n"));
}

/// Answers every client like a daemon of another version.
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
        "2 task(s), lead(s), or terminal(s) are still active with the version before",
    );

    machine.keep_an_old_one();
    let said = succeeded(&machine.nook(&["self", "rollback"]));
    assert!(
        said.contains("2 task(s), lead(s), or terminal(s) are active."),
        "{said}"
    );

    machine.place_nook(&machine.installed());
    other_daemon(&machine.home, 0);
    let mut lock = File::create(machine.home.nook_dir().join("daemon.lock")).unwrap();
    lock.lock().expect("nobody else has the lock");
    write!(lock, "4711").expect("the number should be written");
    let said = succeeded(&machine.nook(&["self", "update"]));
    assert!(said.contains("The daemon starts again"), "{said}");
    // It has nothing to wait for.
    assert_eq!(machine.known()["waits"], Value::Null);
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

    // The replaced one does not ask itself without an end.
    fs::remove_file(machine.kept()).expect("the link should be removed");
    machine.place_nook(&machine.kept());
    is_refused(&ask(machine.kept()));
    is_refused(&ask(machine.installed()));
}

fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.expect("it is after 1970").as_secs()
}

/// Each request to the source of the releases is a line in the file `asked`.
struct Person(Machine);

impl Person {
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
        self.0.home.nook_dir().join(KNOWN)
    }

    fn state(&self) -> Value {
        self.0.known()
    }

    /// The `age` is in seconds. Nook has not told that there is a newer version.
    fn knows_since(&self, age: u64) -> Value {
        let state = json!({ "asked_at": now() - age, "newest": [99, 0, 0], "is_told": false });
        fs::write(self.state_file(), state.to_string()).expect("the state should be written");
        state
    }

    /// This fails outside of a project before it needs the daemon.
    fn status(&self) -> Command {
        let mut nook = self.0.command(self.0.installed());
        nook.arg("status").env_remove("NOOK_NO_UPDATE_CHECK");
        nook
    }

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

    /// Those for the newest version.
    fn questions(&self) -> Vec<String> {
        let mut all = self.requests();
        all.retain(|request| request.ends_with("/nook.rb"));
        all
    }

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
    assert_eq!(requests.len(), 2, "{requests:?}");
    // They say nothing but the address and the name of nook.
    for (sent, file) in requests.iter().zip(["nook.rb", "release.json"]) {
        assert!(sent.contains("--user-agent nook --output "), "{sent}");
        let address = format!("file://{}", person.0.path("files").join(file).display());
        assert!(sent.ends_with(&address), "{sent}");
    }

    // Whether somebody asks again is written down before the command ends.
    let known = person.knows_since(23 * 60 * 60);
    Person::types(person.status());
    assert_eq!(person.state()["asked_at"], known["asked_at"]);
    let known = person.knows_since(25 * 60 * 60);
    Person::types(person.status());
    assert_ne!(person.state()["asked_at"], known["asked_at"]);
    person.wait_for_answer();
    assert_eq!(person.questions().len(), 2);
}

#[test]
fn a_command_does_not_wait_for_the_answer() {
    let person = Person::new(&wait_until_exists("\"$HOME/go\""));

    Person::types(person.status());

    assert_eq!(person.state()["newest"], Value::Null);
    fs::write(person.0.path("go"), "").expect("the file should be written");
    person.wait_for_answer();
}

#[test]
fn without_an_answer_somebody_asks_again_after_an_hour() {
    let person = Person::new("exit 7");
    person.knows_since(25 * 60 * 60);
    let mut ask = person.0.command(person.0.installed());

    let output = ask.args(["self", "ask"]).output();

    let output = output.expect("nook should run");
    assert!(!output.status.success());
    let asked_at = person.state()["asked_at"].as_u64();
    let age = now() - asked_at.expect("it is a time");
    let hour = 60 * 60;
    assert!((23 * hour..24 * hour).contains(&age), "{age}");
}

#[test]
fn a_build_for_developers_neither_tells_nor_asks() {
    let person = Person::new("");
    let known = person.knows_since(25 * 60 * 60);
    let mut nook = person.status();
    nook.env_remove(REPLACES_BUILD);

    let said = Person::types(nook);

    assert!(!said.contains("available"), "{said}");
    assert_eq!(person.state(), known);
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
    assert_eq!(person.questions().len(), 1);
}

#[test]
fn the_words_of_a_release_come_from_its_page_on_github() {
    let person = Person::new("");
    let machine = &person.0;
    let release = json!({ "tag_name": "v99.0.0", "body": "Faster", "assets": [] });
    fs::write(machine.path("files/v99.0.0"), release.to_string()).expect("it should be written");
    // Takes the files from the directory, so nothing reaches the network.
    machine.before_curl(&format!(
        "echo \"$*\" >> '{}'; exec cp '{}'/\"${{url##*/}}\" \"$file\"",
        machine.path("asked").display(),
        machine.path("files").display()
    ));
    let mut ask = machine.command(machine.installed());
    ask.args(["self", "ask"]).env_remove("NOOK_DOWNLOAD_URL");

    succeeded(&ask.output().expect("nook should run"));

    let notes = json!({ "version": [99, 0, 0], "text": "Faster" });
    assert_eq!(person.state()["notes"], notes);
    let requests = person.requests();
    let page = "https://api.github.com/repos/yournook/nook/releases/tags/v99.0.0";
    assert!(requests[1].ends_with(page), "{requests:?}");
    assert!(requests[1].contains("--max-filesize"), "{requests:?}");

    machine.publish(VERSION, &Machine::fake_nook(VERSION));
    let output = machine
        .command(machine.installed())
        .args(["self", "ask"])
        .env_remove("NOOK_DOWNLOAD_URL")
        .output();
    succeeded(&output.expect("nook should run"));
    // It is here already, so nobody has to read what is new in it.
    assert_eq!(person.requests().len(), requests.len() + 1);
}

fn steps_of(output: &Output) -> Vec<Value> {
    let said = stdout_of(output);
    let steps = said.lines().map(serde_json::from_str);
    steps.map(|step| step.expect("a step is JSON")).collect()
}

/// What a screen reads is between two versions, so it stays as it is.
#[test]
fn a_screen_reads_the_steps_of_an_update() {
    let machine = Machine::new();
    let failed = machine.nook(&["self", "update", "--steps"]);
    assert!(!failed.status.success());
    let steps = steps_of(&failed);
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(steps[0]["step"], "failed");
    let why = steps[0]["why"].as_str().expect("it says why");
    assert!(why.starts_with("could not download file://"), "{why}");
    machine.publish_new();

    let steps = steps_of(&machine.nook(&["self", "update", "--steps"]));

    let expected = [
        json!({ "step": "downloading", "version": NEW, "of": "nook" }),
        json!({ "step": "checking" }),
        json!({ "step": "replacing", "of": "nook" }),
        json!({
            "step": "updated", "version": NEW, "active_tasks": 0, "problem": null,
        }),
    ];
    assert_eq!(steps, expected);
    // The next screen offers no other one, and older versions read this file too.
    assert_eq!(machine.known()["newest"], json!([99, 0, 0]));
}

#[test]
fn a_second_update_at_the_same_time_keeps_the_version_to_go_back_to() {
    let machine = Machine::new();
    machine.publish_new();
    let waits = wait_until_exists("\"$HOME/go\"");
    machine.before_curl(&format!("touch \"$HOME/asked\"; {waits}"));
    let update = || {
        let mut nook = machine.command(machine.installed());
        nook.args(["self", "update"]).stdout(Stdio::piped());
        nook.spawn().expect("nook should run")
    };
    let first = update();
    wait_until(LONG, || {
        let has_asked = machine.path("asked").exists();
        has_asked.then_some(()).ok_or("nobody has asked")
    });
    let lock = File::open(machine.home.nook_dir().join("update.lock"));
    let lock = lock.expect("the lock should be there");
    assert!(lock.try_lock().is_err(), "the first update holds the lock");
    let second = update();

    fs::write(machine.path("go"), "").expect("the file should be written");

    let mut said = [first, second].map(|update| {
        let output = update.wait_with_output().expect("nook should end");
        succeeded(&output)
    });
    said.sort();
    assert!(said[0].starts_with("Downloading"), "{said:?}");
    let up_to_date = format!("nook {NEW} is up to date. The newest release is {NEW}.\n");
    assert_eq!(said[1], up_to_date);
    let kept = machine.command(machine.kept()).arg("--version").output();
    assert_eq!(succeeded(&kept.expect("nook should run")), SAYS);
}

#[test]
fn a_new_version_says_whether_its_screen_could_work_with_the_daemon() {
    let machine = Machine::with_the_build();
    succeeded(&machine.nook(&["self", "can-open"]));
    assert!(!machine.home.nook_dir().exists(), "no daemon was started");
    other_daemon(&machine.home, 0);
    succeeded(&machine.nook(&["self", "can-open"]));
    other_daemon(&machine.home, 2);

    let refused = machine.nook(&["self", "can-open"]);

    assert!(!refused.status.success());
    let error = stderr_of(&refused);
    assert!(
        error.contains("2 task(s), lead(s), or terminal(s) are active"),
        "{error}"
    );
}

/// On a board that the person looks at, with a task that runs all the time.
#[test]
fn one_press_in_the_terminal_ui_leads_to_the_new_version_and_the_task_goes_on() {
    let machine = Machine::new();
    let _stop = StopDaemon(&machine.home);
    machine.publish_new();
    let release = json!({ "body": "Tasks are\u{1b}[31m faster" });
    fs::write(machine.path("files/release.json"), release.to_string())
        .expect("the notes should be written");
    let go = machine.path("go");
    let run = start_task(&machine, &go);
    let before = pid_in_lock(&machine.home).expect("the daemon should run");
    let mut nook = machine.command(machine.installed());
    nook.env_remove("NOOK_NO_UPDATE_CHECK");
    let mut screen = Terminal::spawn(nook, &TerminalOptions::default().size(34, 120));

    screen.wait_for_text(LONG, &format!("nook {NEW} is there"));
    screen.send(b"\r");
    screen.wait_for_text(LONG, "Task 1 ·");
    screen.send(b"q");
    screen.wait_for_text(LONG, &format!("nook {NEW} is there"));
    screen.send(b"V");
    screen.wait_for_text(
        LONG,
        "1 task, lead, or terminal is active on this computer.",
    );
    screen.wait_for_text(LONG, "Tasks are\\u{1b}[31m faster");
    screen.send(b"\r");

    // The same process is the new program now.
    wait_until(LONG, || {
        let runs = fs::read_to_string(machine.runs(NEW)).unwrap_or_default();
        let starts = runs.contains("--open-at=project=app task=1\n");
        starts.then_some(()).ok_or(runs)
    });
    screen.wait_for_text(LONG, "Needs you");
    assert_eq!(pid_in_lock(&machine.home), Some(before));
    // The line on the screens says it until the daemon has changed.
    let waits = json!({ "daemon": before.as_raw_nonzero(), "version": [99, 0, 0] });
    assert_eq!(machine.known()["waits"], waits);
    fs::write(go, "").expect("the file should be written");
    let result = succeeded(&run.wait_with_output().expect("nook should end"));
    assert!(result.contains("task 1 passed"), "{result}");
    machine.wait_for_daemon_of(NEW, before);
    screen.send(b"qq");
    assert!(screen.wait_for_exit(LONG).success());
}

#[test]
fn after_a_failed_update_the_terminal_ui_says_why_and_goes_on() {
    let machine = Machine::new();
    let _stop = StopDaemon(&machine.home);
    machine.publish_new();
    let archive = machine.path("files").join(archive());
    fs::write(&archive, "damaged").expect("the archive should be written");
    let mut nook = machine.command(machine.installed());
    nook.env_remove("NOOK_NO_UPDATE_CHECK");
    let mut screen = Terminal::spawn(nook, &TerminalOptions::default().size(34, 120));
    screen.wait_for_text(LONG, &format!("nook {NEW} is there"));
    screen.send(b"V");
    screen.wait_for_text(LONG, "Nothing is active");

    screen.send(b"\r");

    screen.wait_for_text(LONG, "The update did not work");
    screen.wait_for_text(LONG, "is wrong, so nook was not changed.");
    assert_eq!(machine.version(), SAYS);
    screen.esc_until_gone(LONG, "The update did not work");
    screen.wait_for_text(LONG, &format!("nook {NEW} is there"));
    screen.send(b"qq");
    assert!(screen.wait_for_exit(LONG).success());
}
