//! Tests of `scripts/mutants.sh`, which runs the mutation tests of this repository, with a
//! fake `cargo` that leaves behind what killed tests leave, and of `scripts/mutants-ci.sh`,
//! which shares the mutants between the jobs of CI and judges their results.
//!
//! `mutants.rs` runs both with the real `cargo mutants`.

use std::fs;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use nook_test_support::{
    TempHome, TestRepo, kill_process_group, run_until_stopped, stay_after, stderr_of, stdout_of,
    wait_until, wait_until_written, write_executable,
};
use rustix::process::{Pid, Signal, kill_process_group as signal_group, test_kill_process};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/mutants.sh");
const CI_SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/mutants-ci.sh");
const LONG: Duration = Duration::from_secs(30);

fn wait_until_gone(pid: Pid) {
    wait_until(LONG, || match test_kill_process(pid) {
        Ok(()) => Err(format!("{pid:?} still runs")),
        Err(_) => Ok(()),
    });
}

/// A repository in the home with one commit on `main`.
fn repo(home: &TempHome) -> TestRepo {
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("crates/nook-core/src/old.rs", "fn old() {}\n");
    repo.commit("initial commit");
    repo
}

/// The script in the directory `current`, with the text `cargo` as the programs `cargo` and
/// `cargo-mutants`.
fn script(home: &TempHome, current: &Path, cargo: &str) -> Command {
    let bin = home.path().join("bin");
    fs::create_dir(&bin).expect("the directory should be created");
    for name in ["cargo", "cargo-mutants"] {
        write_executable(&bin.join(name), cargo);
    }
    let tools = std::env::var("PATH").expect("PATH is set");
    let mut script = home.command(SCRIPT);
    script
        .env("PATH", format!("{}:{tools}", bin.display()))
        .env("NOOK_TEST_TMP", home.path())
        .current_dir(current)
        .stdin(Stdio::null());
    script
}

/// The script, running with a fake `cargo` that leaves something behind.
struct Run {
    home: TempHome,
    script: Child,
}

impl Drop for Run {
    fn drop(&mut self) {
        kill_process_group(self.script.id());
        let _ = self.script.wait();
    }
}

impl Run {
    /// Starts the script. The fake `cargo` leaves a home that cannot be deleted at once, a
    /// copy of the source code, a daemon of nook, and a process in a session of its own
    /// that ignores every polite signal. Then it runs `ends`.
    fn start(arguments: &[&str], ends: &str) -> Self {
        let home = TempHome::new();
        let cargo = format!(
            "#!/bin/sh\n\
             records='{records}'\n\
             echo \"$@\" > \"$records/arguments\"\n\
             echo \"$NOOK_TEST_TMP\" > \"$records/run\"\n\
             sh -c 'kill -INT $$'; echo $? > \"$records/interrupted\"\n\
             mkdir -p \"$TMPDIR/cargo-mutants-copy\" \"$NOOK_TEST_TMP/nk1/locked/inner\"\n\
             chmod 0 \"$NOOK_TEST_TMP/nk1/locked\"\n\
             export HOME=\"$NOOK_TEST_TMP/nk1\"\n\
             '{nook}' daemon start || exit 99\n\
             cat \"$HOME/.nook/daemon.lock\" > \"$records/daemon\"\n\
             {detaches} pid \"$records/detached\"\n\
             {waits}\n\
             touch \"$records/ready\"\n\
             {ends}\n",
            records = home.path().display(),
            nook = env!("CARGO_BIN_EXE_nook"),
            detaches = stay_after("ignore HUP ignore INT ignore TERM fork setsid"),
            waits = wait_until_written("\"$records/detached\""),
        );
        let repo = repo(&home);
        let script = script(&home, repo.path(), &cargo)
            .arg("main")
            .args(arguments)
            .stdout(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("the script should start");
        Self { home, script }
    }

    fn wait_until_ready(&self) {
        wait_until(LONG, || {
            fs::metadata(self.home.path().join("ready")).map_err(|error| error.kind())
        });
    }

    fn record(&self, name: &str) -> String {
        fs::read_to_string(self.home.path().join(name))
            .unwrap_or_else(|error| panic!("{name} should be recorded: {error}"))
            .trim()
            .to_owned()
    }

    fn pid(&self, name: &str) -> Pid {
        let pid = self.record(name).parse().expect("it should be a pid");
        Pid::from_raw(pid).expect("it should not be 0")
    }

    /// Checks that what the fake `cargo` started and wrote is gone.
    fn assert_nothing_is_left(&self) {
        // Killed before the script ended. The system may need a moment to reap them.
        for name in ["daemon", "detached"] {
            wait_until_gone(self.pid(name));
        }
        let run = PathBuf::from(self.record("run"));
        assert_eq!(run.parent(), Some(self.home.path()));
        assert!(!run.exists(), "{} is left", run.display());
    }
}

/// A process and a directory like those of the run, but of another one.
struct Bystander<'a> {
    home: &'a Path,
    process: Child,
}

