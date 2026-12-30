//! Tests of `nook --host` with the OpenSSH of this machine.
//!
//! `ssh` and `sshd` are the real ones. The test listens on a port of the loopback interface, and
//! starts an `sshd` for each connection. So it can cut every one, as a network that is gone
//! does. The other machine is another home on this one.

mod common;

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, File};
use std::io::{BufRead as _, BufReader, Read, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{DirBuilderExt as _, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;

use common::{LONG, StopDaemon, fail, open_gate, pid_in_lock, repo, succeed};
use nook_core::protocol::{ErrorCode, PROTOCOL_VERSION, Request, Response};
use nook_test_support::{
    TempHome, Terminal, TerminalOptions, wait_until, wait_until_exists, write_executable,
};
use rustix::process::{Pid, Signal, kill_process};

const NOOK: &str = env!("CARGO_BIN_EXE_nook");
const SSHD: &str = "/usr/sbin/sshd";
/// The directories in which nook is looked for beside the `PATH`. The user of this machine can
/// have a nook in them.
const OTHER_DIRS: &str = ":/usr/local/bin:/opt/homebrew/bin:/home/linuxbrew/.linuxbrew/bin";

/// Every connection between the two machines, or `None` while there is no network.
type Network = Arc<Mutex<Option<Vec<TcpStream>>>>;

struct Fixture {
    here: TempHome,
    /// The home on the other machine, which `ssh` knows as `there`.
    there: TempHome,
    network: Network,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // This ends each `ssh` that would keep its connection for the next command.
        self.cut();
        if thread::panicking() {
            let log = fs::read_to_string(self.there.path().join("sshd.log"));
            eprintln!("sshd said:\n{}", log.unwrap_or_default());
        }
    }
}

fn text_of(path: &Path) -> &str {
    path.to_str().expect("the path is UTF-8")
}

impl Fixture {
    /// Another machine that has no nook yet.
    fn without_nook() -> Self {
        let fixture = Self {
            here: TempHome::new(),
            there: TempHome::new(),
            network: Arc::new(Mutex::new(Some(Vec::new()))),
        };
        for home in [&fixture.here, &fixture.there] {
            fs::create_dir(home.path().join("bin")).expect("the directory should be created");
            fs::create_dir(home.path().join("repo")).expect("the directory should be created");
        }
        fixture.set_up_ssh();
        fixture
    }

    fn new() -> Self {
        let fixture = Self::without_nook();
        symlink(NOOK, fixture.nook_there()).expect("the link should be created");
        fixture
    }

    /// The program that `nook` is on the other machine.
    fn nook_there(&self) -> PathBuf {
        let dir = self.there.path().join(".local/bin");
        fs::create_dir_all(&dir).expect("the directory should be created");
        dir.join("nook")
    }

    fn set_up_ssh(&self) {
        let (here, there) = (self.here.path(), self.there.path());
        for key in [here.join("key"), there.join("host-key")] {
            let mut keygen = Command::new("ssh-keygen");
            keygen
                .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                .arg(key);
            succeed(&keygen.output().expect("ssh-keygen should run"));
        }

        // What `sshd` runs instead of what `ssh` asks for: the same with the environment of
        // the other machine.
        let mut script = "#!/bin/sh\n".to_owned();
        for (name, value) in self.there.command("").get_envs() {
            let name = name.to_str().expect("the name is UTF-8");
            match value.map(OsStr::to_str) {
                Some(value) => {
                    let value = value.expect("the value is UTF-8").replace('\'', r"'\''");
                    writeln!(script, "export {name}='{value}'").expect("a string takes it");
                }
                None => writeln!(script, "unset {name}").expect("a string takes it"),
            }
        }
        let path = format!("{}/bin:/usr/bin:/bin:/usr/sbin:/sbin", there.display());
        write!(
            script,
            "export SHELL=/bin/sh PATH='{path}'\ncd\n\
             exec /bin/sh -c \"$(printf '%s' \"$SSH_ORIGINAL_COMMAND\" | sed 's|{OTHER_DIRS}||')\"\n"
        )
        .expect("a string takes it");
        write_executable(&there.join("shell"), &script);
        let for_server = format!(
            "HostKey {there}/host-key\nAuthorizedKeysFile {here}/key.pub\nStrictModes no\n\
             UsePAM no\nPidFile none\nForceCommand {there}/shell\n",
            here = here.display(),
            there = there.display(),
        );
        fs::write(there.join("sshd_config"), for_server).expect("it should be written");

        let listener = TcpListener::bind("127.0.0.1:0").expect("a port should be free");
        let port = listener.local_addr().expect("it has an address").port();
        let for_client = format!(
            "Host there\n HostName 127.0.0.1\n Port {port}\n IdentityFile {}/key\n \
             IdentitiesOnly yes\n IdentityAgent none\n StrictHostKeyChecking no\n \
             UserKnownHostsFile /dev/null\n LogLevel ERROR\n",
            here.display(),
        );
        fs::write(here.join("ssh_config"), for_client).expect("it should be written");
        let ssh = format!(
            "#!/bin/sh\nexec /usr/bin/ssh -F {}/ssh_config \"$@\"\n",
            here.display()
        );
        write_executable(&here.join("bin/ssh"), &ssh);
        serve_ssh(listener, there.to_owned(), Arc::clone(&self.network));
    }

    /// Breaks every connection. No other one comes before [`Self::join`].
    fn cut(&self) {
        let open = self.network.lock().expect("no thread panicked").take();
        for stream in open.into_iter().flatten() {
            // It may have ended by itself.
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn join(&self) {
        *self.network.lock().expect("no thread panicked") = Some(Vec::new());
    }

    /// `nook --host there` on this machine.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.here.command(NOOK);
        let path = format!("{}/bin:/usr/bin:/bin", self.here.path().display());
        command.args(["--host", "there"]).args(args);
        command.env("PATH", path).stdin(Stdio::null());
        command.current_dir(self.here.path().join("repo"));
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("nook should run")
    }

    #[track_caller]
    fn nook(&self, args: &[&str]) -> String {
        succeed(&self.run(args))
    }

    /// `nook --host there` with `args` as a shell in a terminal reads them, so that they can
    /// redirect something.
    fn in_a_shell(&self, args: &str) -> Terminal {
        let nook = self.command(&[]);
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", &format!("{NOOK} --host there {args}")]);
        for (name, value) in nook.get_envs() {
            match value {
                Some(value) => shell.env(name, value),
                None => shell.env_remove(name),
            };
        }
        shell.current_dir(nook.get_current_dir().expect("it has one"));
        Terminal::spawn(shell, &TerminalOptions::default())
    }

    /// `nook run --wait`, whose task runs.
    fn wait_for_a_task(&self) -> Waiting {
        let mut nook = self
            .command(&["run", "--wait", "do it"])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("nook should run");
        let said = lines_of(nook.stderr.take().expect("it is a pipe"));
        let waiting = Waiting { nook, said };
        wait_until(LONG, || {
            // There may be no task yet.
            let status = self.run(&["status", "1"]);
            let said = String::from_utf8_lossy(&status.stdout).into_owned();
            said.starts_with("task 1 running").then_some(()).ok_or(said)
        });
        waiting
    }

    /// Puts `script` in the place of the nook on the other machine, which is there all the
    /// time.
    fn replace_nook(&self, script: &str) {
        let next = self.there.path().join("next-nook");
        write_executable(&next, &format!("#!/bin/sh\n{script}\n"));
        // The script looks for its body beside the name with which it is called.
        let nook = self.nook_there();
        for (from, to) in [
            (next.with_extension("body"), nook.with_extension("body")),
            (next, nook),
        ] {
            fs::rename(from, to).expect("it should be replaced");
        }
    }

    fn with_a_project() -> Self {
        let fixture = Self::new();
        fixture.add_project();
        fixture
    }

    /// Gives the other machine the project `app`, whose agent works until [`Self::finish`].
    /// Its check fails, so a person has to decide.
    fn add_project(&self) {
        let home = &self.there;
        let repo = repo(home, "repo");
        repo.set_user();
        let agent = home.path().join("agent");
        let work = wait_until_exists(text_of(&home.path().join("gate")));
        write_executable(
            &agent,
            &format!("#!/bin/sh\n{work}\necho done > done.txt\n"),
        );
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [[gate]]\nname = \"lint\"\ncommand = \"exit 3\"\non_fail = \"review\"\n\
             [pull_request]\nauto = false\n",
            agent.display()
        ));
        repo.commit("add nook.toml");
        home.register_project("app", repo.path());
    }

    fn finish(&self) {
        open_gate(&self.there.path().join("gate"));
    }

    fn wait_for_status(&self, state: &str) {
        wait_until(LONG, || {
            let status = self.nook(&["status", "1"]);
            let is_there = status.starts_with(&format!("task 1 {state}"));
            is_there.then_some(()).ok_or(status)
        });
    }
}

