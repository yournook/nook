use std::fs;
use std::path::PathBuf;

use nook_test_support::{
    TempHome, run_until_stopped, system_path, test_is_there, wait_until_exists,
};
use rustix::process::{Signal, kill_process};
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio::time::timeout;

use super::*;
use crate::run::shell::{Shell, command};
use crate::run::terminal::{Attachment, TerminalSize, channel};
use crate::system::supervisor::Supervisor;

const DEADLINE: Duration = Duration::from_secs(60);

/// A shell that edits the line, and one that does not.
const SHELLS: [&str; 2] = ["/bin/bash", "/bin/dash"];

/// A login shell with the profile of a person, who looks at it. `helper` and `program` in its home
/// run until they are stopped. To drop it ends everything.
struct Runs {
    home: TempHome,
    shell: Arc<Shell>,
    client: Attachment,
    id: i32,
    _screen: JoinSet<()>,
}

impl Drop for Runs {
    fn drop(&mut self) {
        for id in others_in_session(self.id).unwrap().into_keys() {
            self.signal(id, Signal::KILL);
        }
        self.signal(self.id, Signal::KILL);
    }
}

impl Runs {
    async fn new(program: &str, profile: &str) -> Self {
        let home = TempHome::new();
        for name in [".profile", ".bash_profile"] {
            fs::write(home.path().join(name), profile).unwrap();
        }
        for name in ["helper", "program"] {
            let script = format!("echo > ~/{name}-runs\nexec {}\n", run_until_stopped());
            fs::write(home.path().join(name), script).unwrap();
        }
        let dir = home.path().display().to_string();
        let environment = [("SHELL", program), ("HOME", &dir), ("PATH", system_path())];
        let command = command(&environment.into_iter().collect(), home.path());
        let (mut host, terminal) = channel();
        let shell = Shell::new(terminal, None);
        let (starts, started) = oneshot::channel();
        let (runs, recording) = (Arc::clone(&shell), home.path().join("recording"));
        let mut works = JoinSet::new();
        works.spawn(async move {
            let (pts, mut screen) = host.open_for_shell(&recording).unwrap();
            let line = screen.line().unwrap();
            let process = Supervisor::new().spawn(command, Some(pts)).unwrap();
            runs.has_started(process.pgid, line);
            starts.send(process.pgid.cast_signed()).unwrap();
            match screen.forever().await {}
        });
        Self {
            id: started.await.unwrap(),
            client: shell.attach(TerminalSize::DEFAULT).unwrap(),
            home,
            shell,
            _screen: works,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    async fn types(&self, text: &str) {
        self.client.keyboard.send(text.into()).await;
    }

    async fn is_there(&self, name: &str) {
        let path = self.path(name);
        let appears = async {
            while !path.exists() {
                sleep(LOOK_AGAIN).await;
            }
        };
        timeout(DEADLINE, appears).await.expect(name);
    }

    async fn programs(&self) -> Vec<String> {
        let shell = Arc::clone(&self.shell);
        let looked = spawn_blocking(move || shell.state().unwrap().programs);
        looked.await.unwrap()
    }

    async fn is_used_by(&self, count: usize) -> Vec<String> {
        let changes = async {
            loop {
                let programs = self.programs().await;
                if programs.len() == count {
                    return programs;
                }
                sleep(LOOK_AGAIN).await;
            }
        };
        let waited = timeout(DEADLINE, changes).await;
        waited.expect("something starts, or ends")
    }

    /// Only in the session of this shell. A mutant of the list that an ID is from names `-1` or what
    /// is in no session of the test, and that would end everything that the user has open.
    fn signal(&self, id: i32, signal: Signal) {
        if getsid(Some(Pid::from_raw(id))).map(Pid::as_raw) == Ok(self.id) {
            let id = rustix::process::Pid::from_raw(id).unwrap();
            let _ = kill_process(id, signal);
        }
    }

    fn open(&self) -> Arc<Open> {
        lock(&self.shell.at_prompt.open).clone().unwrap()
    }

    fn of_profile(&self) -> HashSet<i32> {
        let noted = self.shell.at_prompt.of_profile.get();
        noted.map_or_default(|ids| lock(ids).clone())
    }
}

fn name_of(program: &str) -> String {
    program.rsplit('/').next().unwrap().to_owned()
}

/// The shell does this without another program.
fn loops() -> String {
    let test_is_there = test_is_there();
    format!("while {test_is_there}; do echo > loops; done\n")
}

/// Protects `docs/terminal-ui/terminal.md#when-it-is-in-use`.
#[tokio::test]
async fn a_shell_that_works_itself_is_a_program_until_it_waits_for_a_command_again() {
    for program in SHELLS {
        let runs = Runs::new(program, "").await;
        assert_eq!(runs.programs().await, [""; 0], "nobody has typed");
        runs.types("echo > began\n").await;
        runs.is_there("began").await;
        assert_eq!(runs.is_used_by(0).await, [""; 0]);

        runs.types(&loops()).await;
        runs.is_there("loops").await;
        for _ in 0..5 {
            assert_eq!(runs.programs().await, [name_of(program)]);
        }
        runs.types("\x03").await;
        runs.is_used_by(0).await;
    }
}

/// In a shell without an editor, this looks like its prompt.
#[tokio::test]
async fn a_shell_that_edits_lines_works_while_it_reads_one_for_a_command() {
    let runs = Runs::new("/bin/bash", "").await;
    runs.types("echo > asks; read answer; echo > answered\n")
        .await;
    runs.is_there("asks").await;
    assert_eq!(runs.programs().await, ["bash"]);
    runs.types("yes\n").await;
    runs.is_there("answered").await;
    runs.is_used_by(0).await;
}

#[tokio::test]
async fn a_program_counts_in_front_and_in_the_background_and_the_oldest_is_first() {
    for program in SHELLS {
        let runs = Runs::new(program, "").await;
        runs.types("sh ~/program &\n").await;
        runs.is_there("program-runs").await;
        runs.is_used_by(1).await;
        runs.types("cat\n").await;
        // Until it is there, its process has the name of the shell.
        let second = async { while runs.is_used_by(2).await[1] != "cat" {} };
        timeout(DEADLINE, second)
            .await
            .expect("the later one is last");
        runs.types("\x04").await;
        assert_ne!(runs.is_used_by(1).await, ["cat"]);
        runs.types("kill %1\n").await;
        runs.is_used_by(0).await;
    }
}

#[tokio::test]
async fn what_the_profile_starts_is_no_program_of_the_person_also_if_they_type_before_that() {
    let waits = format!("{}\nsh ~/helper &\n", wait_until_exists("~/gate"));
    for program in SHELLS {
        let runs = Runs::new(program, &waits).await;
        runs.types("echo > done; sh ~/program &\n").await;
        assert_eq!(runs.programs().await, [name_of(program)], "it is typed");
        assert!(!runs.path("done").exists());
        fs::write(runs.path("gate"), "").unwrap();

        runs.is_there("done").await;
        runs.is_there("helper-runs").await;
        runs.is_there("program-runs").await;
        assert_eq!(runs.is_used_by(1).await.len(), 1);
        let [helper] = runs.of_profile().into_iter().collect::<Vec<_>>()[..] else {
            panic!("{:?}", runs.of_profile());
        };

        runs.types("kill %2\n").await;
        runs.is_used_by(0).await;
        runs.signal(helper, Signal::KILL);
        // Another program can get its ID.
        let forgotten = async {
            while !runs.of_profile().is_empty() {
                runs.programs().await;
            }
        };
        timeout(DEADLINE, forgotten).await.unwrap();
    }
}

/// It has the same process, but another name.
#[tokio::test]
async fn a_shell_in_the_place_of_the_first_one_is_no_program() {
    let runs = Runs::new("/bin/sh", "").await;
    runs.types("exec bash\n").await;
    runs.types("echo > there\n").await;
    runs.is_there("there").await;
    runs.is_used_by(0).await;
}

/// Otherwise a terminal would be in use for ever whose profile starts the shell that the person likes.
#[tokio::test]
async fn a_shell_that_the_profile_starts_in_the_first_one_waits_and_works_like_that() {
    let runs = Runs::new("/bin/bash", "bash --norc\n").await;
    runs.types("echo > began\n").await;
    runs.is_there("began").await;
    runs.is_used_by(0).await;
    assert_eq!(runs.of_profile().len(), 1);

    runs.types(&loops()).await;
    runs.is_there("loops").await;
    assert_eq!(runs.programs().await, ["bash"]);
    runs.types("\x03").await;
    runs.is_used_by(0).await;
    runs.types("sh ~/program\n").await;
    runs.is_there("program-runs").await;
    let programs = runs.programs().await;
    assert!(programs.len() == 1 && programs != ["bash"], "{programs:?}");
}

/// It can start right after the processes were listed.
#[tokio::test]
async fn a_program_that_reads_each_key_is_no_shell_that_waits() {
    let runs = Runs::new("/bin/bash", "").await;
    runs.types("sh -c 'stty -icanon -echo; echo > raw; exec cat'\n")
        .await;
    runs.is_there("raw").await;
    let (at_prompt, open) = (Arc::clone(&runs.shell.at_prompt), runs.open());
    let doing = spawn_blocking(move || at_prompt.look_at(&open).unwrap());
    assert_eq!(doing.await.unwrap(), Doing::WaitsForKey);
}

/// The profile waits for a program in its own group then.
#[tokio::test]
async fn a_profile_without_an_editor_is_over_only_once_its_programs_are() {
    let waits = "set +o emacs +o vi; echo > waits; sh ~/helper\n";
    let runs = Runs::new("/bin/bash", waits).await;
    runs.is_there("waits").await;
    runs.is_there("helper-runs").await;
    assert!(!is_over(&runs).await);
    for id in others_in_session(runs.id).unwrap().into_keys() {
        runs.signal(id, Signal::KILL);
    }
    let over = async { while !is_over(&runs).await {} };
    timeout(DEADLINE, over).await.expect("the profile ends");
}

async fn is_over(runs: &Runs) -> bool {
    runs.shell.at_prompt.profile_is_over(&runs.open()).await
}

#[tokio::test]
async fn whoever_asks_for_a_secret_in_the_profile_gets_it_at_once() {
    let asks = "stty -echo; echo > asks; sh -c 'read secret; echo > got'; stty echo\n";
    let runs = Runs::new("/bin/bash", asks).await;
    runs.is_there("asks").await;
    assert!(is_over(&runs).await);
    runs.types("secret\n").await;
    runs.is_there("got").await;
}

/// Nothing shows that the program waits for it. It has a group of its own.
#[tokio::test(start_paused = true)]
async fn a_program_of_the_profile_gets_the_line_that_it_waits_for_after_some_time() {
    let asks = "set -m; sh -c 'read answer; echo > got'\n";
    let runs = Runs::new("/bin/bash", asks).await;
    let begun = Instant::now();
    runs.types("yes\n").await;
    while !runs.path("got").exists() {
        sleep(LOOK_AGAIN).await;
    }
    assert!(begun.elapsed() >= LONGEST_PROFILE);
}

#[tokio::test]
async fn a_profile_that_hangs_can_be_stopped() {
    let hangs = "echo > hangs; sh ~/helper\n";
    let runs = Runs::new("/bin/bash", hangs).await;
    runs.is_there("hangs").await;
    runs.is_there("helper-runs").await;
    runs.types("\x03").await;
    let ended = async { while !is_over(&runs).await {} };
    timeout(DEADLINE, ended).await.expect("it ends");
    assert!(runs.shell.at_prompt.of_profile.get().is_none());
}

/// Otherwise a command that reads a line would look like the prompt of a shell without an editor.
#[tokio::test(start_paused = true)]
async fn a_shell_is_known_to_edit_lines_also_if_its_profile_took_too_long() {
    let waits = format!("{}\n", wait_until_exists("~/gate"));
    let runs = Runs::new("/bin/bash", &waits).await;
    runs.types(" ").await;
    while runs.shell.terminal.is_typed() {
        sleep(LOOK_AGAIN).await;
    }
    fs::write(runs.path("gate"), "").unwrap();
    while runs.open().seen().unwrap().mode != Mode::Keys {
        sleep(LOOK_AGAIN).await;
    }
    runs.types("echo > asks; read answer\n").await;
    while !runs.path("asks").exists() {
        sleep(LOOK_AGAIN).await;
    }
    assert_eq!(runs.programs().await, ["bash"]);
}

#[tokio::test]
async fn a_program_that_reads_each_key_does_not_make_its_shell_one_that_edits_lines() {
    let runs = Runs::new("/bin/dash", "").await;
    let reads = "stty -icanon -echo; echo > raw; head -c 1 > /dev/null; stty icanon echo";
    runs.types(&format!("sh -c '{reads}'\n")).await;
    runs.is_there("raw").await;
    runs.types("x").await;
    runs.is_used_by(0).await;
}

/// On macOS, a shell that is stopped while it waits for a key still takes the next one.
#[tokio::test]
async fn what_is_typed_counts_until_the_shell_has_done_it() {
    let runs = Runs::new("/bin/bash", "").await;
    runs.types("echo > began\n").await;
    runs.is_there("began").await;
    runs.is_used_by(0).await;

    runs.signal(runs.id, Signal::STOP);
    runs.types("x").await;
    while runs.shell.terminal.is_typed() {
        sleep(LOOK_AGAIN).await;
    }
    assert_eq!(runs.programs().await, ["bash"]);
    runs.signal(runs.id, Signal::CONT);
    runs.is_used_by(0).await;
}

/// Nobody knows what it does.
#[tokio::test]
async fn a_shell_whose_terminal_says_nothing_counts_as_one_that_works() {
    let runs = Runs::new("/bin/bash", "").await;
    runs.types("echo > began\n").await;
    runs.is_there("began").await;
    runs.is_used_by(0).await;

    let no_terminal = || fs::File::open("/dev/null").unwrap().into();
    let line = Line {
        of_nook: no_terminal(),
        of_shell: no_terminal(),
    };
    runs.shell
        .at_prompt
        .set_shell(runs.id.cast_unsigned(), line);
    assert_eq!(runs.programs().await, ["bash"]);

    runs.shell.set_ending();
    assert_eq!(runs.programs().await, [""; 0], "it ends");
}