impl<'a> Bystander<'a> {
    fn start(home: &'a Path) -> Self {
        fs::create_dir(home.join("nkm.other")).expect("the directory should be created");
        let process = Command::new("/bin/sh")
            .args(["-c", &format!("exec {}", run_until_stopped())])
            .current_dir(home.join("nkm.other"))
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("the process should start");
        Self { home, process }
    }

    fn assert_untouched(&mut self) {
        let ended = self
            .process
            .try_wait()
            .expect("the process can be asked for");
        assert_eq!(ended, None);
        assert!(self.home.join("nkm.other").is_dir());
    }
}

impl Drop for Bystander<'_> {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn the_script_leaves_nothing_behind_and_exits_like_cargo_mutants() {
    let other = TempHome::new();
    let mut bystander = Bystander::start(other.path());
    let mut run = Run::start(&["--shard", "0/2"], "exit 2");

    let status = run.script.wait().expect("the script can be waited for");

    assert_eq!(status.code(), Some(2));
    run.assert_nothing_is_left();
    bystander.assert_untouched();
    let arguments = run.record("arguments");
    assert!(arguments.starts_with("mutants --no-config "), "{arguments}");
    assert!(
        arguments.contains(" --cargo-arg=--config-file="),
        "{arguments}"
    );
    // The tests of all packages decide about each mutant. What kills the run is left out, and on
    // Linux also the code that it does not compile.
    let kills = "--exclude-re replace ProcessGroup::(has|reaches) -> bool with true \
         --exclude-re replace == with != in ProcessGroup::(has|reaches) ";
    let left_out = if cfg!(target_os = "linux") {
        "--exclude crates/nook-core/src/system/delete/macos.rs \
         --exclude crates/nook-core/src/system/left/macos.rs \
         --exclude crates/nook-core/src/system/room/macos.rs \
         --exclude crates/nook-test-support/src/locked.rs "
    } else {
        ""
    };
    let expected = format!(" {kills}{left_out}--shard 0/2");
    assert!(arguments.ends_with(&expected), "{arguments}");
    let tests = " --test-package nook-agent,nook-cli,nook-client,nook-core,nook-presets,nook-protocol,nook-shell,nook-test-reader,nook-test-support,nook-tui \
         --minimum-test-timeout 900 ";
    assert!(arguments.contains(tests), "{arguments}");
    assert!(
        arguments.contains(" --exclude crates/nook-tui/** ")
            && arguments.contains(" --exclude crates/nook-fakes/** "),
        "{arguments}"
    );
    assert!(
        arguments.contains(" --exclude-re replace [-+*/%]=? with "),
        "{arguments}"
    );
    // On your own machine, `cargo mutants` runs the tests on the unchanged code.
    assert!(!arguments.contains("--baseline"), "{arguments}");
    // SIGINT still stops what the tests start.
    assert_eq!(run.record("interrupted"), "130");
}

#[test]
fn the_script_leaves_nothing_behind_when_it_is_stopped() {
    let other = TempHome::new();
    let mut bystander = Bystander::start(other.path());
    let mut run = Run::start(&[], &run_until_stopped());
    run.wait_until_ready();

    let group = Pid::from_child(&run.script);
    signal_group(group, Signal::TERM).expect("the script should run");
    let status = run.script.wait().expect("the script can be waited for");

    assert_eq!(status.code(), Some(143), "{:?}", status.signal());
    run.assert_nothing_is_left();
    bystander.assert_untouched();
}