/// The lines that come from `output`, so that a test can wait for one with a limit.
fn lines_of(output: impl Read + Send + 'static) -> Receiver<String> {
    let (sender, lines) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    lines
}

/// A `nook run --wait`, which does not outlive its test.
struct Waiting {
    nook: Child,
    /// What it says on the standard error.
    said: Receiver<String>,
}

impl Waiting {
    #[track_caller]
    fn next_line(&self) -> String {
        self.said.recv_timeout(LONG).expect("it says something")
    }

    #[track_caller]
    fn press_ctrl_c(&self) {
        kill_process(Pid::from_child(&self.nook), Signal::INT).expect("nook should run");
    }

    #[track_caller]
    fn interrupt(&self) {
        self.press_ctrl_c();
        // It may have said before that the connection was lost.
        while !self.next_line().starts_with("interrupting task 1") {}
    }

    #[track_caller]
    fn end(&mut self) -> ExitStatus {
        wait_until(LONG, || {
            let status = self.nook.try_wait().expect("it is a child");
            status.ok_or("nook still runs")
        })
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        // Both fail only if it has ended.
        let _ = self.nook.kill();
        let _ = self.nook.wait();
    }
}

/// Starts an `sshd` for each connection that comes while there is a network.
fn serve_ssh(listener: TcpListener, there: PathBuf, network: Network) {
    thread::spawn(move || {
        for stream in listener.incoming() {
            let stream = stream.expect("ssh should connect");
            let mut network = network.lock().expect("no thread panicked");
            let Some(open) = network.as_mut() else {
                continue;
            };
            let clone = || OwnedFd::from(stream.try_clone().expect("it is cloned"));
            let log = File::options()
                .create(true)
                .append(true)
                .open(there.join("sshd.log"));
            // The home is gone at the end of the test.
            let Ok(log) = log else { return };
            let mut sshd = Command::new(SSHD)
                .args(["-i", "-e", "-f"])
                .arg(there.join("sshd_config"))
                .stdin(clone())
                .stdout(clone())
                .stderr(log)
                .spawn()
                .expect("these tests need the sshd of OpenSSH");
            thread::spawn(move || sshd.wait());
            open.push(stream);
        }
    });
}