/// Runs the script with a fake `cargo` that ends with `code`. Returns the code of the script,
/// its errors, and the arguments of each `cargo`, without the path of the configuration.
fn cargo_calls(arguments: &[&str], code: i32) -> (Option<i32>, String, Vec<String>) {
    let home = TempHome::new();
    let repo = repo(&home);
    // The limit for the memory is a runner, and only for Linux.
    let cargo = format!(
        "#!/bin/sh\necho \"$(env | grep -c '_LINUX_GNU_RUNNER=.*/limited$') $*\"\nexit {code}\n"
    );
    let output = script(&home, repo.path(), &cargo)
        .arg("main")
        .args(arguments)
        .output()
        .expect("the script should run");
    let limited = if cfg!(target_os = "linux") {
        "1 "
    } else {
        "0 "
    };
    let calls = stdout_of(&output)
        .lines()
        .map(|line| {
            let call = line.strip_prefix(limited).expect("the memory is limited");
            let words = call.split(' ').map(|word| {
                let config = word.ends_with("/nextest.toml");
                word.split_once('/')
                    .filter(|_| config)
                    .map_or(word, |(start, _)| start)
            });
            words.collect::<Vec<_>>().join(" ")
        })
        .collect();
    (output.status.code(), stderr_of(&output), calls)
}

/// Without that, a mutant that collects something without an end stops the whole computer.
#[cfg(target_os = "macos")]
#[test]
fn a_test_that_takes_too_much_memory_is_killed() {
    let home = TempHome::new();
    let repo = repo(&home);
    // `perl` stands for a test. It would end with 0 after a minute.
    let cargo = "#!/bin/sh\n/usr/bin/perl -e '$all = \"x\" x (200 << 20); sleep 60'\n\
                 echo \"ended with $?\"\n";
    let output = script(&home, repo.path(), cargo)
        .env("NOOK_TEST_MEMORY", "100000")
        .args(["main", "--only-unchanged"])
        .output()
        .expect("the script should run");

    assert_eq!(stdout_of(&output), "ended with 137\n");
}

/// How the tests run for a mutant, except for `--max-fail`.
const NEXTEST: &str = "nextest run --package=nook-agent --package=nook-cli --package=nook-client \
     --package=nook-core --package=nook-presets --package=nook-protocol --package=nook-shell --package=nook-test-reader \
     --package=nook-test-support --package=nook-tui --config-file=";

#[test]
fn the_tests_run_on_the_unchanged_code_as_for_a_mutant() {
    for code in [0, 100] {
        let (ended, error, calls) = cargo_calls(&["--only-unchanged"], code);

        assert_eq!(ended, Some(code), "{error}");
        assert_eq!(calls, [format!("{NEXTEST} --max-fail=1:immediate")]);
    }
    let part = ["--only-unchanged", "--partition", "slice:1/2"];
    let (_, _, calls) = cargo_calls(&part, 0);
    let expected = format!("{NEXTEST} --max-fail=1:immediate --partition slice:1/2");
    assert_eq!(calls, [expected]);
}

#[test]
fn a_shard_builds_the_unchanged_code_and_does_not_test_it() {
    let (ended, error, calls) = cargo_calls(&["--skip-unchanged", "--shard", "0/2"], 0);

    assert_eq!(ended, Some(0), "{error}");
    assert_eq!(calls.len(), 2, "{calls:#?}");
    assert_eq!(calls[0], format!("{NEXTEST} --no-run"));
    let mutants = &calls[1];
    assert!(mutants.starts_with("mutants --no-config "), "{mutants}");
    assert!(
        mutants.contains(" --cargo-arg=--config-file= --cargo-test-arg=--max-fail=1:immediate "),
        "{mutants}"
    );
    // Without `--timeout`, `cargo mutants` would take 300 seconds.
    assert!(
        mutants.contains(" --baseline=skip --timeout 1800 "),
        "{mutants}"
    );
    assert!(mutants.ends_with(" --shard 0/2"), "{mutants}");
}