/// A daemon of another protocol version on `home`, which holds the lock. If it is asked to
/// stop, it does.
struct OtherDaemon {
    socket: PathBuf,
    /// The protocols of those who said hello.
    greeted: Arc<Mutex<Vec<u32>>>,
}

impl OtherDaemon {
    fn start(home: &TempHome, protocol: u32, active_tasks: u32) -> Self {
        let nook = home.nook_dir();
        let created = DirBuilder::new().mode(0o700).create(&nook);
        created.expect("the directory should be created");
        let lock = File::create(nook.join("daemon.lock")).expect("the lock file should open");
        lock.try_lock().expect("the lock should be free");
        let socket = nook.join("daemon.sock");
        let listener = UnixListener::bind(&socket).expect("the socket should bind");
        let greeted = Arc::new(Mutex::new(Vec::new()));
        let daemon = Self {
            socket: socket.clone(),
            greeted: Arc::clone(&greeted),
        };
        thread::spawn(move || {
            let _lock = lock;
            for stream in listener.incoming() {
                let mut stream = stream.expect("a client should connect");
                let reader = BufReader::new(stream.try_clone().expect("it is cloned"));
                for line in reader.lines().map_while(Result::ok) {
                    let Ok(Request::Hello { protocol: client }) = serde_json::from_str(&line)
                    else {
                        panic!("a client of another version asks for {line}");
                    };
                    greeted.lock().expect("no thread panicked").push(client);
                    let code = ErrorCode::VersionMismatch {
                        daemon_protocol: protocol,
                        client_protocol: client,
                        active_tasks,
                    };
                    let answer = Response::error(code, "another version");
                    let mut line = serde_json::to_vec(&answer).expect("it serializes");
                    line.push(b'\n');
                    // The client may have gone.
                    let _ = stream.write_all(&line);
                    if answer.stops_the_daemon() {
                        let _ = fs::remove_file(&socket);
                        return;
                    }
                }
            }
        });
        daemon
    }

    /// Asserts that it runs and that nobody who would have stopped it said hello.
    #[track_caller]
    fn assert_untouched(&self) {
        UnixStream::connect(&self.socket).expect("the daemon should run");
        let greeted = self.greeted.lock().expect("no thread panicked");
        assert!(!greeted.is_empty());
        assert!(greeted.iter().all(|&client| client == 0), "{greeted:?}");
    }
}