/// The fake `cargo mutants` changes a file and calls its `cargo`, as the real one does. The fake
/// `cargo nextest` prints which tests start first.
#[test]
fn the_unit_tests_in_the_file_of_a_mutant_start_first() {
    for (file, first) in [
        (
            "nook-core/src/run/check.rs",
            "package(nook-core) and test(/^(run::check|run::tests)::/)",
        ),
        (
            "nook-cli/src/task/mod.rs",
            "package(nook-cli) and test(/^(task|tests)::/)",
        ),
        ("nook-cli/tests/task.rs", "none()"),
    ] {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write(format!("crates/{file}"), "");
        repo.write("crates/nook-core/src/other.rs", "");
        let cargo = format!(
            "#!/bin/sh\n\
             if [ \"$1\" = mutants ]; then\n\
             echo '() /* ~ changed by cargo-mutants ~ */' > crates/{file}\n\
             for word; do case \"$word\" in --cargo-arg=*) config=\"${{word#--cargo-arg=}}\" ;; esac; done\n\
             exec \"$CARGO\" nextest run \"$config\" --max-fail=1:immediate\n\
             fi\n\
             echo \"$4\"\n\
             grep -B 1 '^priority = 100$' \"${{3#--config-file=}}\"\n"
        );

        let output = script(&home, repo.path(), &cargo)
            .arg("main")
            .output()
            .expect("the script should run");

        assert_eq!(
            stdout_of(&output),
            format!("--max-fail=1:immediate\nfilter = '{first}'\npriority = 100\n"),
            "{}",
            stderr_of(&output)
        );
    }
}

/// Otherwise every mutant would count as unviable, and "Mutants" would pass.
#[test]
fn a_shard_tries_no_mutant_if_the_unchanged_code_does_not_build() {
    let (ended, error, calls) = cargo_calls(&["--skip-unchanged"], 101);

    assert_eq!(ended, Some(101), "{error}");
    assert_eq!(calls, [format!("{NEXTEST} --no-run")]);
}

#[test]
fn the_tests_on_the_unchanged_code_take_no_other_arguments() {
    let (ended, error, calls) = cargo_calls(&["--only-unchanged", "--jobs", "2"], 0);

    assert_eq!(ended, Some(64));
    assert!(error.contains("without other arguments"), "{error}");
    assert_eq!(calls, [""; 0]);
}

#[test]
fn the_diff_has_what_changed_since_the_branch_left_the_base() {
    let home = TempHome::new();
    let repo = repo(&home);
    for name in ["one", "two"] {
        let code = format!("fn moved_{name}() {{}}\n").repeat(9);
        repo.write(format!("crates/nook-core/src/{name}.rs"), &code);
    }
    repo.commit("files that move");
    repo.git(&["checkout", "-q", "-b", "change"]);
    for name in ["one", "two"] {
        let [from, to] = ["", "new_"].map(|new| format!("crates/nook-core/src/{new}{name}.rs"));
        let code = fs::read_to_string(repo.path().join(&from)).expect("it was written");
        repo.write(&to, format!("{code}fn added_{name}() {{}}\n"));
        repo.git(&["rm", "-q", &from]);
    }
    repo.write("crates/nook-core/src/committed.rs", "fn committed() {}\n");
    repo.commit("a change");
    repo.git(&["checkout", "-q", "main"]);
    repo.write("crates/nook-core/src/of_main.rs", "fn of_main() {}\n");
    repo.commit("another change");
    repo.git(&["checkout", "-q", "change"]);
    // cargo-mutants compares the diff with the files, so it has to have this too.
    repo.write("crates/nook-core/src/old.rs", "fn not_committed() {}\n");
    // Without the prefixes, cargo-mutants would not find the files.
    repo.git(&["config", "diff.noprefix", "true"]);
    // With so many files that have moved and got another name, Git would no longer see that.
    repo.git(&["config", "diff.renameLimit", "1"]);
    let cargo = "#!/bin/sh\n\
                 pwd -P\n\
                 for argument; do\n\
                 [ \"$before\" != --in-diff ] || cat \"$argument\"\n\
                 before=\"$argument\"\n\
                 done\n";

    // Not only at the root of the repository.
    let output = script(&home, &repo.path().join("crates/nook-core"), cargo)
        .arg("main")
        .output()
        .expect("the script should run");

    let shown = format!("{}{}", stdout_of(&output), stderr_of(&output));
    assert!(output.status.success(), "{shown}");
    let root = fs::canonicalize(repo.path()).expect("the repository exists");
    assert_eq!(shown.lines().next(), root.to_str());
    for line in [
        "+++ b/crates/nook-core/src/committed.rs",
        "+fn committed() {}",
        "+++ b/crates/nook-core/src/old.rs",
        "+fn not_committed() {}",
        "+fn added_one() {}",
        "+fn added_two() {}",
    ] {
        assert!(shown.lines().any(|shown| shown == line), "{line}: {shown}");
    }
    assert!(!shown.contains("of_main"), "{shown}");
    assert!(!shown.contains("+fn moved_"), "{shown}");
}