#[test]
fn a_task_is_started_and_decided_on_another_machine() {
    let fixture = Fixture::with_a_project();
    let _stop = StopDaemon(&fixture.there);
    fixture.finish();

    // No daemon ran there.
    let run = fixture.run(&["run", "--wait", "do it"]);
    let printed = String::from_utf8_lossy(&run.stdout).into_owned();
    assert!(printed.contains("needs review"), "{printed}{run:?}");
    fixture.nook(&["task", "approve", "1"]);
    fixture.wait_for_status("passed");

    assert!(pid_in_lock(&fixture.there).is_some());
    let own = fixture.here.nook_dir();
    assert!(!own.join("daemon.sock").exists());
    assert!(!own.join("projects").exists());
}

#[test]
fn a_file_for_another_machine_needs_no_repository_here_but_is_known_again_only_in_one() {
    let fixture = Fixture::with_a_project();
    let _stop = StopDaemon(&fixture.there);
    fixture.finish();
    let here = fixture.here.path().join("repo");
    fs::write(here.join("plan.toml"), "[[task]]\nprompt = \"one\"\n").unwrap();
    let is_known = || {
        let said = fixture.nook(&["run", "--file", "plan.toml"]);
        said.contains("was given before and has not changed")
    };
    assert!(!is_known());
    assert!(!is_known());

    // One for dotfiles has no worktree here.
    let mut bare = fixture.here.command("git");
    bare.args(["init", "-q", "--bare", ".git"])
        .current_dir(&here);
    succeed(&bare.output().unwrap());
    assert!(!is_known());
    fs::remove_dir_all(here.join(".git")).unwrap();

    // With one that Git cannot use, Nook does not take the file for a new one without a word.
    let git = here.join(".git");
    let is_refused = || {
        let said = fail(&fixture.run(&["run", "--file", "plan.toml", "--yes"]));
        assert!(said.contains("cannot tell whether plan.toml"), "{said}");
        assert!(said.contains("use `--again` to "), "{said}");
    };
    fs::write(&git, "gitdir: /nowhere\n").unwrap();
    is_refused();
    fs::remove_file(&git).unwrap();
    symlink("/nowhere", &git).unwrap();
    is_refused();
    let status = fixture.nook(&["status"]);
    assert!(!status.contains("task 4"), "{status}");
    let output = fixture.run(&["run", "--file", "plan.toml", "--again"]);
    let warning = String::from_utf8_lossy(&output.stderr);
    let says = "warning: Nook will not know plan.toml again: ";
    assert!(warning.contains(says), "{warning}");
    assert!(succeed(&output).contains("task 4"));
    fs::remove_file(&git).unwrap();

    let mut init = fixture.here.command("git");
    init.args(["init", "-q"]).current_dir(&here);
    succeed(&init.output().unwrap());
    assert!(!is_known());
    assert!(is_known());
}

#[test]
fn a_connection_that_breaks_keeps_the_task_and_the_screen() {
    let fixture = Fixture::with_a_project();
    let _stop = StopDaemon(&fixture.there);
    let mut wait = fixture
        .command(&["run", "--wait", "do it"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("nook should run");
    let size = TerminalOptions::default().size(40, 140);
    let terminal = Terminal::spawn(fixture.command(&[]), &size);
    terminal.wait_for_text(LONG, "the agent works");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "q close");

    fixture.cut();
    let lost = "No connection to there, trying again: ";
    terminal.wait_for_text(LONG, lost);
    let screen = terminal.screen_text();
    assert!(screen.contains("q close"), "{screen}");
    assert!(screen.contains("nook on there ! · "), "{screen}");
    // The command says why it cannot connect while there is no network.
    let stderr = BufReader::new(wait.stderr.take().expect("it is a pipe"));
    let mut said = stderr.lines().map(|line| line.expect("it is text"));
    assert!(said.any(|line| line.ends_with("connecting again")));
    let why = said.next().expect("the command goes on");
    assert!(
        why.starts_with("could not reach nook on there") && why.ends_with("trying again"),
        "{why}"
    );
    fixture.finish();
    fixture.join();

    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        let is_back = text.contains("nook on there · ") && !text.contains(lost);
        (is_back && text.contains("lint") && text.contains("q close")).then_some(())
    });
    let waited = wait.wait_with_output().expect("nook should end");
    let printed = String::from_utf8_lossy(&waited.stdout).into_owned();
    assert!(printed.contains("needs review"), "{printed}");
    // The task was started once.
    let status = fixture.nook(&["status"]);
    assert!(!status.contains("task 2"), "{status}");
}

/// `docs/terminal-ui/settings.md#the-file`
#[test]
fn the_settings_of_the_screen_are_those_of_this_machine() {
    let fixture = Fixture::with_a_project();
    let _stop = StopDaemon(&fixture.there);
    let write = |home: &TempHome, name: &str, text: &str| {
        fs::create_dir_all(home.nook_dir()).expect("the directory should be created");
        fs::write(home.nook_dir().join(name), text).expect("it should be written");
    };
    write(&fixture.here, "ui.toml", "[screen]\nhints = false\n");
    write(&fixture.here, "nook.toml", "[notify]\nsound = false\n");
    write(&fixture.there, "ui.toml", "[screen]\nhints = 1\n");
    let size = TerminalOptions::default().size(40, 140);
    let terminal = Terminal::spawn(fixture.command(&[]), &size);

    let old_place = "still has [notify]";
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        (text.contains("nook on there · ") && text.contains(old_place)).then_some(())
    });
    // Once this is gone, everything before it has been drawn.
    terminal.send(b"j");
    let screen = terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        (!text.contains(old_place)).then_some(text)
    });

    assert!(!screen.contains("space keys"), "{screen}");
}

#[test]
fn an_interrupt_without_a_network_arrives_once_there_is_one() {
    let fixture = Fixture::with_a_project();
    let _stop = StopDaemon(&fixture.there);
    let mut wait = fixture.wait_for_a_task();
    fixture.cut();
    while !wait.next_line().ends_with("trying again") {}

    wait.interrupt();
    fixture.join();

    // The agent would work without an end.
    assert!(!wait.end().success());
    fixture.wait_for_status("error");
}

#[test]
fn an_interrupt_says_why_it_does_not_arrive_while_the_connection_of_the_wait_is_fine() {
    let fixture = Fixture::with_a_project();
    let _stop = StopDaemon(&fixture.there);
    let mut wait = fixture.wait_for_a_task();
    let tries = fixture.there.path().join("tries");
    let fail_with = |why: &str| {
        let tries = tries.display();
        fixture.replace_nook(&format!("echo >> {tries}\necho {why} >&2\nexit 1"));
    };
    let expected = |why: &str| {
        format!("could not interrupt yet: could not reach nook on there: {why}; trying again")
    };

    fail_with("the disk is full");
    wait.interrupt();
    assert_eq!(wait.next_line(), expected("the disk is full"));
    wait_until(LONG, || {
        let tries = fs::read_to_string(&tries).unwrap_or_default();
        (tries.lines().count() > 1).then_some(()).ok_or(tries)
    });
    // It did not say the same again.
    fail_with("the disk is broken");
    assert_eq!(wait.next_line(), expected("the disk is broken"));

    fixture.replace_nook(&format!("exec {NOOK} \"$@\""));
    assert!(!wait.end().success());
    fixture.wait_for_status("error");
}

#[test]
fn an_interrupt_that_another_try_cannot_help_ends_with_the_reason() {
    for (script, why) in [
        ("exit 127", "nook is not installed on there"),
        (
            "echo Welcome",
            "something else than nook answered on there; the startup files",
        ),
    ] {
        let fixture = Fixture::with_a_project();
        let _stop = StopDaemon(&fixture.there);
        let mut wait = fixture.wait_for_a_task();
        fixture.replace_nook(script);

        wait.interrupt();

        let said = wait.next_line();
        let expected = format!("could not interrupt task 1: {why}");
        assert!(said.starts_with(&expected), "{said}");
        // The task goes on, and so does the wait for it.
        fixture.finish();
        assert_eq!(wait.end().code(), Some(6));
    }
}

#[test]
fn who_stops_waiting_after_a_failed_interrupt_learns_that_the_task_may_go_on() {
    let fixture = Fixture::with_a_project();
    let _stop = StopDaemon(&fixture.there);
    let mut wait = fixture.wait_for_a_task();
    fixture.replace_nook("exit 127");
    wait.interrupt();
    let said = wait.next_line();
    assert!(said.starts_with("could not interrupt task 1"), "{said}");

    wait.press_ctrl_c();

    assert_eq!(
        wait.next_line(),
        "Error: stopped waiting for task 1, which may go on, because it could not be interrupted; \
         `nook --host there task stop 1` stops it"
    );
    assert!(!wait.end().success());
}