#[test]
fn the_script_fails_without_a_base_that_exists() {
    for (arguments, says) in [
        (&[][..], "usage: scripts/mutants.sh BASE"),
        (&["no-such-branch"][..], "no-such-branch"),
    ] {
        let home = TempHome::new();
        let repo = repo(&home);
        let output = script(&home, repo.path(), "#!/bin/sh\necho 'cargo ran'\n")
            .args(arguments)
            .output()
            .expect("the script should run");

        let error = stderr_of(&output);
        assert!(!output.status.success(), "{error}");
        assert!(error.contains(says), "{error}");
        assert_eq!(stdout_of(&output), "");
    }
}

fn ci_script(arguments: &[&str]) -> Output {
    Command::new("bash")
        .arg(CI_SCRIPT)
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .expect("the script should run")
}

#[test]
fn up_to_12_shards_share_the_mutants() {
    let home = TempHome::new();
    let list = home.path().join("mutants.txt");
    for (mutants, shards) in [
        (0, "[]"),
        (1, "[0]"),
        (5, "[0]"),
        (6, "[0,1]"),
        (50, "[0,1,2,3,4,5,6,7,8,9]"),
        (60, "[0,1,2,3,4,5,6,7,8,9,10,11]"),
        (700, "[0,1,2,3,4,5,6,7,8,9,10,11]"),
    ] {
        fs::write(&list, "a mutant\n".repeat(mutants)).expect("the file should be written");

        let output = ci_script(&["shards", list.to_str().expect("the path is UTF-8")]);

        assert!(output.status.success(), "{}", stderr_of(&output));
        assert_eq!(stdout_of(&output), format!("shards={shards}\n"));
    }
}

const ONE: &str = "crates/nook-core/src/a.rs:1:1: replace one -> bool with true";
const TWO: &str = "crates/nook-core/src/a.rs:2:1: replace two with ()";
const FIELD: &str = "crates/nook-core/src/c.rs:4:1: delete field x from struct Rect expression";
const THREE: &str = "crates/nook-tui/src/b.rs:3:9: replace && with || in three";

/// A list of cargo-mutants for one shard, and what is in it.
type List<'a> = (u32, &'a str, &'a [&'a str]);

/// What the job "Mutants" prints and whether it passes, if the job that lists the mutants
/// ended with `listed` and found `all`, the tests passed on the unchanged code, and the jobs
/// that try the mutants ended with `tried` and wrote `lists`.
fn report(listed: &str, all: Option<&[&str]>, tried: &str, lists: &[List]) -> (bool, String) {
    report_after(listed, all, "success", tried, lists)
}

/// Like [`report`], if the job that runs the tests on the unchanged code ended with
/// `unchanged`.
fn report_after(
    listed: &str,
    all: Option<&[&str]>,
    unchanged: &str,
    tried: &str,
    lists: &[List],
) -> (bool, String) {
    let home = TempHome::new();
    let results = home.path().join("results");
    let write = |path: &str, mutants: &[&str]| {
        let path = results.join(path);
        let directory = path.parent().expect("the file is in a directory");
        fs::create_dir_all(directory).expect("the directory should be created");
        let text: String = mutants.iter().flat_map(|mutant| [mutant, "\n"]).collect();
        fs::write(path, text).expect("the file should be written");
    };
    if let Some(all) = all {
        write("mutants-list/mutants.txt", all);
    }
    for (shard, list, mutants) in lists {
        write(&format!("mutants-shard-{shard}/{list}.txt"), mutants);
    }
    let output = ci_script(&[
        "report",
        results.to_str().expect("the path is UTF-8"),
        listed,
        unchanged,
        tried,
    ]);
    assert_eq!(stderr_of(&output), "");
    (output.status.success(), stdout_of(&output))
}

#[test]
fn the_report_passes_if_the_tests_noticed_every_mutant() {
    let (passed, shown) = report(
        "success",
        Some(&[ONE, TWO, THREE]),
        "success",
        &[
            (0, "caught", &[TWO]),
            (0, "missed", &[]),
            (0, "unviable", &[ONE]),
            (1, "caught", &[THREE]),
        ],
    );

    assert!(passed, "{shown}");
    assert_eq!(
        shown,
        "## Mutants\n\n\
         | Mutants | Caught | Missed | Timed out | Unviable | Not tried |\n\
         | --- | --- | --- | --- | --- | --- |\n\
         | 3 | 2 | 0 | 0 | 1 | 0 |\n"
    );
}