#[test]
fn each_command_that_a_command_names_is_for_the_other_machine() {
    #[track_caller]
    fn assert_names(said: &str, commands: &[&str]) {
        for command in commands {
            let named = format!("`nook --host there {command}`");
            assert!(said.contains(&named), "{named}: {said}");
        }
        assert!(!said.contains("`nook task"), "{said}");
        assert!(!said.contains("`nook project"), "{said}");
        assert!(!said.contains("`nook status"), "{said}");
    }

    let fixture = Fixture::with_a_project();
    let _stop = StopDaemon(&fixture.there);
    fixture.nook(&["run", "one"]);
    fixture.nook(&["run", "--after", "1", "two"]);

    let refusal = fail(&fixture.run(&["task", "stop", "2"]));
    assert_names(&refusal, &["task drop 2"]);
    // The daemon there answers, which knows the task.
    let refusal = fail(&fixture.run(&["task", "rerun-ci", "2"]));
    assert!(
        refusal.contains("task 2 has no open pull request"),
        "{refusal}"
    );
    let refusal = fail(&fixture.run(&["project", "remove"]));
    assert_names(&refusal, &["task stop <task-id>", "task drop <task-id>"]);

    fixture.wait_for_status("running");
    fixture.nook(&["task", "stop", "1"]);
    let dropped = fixture.nook(&["task", "drop", "1"]);
    assert_names(
        &dropped,
        &["task change <TASK_ID> --not-after 1", "task drop <TASK_ID>"],
    );
    let details = fixture.nook(&["status", "2"]);
    assert_names(&details, &[]);
    let helps = "\n  nook --host there task ";
    for command in ["change 2 --not-after 1 ", "drop 2 "] {
        assert!(details.contains(&format!("{helps}{command}")), "{details}");
    }
    assert!(!details.contains("\n  nook task"), "{details}");

    let stopped = fixture.nook(&["project", "stop"]);
    assert_names(&stopped, &["project start"]);
    let list = fixture.nook(&["status"]);
    assert_names(&list, &["project start", "status --closed"]);

    // What works only there is not for this machine either.
    fixture.nook(&["task", "drop", "2"]);
    let removed = fixture.nook(&["project", "remove"]);
    assert!(removed.contains("run `nook init` on there"), "{removed}");
    let unknown = fail(&fixture.run(&["status"]));
    assert!(unknown.contains("run `nook init` on there"), "{unknown}");
}

#[test]
fn a_bridge_passes_on_each_answer_while_the_connection_stays_open() {
    let home = TempHome::new();
    fs::create_dir(home.nook_dir()).expect("the directory should be created");
    let listener = UnixListener::bind(home.nook_dir().join("daemon.sock")).expect("it should bind");
    let mut bridge = home.command(NOOK);
    let mut bridge = bridge
        .args(["daemon", "bridge"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("nook should run");
    let mut input = bridge.stdin.take().expect("it is a pipe");
    let answers = lines_of(bridge.stdout.take().expect("it is a pipe"));
    let (daemon, _) = listener.accept().expect("the bridge should connect");
    let set = daemon.set_read_timeout(Some(LONG));
    set.expect("the limit should be set");
    let mut requests = BufReader::new(&daemon);

    for round in ["first", "second"] {
        writeln!(input, "ask for the {round}").expect("the bridge should read");
        let mut request = String::new();
        let read = requests.read_line(&mut request);
        read.expect("the request should come");
        assert_eq!(request, format!("ask for the {round}\n"));
        writeln!(&daemon, "the {round}").expect("the bridge should read");
        // If this fails, the end of the connection ends the bridge.
        let answer = answers.recv_timeout(LONG);
        assert_eq!(answer, Ok(format!("the {round}")));
    }

    drop(daemon);
    assert!(bridge.wait().expect("it is a child").success());
}

#[test]
fn a_bridge_whose_input_has_ended_does_not_wait_for_the_daemon_without_an_end() {
    let home = TempHome::new();
    fs::create_dir(home.nook_dir()).expect("the directory should be created");
    // It never answers.
    let _daemon = UnixListener::bind(home.nook_dir().join("daemon.sock")).expect("it should bind");
    let mut bridge = home.command(NOOK);
    bridge.args(["daemon", "bridge", "--linger-ms", "1"]);
    succeed(
        &bridge
            .stdin(Stdio::null())
            .output()
            .expect("nook should run"),
    );
}

#[test]
fn a_machine_that_cannot_be_reached_is_named() {
    let fixture = Fixture::new();
    fixture.cut();
    let said = fail(&fixture.run(&["status"]));
    assert!(
        said.contains("could not log in to there with ssh"),
        "{said}"
    );
}

#[test]
fn the_bridge_is_not_in_the_help_and_says_by_its_exit_code_that_no_daemon_runs() {
    let home = TempHome::new();
    let run = |args: &[&str]| {
        let mut command = home.command(NOOK);
        command.args(args).stdin(Stdio::null());
        command.output().expect("nook should run")
    };
    let help = succeed(&run(&["daemon", "--help"]));
    assert!(help.contains("start") && !help.contains("bridge"), "{help}");

    assert_eq!(run(&["daemon", "bridge"]).status.code(), Some(4));
    fs::create_dir(home.nook_dir()).expect("the directory should be created");
    // As a daemon that was killed leaves it.
    drop(UnixListener::bind(home.nook_dir().join("daemon.sock")).expect("it should bind"));
    assert_eq!(run(&["daemon", "bridge"]).status.code(), Some(4));
    assert!(pid_in_lock(&home).is_none(), "the bridge starts no daemon");

    // Anything else is an error, for which nobody starts a daemon.
    fs::remove_dir_all(home.nook_dir()).expect("the directory should be removed");
    fs::write(home.nook_dir(), "").expect("the file should be written");
    let said = fail(&run(&["daemon", "bridge"]));
    assert!(said.contains("could not connect to"), "{said}");
}

#[test]
fn a_command_about_one_machine_is_refused_with_a_host() {
    let fixture = Fixture::new();
    for (args, name) in [
        (&["init"][..], "nook init"),
        (&["daemon", "stop"], "nook daemon"),
        (&["self", "update"], "nook self"),
        (&["project", "relocate", "app"], "nook project relocate"),
        (&["hook", "claude-code"], "nook hook"),
        (&["lead-tools"], "nook lead-tools"),
    ] {
        let said = fail(&fixture.run(args));
        let refusal = format!("`{name}` does not work with --host; log in to there");
        assert!(said.contains(&refusal), "{said}");
    }
    let option = fixture
        .here
        .command(NOOK)
        .args(["--host=-v", "status"])
        .output();
    let said = fail(&option.expect("nook should run"));
    assert!(said.contains("not the name of a machine"), "{said}");
}

#[test]
fn a_daemon_of_a_newer_version_goes_on_and_this_machine_is_to_be_updated() {
    let fixture = Fixture::new();
    let daemon = OtherDaemon::start(&fixture.there, PROTOCOL_VERSION + 1, 0);
    let said = fail(&fixture.run(&["status"]));
    assert!(said.contains("Update nook on this machine"), "{said}");
    daemon.assert_untouched();
}

#[test]
fn a_busy_daemon_of_an_older_version_goes_on_and_the_other_machine_is_to_be_updated() {
    let fixture = Fixture::new();
    let daemon = OtherDaemon::start(&fixture.there, PROTOCOL_VERSION - 1, 1);
    let said = fail(&fixture.run(&["status"]));
    assert!(
        said.contains("It has 1 active task(s) or lead(s) and goes on"),
        "{said}"
    );
    assert!(said.contains("Update nook on there"), "{said}");
    daemon.assert_untouched();
}

#[test]
fn an_idle_daemon_is_replaced_by_the_newer_nook_beside_it() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.there);
    let _old = OtherDaemon::start(&fixture.there, PROTOCOL_VERSION - 1, 0);
    fixture.add_project();
    fixture.nook(&["status"]);
    assert!(pid_in_lock(&fixture.there).is_some());
}

#[test]
fn an_older_nook_on_the_other_machine_is_named_after_one_try() {
    let fixture = Fixture::without_nook();
    let started = fixture.there.path().join("started");
    let nook = format!(
        "#!/bin/sh\n[ \"$2\" = bridge ] && exec {NOOK} \"$@\"\necho \"$@\" >> {}\n",
        started.display()
    );
    write_executable(&fixture.nook_there(), &nook);
    let daemon = OtherDaemon::start(&fixture.there, PROTOCOL_VERSION - 1, 0);

    let said = fail(&fixture.run(&["status"]));

    assert!(said.contains("the nook on there is older"), "{said}");
    assert!(said.contains("Update nook on there"), "{said}");
    let started = fs::read_to_string(started).expect("it was called");
    assert_eq!(started, "daemon start\n");
    daemon.assert_untouched();
}