#[test]
fn the_report_passes_if_the_change_has_no_mutants() {
    // The tests on the unchanged code are not needed then.
    let (passed, shown) = report_after("success", Some(&[]), "skipped", "skipped", &[]);

    assert!(passed, "{shown}");
    assert_eq!(shown, "## Mutants\n\nThe change has no mutants.\n");
}

#[test]
fn the_report_fails_unless_the_tests_passed_on_the_unchanged_code() {
    // GitHub gives no result for a job that "Mutants" does not name in `needs`.
    for unchanged in ["failure", "cancelled", "skipped", ""] {
        let caught: List = (0, "caught", &[ONE]);
        let (passed, shown) =
            report_after("success", Some(&[ONE]), unchanged, "success", &[caught]);

        assert!(!passed, "{unchanged}: {shown}");
        assert_eq!(
            shown,
            format!(
                "## Mutants\n\n\
                 The tests did not pass on the unchanged code, so a caught mutant proves nothing. \
                 The job for that ended with `{unchanged}`.\n\n\
                 | Mutants | Caught | Missed | Timed out | Unviable | Not tried |\n\
                 | --- | --- | --- | --- | --- | --- |\n\
                 | 1 | 1 | 0 | 0 | 0 | 0 |\n"
            )
        );
    }
}

#[test]
fn the_report_fails_and_names_every_missed_mutant_of_all_shards() {
    let (passed, shown) = report(
        "success",
        Some(&[ONE, TWO, THREE]),
        "failure",
        &[
            (0, "caught", &[TWO]),
            (0, "missed", &[ONE]),
            (1, "missed", &[THREE]),
        ],
    );

    assert!(!passed, "{shown}");
    assert!(shown.contains("| 3 | 1 | 2 | 0 | 0 | 0 |\n"), "{shown}");
    assert!(
        shown.contains(&format!(
            "### Missed: no test notices these changes\n\n- `{ONE}`\n- `{THREE}`\n"
        )),
        "{shown}"
    );
}

#[test]
fn the_report_fails_if_not_every_mutant_has_a_result() {
    let all = Some(&[ONE, TWO][..]);
    let both: List = (0, "caught", &[ONE, TWO]);
    for (what, listed, all, tried, lists, says) in [
        (
            "a mutant timed out",
            "success",
            all,
            "failure",
            &[(0, "caught", &[ONE][..]), (0, "timeout", &[TWO][..])][..],
            format!("did not end in time\n\n- `{TWO}`\n"),
        ),
        (
            "a shard has no results",
            "success",
            all,
            "cancelled",
            &[(0, "caught", &[ONE][..])][..],
            format!("### Not tried\n\n- `{TWO}`\n"),
        ),
        (
            "no shard ran",
            "success",
            all,
            "skipped",
            &[][..],
            format!("### Not tried\n\n- `{ONE}`\n- `{TWO}`\n"),
        ),
        (
            "no mutant was tried although every shard passed",
            "success",
            all,
            "success",
            &[(0, "caught", &[][..])][..],
            format!("### Not tried\n\n- `{ONE}`\n- `{TWO}`\n"),
        ),
        (
            "two shards tried the same mutant",
            "success",
            all,
            "success",
            &[both, (1, "caught", &[TWO][..])][..],
            format!("### Tried more than once, or not in the list\n\n- `{TWO}`\n"),
        ),
        (
            "a shard failed after it tried its mutants",
            "success",
            all,
            "failure",
            &[both][..],
            "The jobs that try the mutants ended with `failure`.\n".to_owned(),
        ),
        (
            "the mutants were not listed",
            "failure",
            None,
            "skipped",
            &[][..],
            "The mutants could not be listed. The job for that ended with `failure`.\n".to_owned(),
        ),
        (
            "the list was lost",
            "success",
            None,
            "success",
            &[both][..],
            "The mutants could not be listed. The job for that ended with `success`.\n".to_owned(),
        ),
    ] {
        let (passed, shown) = report(listed, all, tried, lists);

        assert!(!passed, "{what}: {shown}");
        assert!(shown.contains(&says), "{what}: {shown}");
    }
}