#[test]
fn what_is_wrong_with_the_nook_on_the_other_machine_is_said() {
    for (script, expected) in [
        ("exit 2", "too old to be used from another machine"),
        (
            "echo no space >&2; exit 1",
            "could not reach nook on there: no space",
        ),
        ("exit 1", "could not reach nook on there: ssh ended"),
        (
            "echo Welcome to this machine",
            "something else than nook answered on there",
        ),
        ("exit 0", "the daemon on there started, but stopped again"),
        (
            "[ $2 = bridge ] && exit 4; exit 0",
            "the daemon on there started, but stopped again",
        ),
        (
            "[ $2 = bridge ] && exit 4; exit 1",
            "could not start the daemon on there: exit status: 1",
        ),
        (
            "[ $2 = bridge ] && exit 4; echo full >&2; exit 1",
            "could not start the daemon on there: full",
        ),
    ] {
        let fixture = Fixture::without_nook();
        write_executable(&fixture.nook_there(), &format!("#!/bin/sh\n{script}\n"));
        let said = fail(&fixture.run(&["status"]));
        assert!(said.contains(expected), "{said}");
    }
}

/// Another machine on which `curl` gives an `install.sh`, which installs this nook and notes
/// the version that it was to install.
fn installable() -> Fixture {
    let fixture = Fixture::without_nook();
    let curl = format!(
        "#!/bin/sh\necho \"$@\" > ~/asked\n\
         echo 'mkdir -p ~/.local/bin; ln -s {NOOK} ~/.local/bin/nook; echo $NOOK_VERSION > ~/version; \
         echo installed nook'\n"
    );
    write_executable(&fixture.there.path().join("bin/curl"), &curl);
    fixture
}

#[test]
fn what_the_installation_prints_is_no_part_of_the_output_of_the_command() {
    let fixture = installable();
    fixture.add_project();
    let _stop = StopDaemon(&fixture.there);

    let mut terminal = fixture.in_a_shell("status --json > out.json");
    terminal.wait_for_text(LONG, "[y/N]");
    terminal.send(b"y\r");

    let status = terminal.wait_for_exit(LONG);
    let screen = terminal.screen_text();
    assert_eq!(status.code(), Some(0), "{screen}");
    assert!(screen.contains("installed nook"), "{screen}");
    let printed = fs::read_to_string(fixture.here.path().join("repo/out.json"));
    let printed = printed.expect("the shell created it");
    let json: serde_json::Value = serde_json::from_str(&printed).expect(&printed);
    assert_eq!(json["project"], "app");
}

#[test]
fn nook_is_installed_on_the_other_machine_only_after_a_yes() {
    let fixture = installable();
    fixture.add_project();
    let _stop = StopDaemon(&fixture.there);
    let version = fixture.there.path().join("version");
    // Nobody can answer.
    let said = fail(&fixture.run(&["status"]));
    assert!(said.contains("nook is not installed on there"), "{said}");
    assert!(!said.contains("[y/N]"), "{said}");
    // The question would not be seen, or nobody would answer it.
    for redirected in ["2> said", "2> said < /dev/null", "< /dev/null"] {
        let mut terminal = fixture.in_a_shell(&format!("status {redirected}"));
        assert_eq!(terminal.wait_for_exit(LONG).code(), Some(1));
        let file = fs::read_to_string(fixture.here.path().join("repo/said"));
        let said = terminal.screen_text() + &file.unwrap_or_default();
        assert!(said.contains("nook is not installed on there"), "{said}");
        assert!(!said.contains("[y/N]"), "{said}");
    }

    for (answer, code) in [(&b"\r"[..], 1), (b"n\r", 1), (b"y\r", 0)] {
        assert!(!version.exists());
        let command = fixture.command(&["status"]);
        let mut terminal = Terminal::spawn(command, &TerminalOptions::default());
        terminal.wait_for_text(LONG, "[y/N]");
        if code == 0 {
            // As after a minute, the login from before is over.
            fixture.cut();
            wait_until(LONG, || {
                let files = fs::read_dir(fixture.here.nook_dir()).expect("it is there");
                let names = files.map(|file| file.expect("it is read").file_name());
                let mut names = names.map(|name| name.to_string_lossy().into_owned());
                names
                    .find(|name| name.starts_with("ssh-"))
                    .map_or(Ok(()), Err)
            });
            fixture.join();
        }
        terminal.send(answer);
        let status = terminal.wait_for_exit(LONG);
        assert_eq!(status.code(), Some(code), "{}", terminal.screen_text());
    }

    // What comes after the installation needs no other login, which could not ask anything.
    let logins = fixture.network.lock().expect("no thread panicked");
    assert_eq!(logins.as_ref().map(Vec::len), Some(1));
    drop(logins);
    let installed = fs::read_to_string(version).expect("it was installed");
    assert_eq!(installed.trim(), nook_core::VERSION);
    let asked = fs::read_to_string(fixture.there.path().join("asked")).expect("curl ran");
    assert!(asked.contains("/latest/download/install.sh"), "{asked}");
}