/// A checkout with a function and its test, and what `keep` chooses in it.
struct Checkout {
    home: TempHome,
    repo: TestRepo,
}

impl Checkout {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write(
            "crates/nook-core/src/old/tests.rs",
            "#[test]\nfn first() {}\n\n#[tokio::test]\nasync fn second() {}\n",
        );
        repo.commit("tests");
        Self { home, repo }
    }

    /// Writes these lists into the directory `name`, and returns it.
    fn lists(&self, name: &str, lists: &[(&str, &[&str])]) -> PathBuf {
        let directory = self.home.path().join(name);
        fs::create_dir_all(&directory).expect("the directory should be created");
        for (list, mutants) in lists {
            let text: String = mutants.iter().flat_map(|mutant| [mutant, "\n"]).collect();
            fs::write(directory.join(format!("{list}.txt")), text).expect("it should be written");
        }
        directory
    }

    /// The lists of what to try and of what was caught, if the last run left `before`.
    fn keep(&self, before: &Path) -> [Vec<String>; 2] {
        let now = self.lists("now", &[("mutants", &[TWO, FIELD, ONE, THREE])]);
        let output = Command::new("bash")
            .args([CI_SCRIPT, "keep"])
            .args([&now, before])
            .current_dir(self.repo.path())
            .output()
            .expect("the script should run");
        assert!(output.status.success(), "{}", stderr_of(&output));
        ["to-try", "caught"].map(|list| {
            let text = fs::read_to_string(now.join(format!("{list}.txt")));
            let text = text.expect("the list is there");
            text.lines().map(str::to_owned).collect()
        })
    }
}

#[test]
fn only_what_no_test_noticed_is_tried_again_if_only_tests_were_added() {
    let checkout = Checkout::new();
    let nothing = checkout.home.path().join("nothing");
    let all = [vec![ONE, TWO, FIELD, THREE], vec![]];
    assert_eq!(checkout.keep(&nothing), all);

    // What the first run leaves.
    let before = checkout.lists("before", &[("caught", &[THREE, FIELD, ONE, "gone"])]);
    let commit = checkout.repo.head();
    let head = checkout.repo.git(&["rev-parse", "HEAD~1"]);
    fs::write(before.join("head.txt"), &head).expect("it should be written");
    fs::write(before.join("commit.txt"), format!("{commit}\n")).expect("it should be written");
    // cargo-mutants would try the one for the field anyway.
    let rest = [vec![TWO, FIELD], vec![ONE, THREE]];
    assert_eq!(checkout.keep(&before), rest);

    let tests = "crates/nook-core/src/old/tests.rs";
    let both = "#[test]\nfn first() {}\n\n#[tokio::test]\nasync fn second() {}\n";
    let third = "#[test]\nfn third() {}\n";
    for (path, text, expected) in [
        (tests, format!("{both}{third}"), &rest),
        (
            "crates/nook-core/tests/all/main.rs",
            third.to_owned(),
            &rest,
        ),
        // Each of these can be why a test no longer notices a mutant.
        (tests, both.replace("{}", "{ }"), &all),
        (tests, "#[test]\nfn first() {}\n".to_owned(), &all),
        (tests, format!("#[ignore]\n{both}"), &all),
        (tests, format!("#[cfg(windows)]\n{both}"), &all),
        (tests, format!("/*\n{both}*/\n"), &all),
        // It is no test in spite of its name.
        (
            "crates/nook-core/src/run/rust_tests.rs",
            third.to_owned(),
            &all,
        ),
        (
            "crates/nook-core/src/old.rs",
            "fn old() {}\nfn new() {}\n".to_owned(),
            &all,
        ),
        ("Cargo.toml", "[workspace]\n".to_owned(), &all),
    ] {
        checkout
            .repo
            .git(&["checkout", "-q", "-B", "change", &commit]);
        checkout.repo.write(path, &text);
        checkout.repo.commit("a change");
        assert_eq!(checkout.keep(&before), *expected, "{path}: {text}");
    }

    // The commit of then is nowhere to be found.
    checkout
        .repo
        .git(&["checkout", "-q", "-B", "change", &commit]);
    fs::write(before.join("commit.txt"), "0".repeat(40)).expect("it should be written");
    assert_eq!(checkout.keep(&before), all);
}

#[test]
fn the_report_counts_what_an_earlier_run_found_and_leaves_it_for_the_next_one() {
    let checkout = Checkout::new();
    let results = checkout.home.path().join("results");
    let report = |unchanged: &str, tried: &str| {
        let results = results.to_str().expect("the path is UTF-8");
        let output = ci_script(&["report", results, "success", unchanged, tried]);
        assert_eq!(stderr_of(&output), "");
        (output.status.success(), stdout_of(&output))
    };
    let list = |to_try: &[&str]| {
        let lists: [(&str, &[&str]); 4] = [
            ("mutants", &[ONE, TWO, THREE]),
            ("to-try", to_try),
            ("caught", &[ONE, THREE]),
            ("commit", &["a commit"]),
        ];
        checkout.lists("results/mutants-list", &lists);
    };
    let left = |name: &str| fs::read_to_string(results.join("mutants-result").join(name)).ok();

    list(&[TWO]);
    // Nobody knows what happened to the rest, and nothing is kept.
    let (passed, shown) = report("skipped", "skipped");
    assert!(!passed && shown.contains("### Not tried"), "{shown}");
    assert_eq!(left("commit.txt"), None);

    // One that was kept was tried again, and what was found now counts.
    let both: [(&str, &[&str]); 2] = [("caught", &[TWO]), ("missed", &[THREE])];
    checkout.lists("results/mutants-shard-0", &both);
    let (passed, shown) = report("success", "failure");
    assert!(
        !passed && shown.contains("| 3 | 2 | 1 | 0 | 0 | 0 |"),
        "{shown}"
    );
    assert_eq!(left("caught.txt"), Some(format!("{ONE}\n{TWO}\n")));

    checkout.lists("results/mutants-shard-0", &[("missed", &[])]);
    let (passed, shown) = report("success", "success");
    assert!(
        passed && shown.contains("| 3 | 3 | 0 | 0 | 0 | 0 |"),
        "{shown}"
    );
    assert!(
        shown.contains("2 of them were noticed in an earlier run."),
        "{shown}"
    );
    let all = format!("{ONE}\n{TWO}\n{THREE}\n");
    assert_eq!(left("caught.txt"), Some(all));
    assert_eq!(left("commit.txt"), Some("a commit\n".to_owned()));

    // The next attempt fails on the unchanged code, and takes back what this one left.
    assert!(!report("failure", "success").0);
    assert_eq!(left("commit.txt"), None);

    // Nothing is left to try, so the jobs for that did not run.
    fs::remove_dir_all(results.join("mutants-shard-0")).expect("it should be deleted");
    let kept: [(&str, &[&str]); 2] = [("to-try", &[]), ("caught", &[ONE, TWO, THREE])];
    checkout.lists("results/mutants-list", &kept);
    let (passed, shown) = report("skipped", "skipped");
    assert!(
        passed && shown.contains("| 3 | 3 | 0 | 0 | 0 | 0 |"),
        "{shown}"
    );
    assert!(!report("failure", "skipped").0);
}

#[test]
fn the_first_test_that_failed_is_named_for_each_caught_mutant() {
    let home = TempHome::new();
    let log = home.path().join("log");
    fs::create_dir(&log).expect("the directory should be created");
    for (name, text) in [
        (
            "a.log",
            format!(
                "\n*** {ONE}\n\n*** mutation diff:\n\n*** cargo nextest run\n\
                 \x1b[32;1m        PASS\x1b[0m [   0.1s] (  1/273) nook-core a::passes\n\
                 \x1b[31;1m        FAIL\x1b[0m [   0.2s] (  2/273) nook-core a::fails\n\
                 \x1b[31;1m     SIGKILL\x1b[0m [   0.2s] (  3/273) nook-core a::stopped\n"
            ),
        ),
        (
            "b.log",
            format!("*** {TWO}\n     TIMEOUT [ 300.0s] nook-cli::all b::waits\n"),
        ),
        ("c.log", format!("*** {THREE}\nerror: it does not build\n")),
    ] {
        fs::write(log.join(name), text).expect("the log should be written");
    }

    let output = ci_script(&["caught-by", home.path().to_str().expect("it is UTF-8")]);

    let expected = format!("nook-core a::fails\t{ONE}\nnook-cli::all b::waits\t{TWO}\n");
    assert_eq!(stdout_of(&output), expected);
}
