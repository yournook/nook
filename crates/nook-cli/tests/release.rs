//! Tests of `scripts/release.sh`, `scripts/install.sh`, and `scripts/try-release.sh`. No test uses the network: the files come
//! from a directory, a server of the test, or a fake `curl`.

use std::env::consts::{ARCH, OS};
use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;

use nook_test_support::{TempHome, TestRepo, stderr_of, stdout_of, write_app, write_executable};

const INSTALL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/install.sh");
const RELEASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/release.sh");
const TRY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/try-release.sh");
const INSTALL_PAGE: &str = include_str!("../../../docs/install.md");
const CARGO_TOML: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml");
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// What `nook --version` of this build says.
const SAYS: &str = concat!("nook ", env!("NOOK_SAYS_VERSION"), "\n");
const LICENSES: &str = "The licenses of the libraries\n";

const TARGETS: [&str; 3] = [
    "aarch64-apple-darwin",
    "aarch64-unknown-linux-musl",
    "x86_64-unknown-linux-musl",
];

const APP_ARCHIVE: &str = "nook-app-aarch64-apple-darwin.tar.gz";
const APP_IMAGE: &str = "nook-app-aarch64-apple-darwin.dmg";

/// The `sh` of this system, and dash, which is the `sh` of Debian and which macOS has too.
fn shells() -> impl Iterator<Item = &'static str> {
    ["/bin/sh", "/bin/dash"]
        .into_iter()
        .filter(|shell| Path::new(shell).exists())
}

fn succeeded(output: &Output) -> String {
    assert!(output.status.success(), "{}", stderr_of(output));
    stdout_of(output)
}

fn names_in(directory: &Path) -> Vec<String> {
    let entries = fs::read_dir(directory).expect("the directory should be read");
    let name = |entry: std::io::Result<fs::DirEntry>| {
        let name = entry.expect("the entry should be read").file_name();
        name.into_string().expect("the name is UTF-8")
    };
    let mut names: Vec<_> = entries.map(name).collect();
    names.sort();
    names
}

/// The files of a release are in `files`, and programs that come first in `PATH` in `bin`.
struct Machine {
    home: TempHome,
}

impl Machine {
    /// The program for each target is a script that prints the target.
    fn new() -> Self {
        let machine = Self::without_files();
        for target in TARGETS {
            machine.package(target, &format!("#!/bin/sh\necho nook for {target}\n"));
        }
        machine.assemble();
        machine
    }

    fn with_this_build() -> Self {
        let machine = Self::without_files();
        let system = if OS == "macos" {
            "apple-darwin"
        } else {
            "unknown-linux-musl"
        };
        let this = format!("{ARCH}-{system}");
        for target in TARGETS.into_iter().filter(|target| *target != this) {
            machine.package(target, "#!/bin/sh\nexit 1\n");
        }
        machine.package_file(env!("CARGO_BIN_EXE_nook"), &this);
        machine.assemble();
        machine
    }

    /// Every target has the same program, which says that it is the version of this build.
    fn with_program(script: &str) -> Self {
        let machine = Self::without_files();
        let version = format!("[ \"$1\" != --version ] || {{ echo nook {VERSION}; exit; }}");
        for target in TARGETS {
            machine.package(target, &format!("#!/bin/sh\n{version}\n{script}\n"));
        }
        machine.assemble();
        machine
    }

    fn trial(&self) -> Command {
        let mut script = self.command("bash");
        script.args([TRY, "files"]);
        script
    }

    fn try_release(&self) -> Output {
        self.trial().output().expect("the script should run")
    }

    fn without_files() -> Self {
        let machine = Self {
            home: TempHome::new(),
        };
        for name in ["files", "bin", "tmp"] {
            fs::create_dir(machine.path(name)).expect("the directory should be created");
        }
        machine
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn command(&self, program: &str) -> Command {
        let tools = std::env::var("PATH").expect("PATH is set");
        let mut command = self.home.command(program);
        command
            .env("PATH", format!("{}:{tools}", self.path("bin").display()))
            .env("TMPDIR", self.path("tmp"))
            // The server of a test is not behind the proxy of the user.
            .env("no_proxy", "*")
            .env_remove("NOOK_INSTALL_DIR")
            .env_remove("NOOK_VERSION")
            .env_remove("NOOK_DOWNLOAD_URL")
            .current_dir(self.home.path())
            .stdin(Stdio::null());
        command
    }

    fn release(&self, arguments: &[&str]) -> Output {
        let mut script = self.command("bash");
        script.arg(RELEASE).args(arguments);
        script.output().expect("the script should run")
    }

    fn package(&self, target: &str, program: &str) {
        fs::write(self.path("program"), program).expect("the program should be written");
        self.package_file("program", target);
    }

    fn package_file(&self, program: &str, target: &str) {
        fs::write(self.path("licenses"), LICENSES).expect("the licenses should be written");
        succeeded(&self.release(&["package", program, target, "files", "licenses"]));
    }

    fn assemble(&self) {
        self.assemble_with_app(VERSION);
    }

    fn assemble_with_app(&self, version: &str) {
        write_app(&self.path("nook.app"), version);
        let mut tar = self.command("tar");
        let tar = tar.args(["-czf", &format!("files/{APP_ARCHIVE}"), "nook.app"]);
        succeeded(&tar.output().expect("tar should run"));
        // Nothing here opens it.
        fs::write(self.path("files").join(APP_IMAGE), "").expect("the file should be written");
        succeeded(&self.release(&["assemble", "files"]));
    }

    fn runs_on(&self, system: &str, machine: &str) {
        let uname =
            format!("#!/bin/sh\ncase \"$1\" in -s) echo {system} ;; -m) echo {machine} ;; esac\n");
        write_executable(&self.path("bin/uname"), &uname);
        // What a Mac with Intel and Linux do.
        let sysctl = match (system, machine) {
            ("Darwin", "arm64") => "#!/bin/sh\n[ \"$*\" = '-n hw.optional.arm64' ] && echo 1\n",
            _ => "#!/bin/sh\nexit 1\n",
        };
        write_executable(&self.path("bin/sysctl"), sysctl);
    }

    fn install_script(&self, shell: &str) -> Command {
        let mut script = self.command(shell);
        script.arg(INSTALL).env(
            "NOOK_DOWNLOAD_URL",
            format!("file://{}", self.path("files").display()),
        );
        script
    }

    fn installed(&self) -> PathBuf {
        self.path(".local/bin/nook")
    }

    fn install_an_old_one(&self) -> &'static str {
        let old = "#!/bin/sh\necho nook 0.0.1\n";
        fs::create_dir_all(self.path(".local/bin")).expect("the directory should be created");
        fs::write(self.installed(), old).expect("the program should be written");
        old
    }

    #[track_caller]
    fn assert_refused(&self, script: &mut Command, says: &str) {
        let old = self.install_an_old_one();

        let output = script.output().expect("the script should run");

        let error = stderr_of(&output);
        assert!(!output.status.success(), "{says}: {}", stdout_of(&output));
        assert!(error.contains(says), "{says}: {error}");
        let now = fs::read_to_string(self.installed()).expect("nook should be there");
        assert_eq!(now, old, "{says}");
        assert_eq!(names_in(&self.path(".local/bin")), ["nook"], "{says}");
        assert_eq!(names_in(&self.path("tmp")), [""; 0], "{says}");
    }
}

#[test]
fn the_nook_of_this_build_is_installed_and_prints_its_version() {
    let machine = Machine::with_this_build();
    machine.install_an_old_one();

    let script = machine.install_script("/bin/sh").output();

    let said = succeeded(&script.expect("the script should run"));
    let nook = machine.installed();
    let installed = format!("Installed {} as {}\n", SAYS.trim_end(), nook.display());
    assert!(said.contains(&installed), "{said}");
    let nook = machine.home.command(nook).arg("--version").output();
    let nook = nook.expect("nook should run");
    assert_eq!(succeeded(&nook), SAYS);
}

#[test]
fn only_a_nook_of_this_version_that_is_a_release_passes_the_check_of_the_workflow() {
    let machine = Machine::without_files();
    let says = |version: &str| {
        write_executable(
            &machine.path("program"),
            &format!("#!/bin/sh\necho 'nook {version}'\n"),
        );
        machine.release(&["check", "./program"])
    };
    succeeded(&says(VERSION));
    let developers = format!("{VERSION} (build for developers, c0ffee)");
    for version in ["99.0.0", &developers] {
        let output = says(version);
        assert!(!output.status.success(), "{version}");
        let error = stderr_of(&output);
        assert!(error.contains(&format!("not nook {VERSION}")), "{error}");
    }
}

#[test]
fn each_system_and_processor_gets_its_program() {
    let machine = Machine::new();
    for (system, processor, target) in [
        ("Darwin", "arm64", "aarch64-apple-darwin"),
        ("Linux", "aarch64", "aarch64-unknown-linux-musl"),
        ("Linux", "arm64", "aarch64-unknown-linux-musl"),
        ("Linux", "x86_64", "x86_64-unknown-linux-musl"),
        ("Linux", "amd64", "x86_64-unknown-linux-musl"),
    ] {
        machine.runs_on(system, processor);
        for shell in shells() {
            let _ = fs::remove_dir_all(machine.path(".local"));

            let output = machine.install_script(shell).output();

            let said = succeeded(&output.expect("the script should run"));
            let nook = machine.installed();
            let installed = format!("Installed nook for {target} as {}\n", nook.display());
            assert!(said.contains(&installed), "{shell}: {said}");
            let mode = fs::metadata(&nook).expect("nook should be there");
            assert_eq!(mode.permissions().mode() & 0o777, 0o755);
            assert_eq!(names_in(&machine.path(".local/bin")), ["nook"]);
            assert_eq!(names_in(&machine.path("tmp")), [""; 0]);
        }
    }
}

#[test]
fn a_shell_under_rosetta_gets_the_program_for_apple_silicon() {
    let machine = Machine::new();
    machine.runs_on("Darwin", "x86_64");
    let sysctl = "#!/bin/sh\n[ \"$*\" = '-n hw.optional.arm64' ] && echo 1\n";
    write_executable(&machine.path("bin/sysctl"), sysctl);

    let output = machine.install_script("/bin/sh").output();

    let said = succeeded(&output.expect("the script should run"));
    assert!(said.contains("nook for aarch64-apple-darwin"), "{said}");
}

#[test]
fn a_system_without_a_program_changes_nothing() {
    let machine = Machine::new();
    for (system, processor, says) in [
        (
            "FreeBSD",
            "x86_64",
            "only on macOS and Linux, not on FreeBSD",
        ),
        ("Darwin", "x86_64", "needs a Mac with Apple silicon"),
        ("Linux", "riscv64", "no nook for the processor riscv64"),
    ] {
        machine.runs_on(system, processor);
        for shell in shells() {
            machine.assert_refused(&mut machine.install_script(shell), says);
        }
    }
}

#[test]
fn files_that_are_wrong_change_nothing() {
    const FILE: &str = "nook-x86_64-unknown-linux-musl.tar.gz";
    type Damage = fn(&Machine);
    let cases: [(Damage, &str); 6] = [
        (
            |machine| {
                let other = machine.path("files/nook-aarch64-apple-darwin.tar.gz");
                fs::copy(other, machine.path("files").join(FILE)).expect("it should be copied");
            },
            "the checksum of nook-x86_64-unknown-linux-musl.tar.gz is ",
        ),
        (
            |machine| {
                let sums = "0000  install.sh\n";
                fs::write(machine.path("files/SHA256SUMS"), sums).expect("it should be written");
            },
            "SHA256SUMS has no checksum for nook-x86_64-unknown-linux-musl.tar.gz",
        ),
        (
            |machine| {
                fs::remove_file(machine.path("files/SHA256SUMS")).expect("it should be deleted");
            },
            "/files/SHA256SUMS\n",
        ),
        (
            |machine| {
                fs::remove_file(machine.path("files").join(FILE)).expect("it should be deleted");
            },
            "/files/nook-x86_64-unknown-linux-musl.tar.gz\n",
        ),
        (
            |machine| {
                fs::write(machine.path("files").join(FILE), "text").expect("it should be written");
                machine.assemble();
            },
            "could not unpack nook-x86_64-unknown-linux-musl.tar.gz",
        ),
        (
            |machine| {
                machine.package("x86_64-unknown-linux-musl", "#!/bin/sh\nexit 1\n");
                machine.assemble();
            },
            "the downloaded nook does not run here",
        ),
    ];
    for (damage, says) in cases {
        let machine = Machine::new();
        machine.runs_on("Linux", "x86_64");
        damage(&machine);
        for shell in shells() {
            machine.assert_refused(&mut machine.install_script(shell), says);
        }
    }
}

#[test]
fn a_download_that_breaks_off_changes_nothing() {
    let machine = Machine::new();
    machine.runs_on("Linux", "x86_64");
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port should be free");
    let address = listener.local_addr().expect("it has an address");
    let files = machine.path("files");
    // It ends with the process of the test.
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = BufReader::new(stream.expect("curl should connect"));
            let mut line = String::new();
            stream.read_line(&mut line).expect("curl should ask");
            let file = line.split(' ').nth(1).expect("the request has a path");
            let file = file.to_owned();
            let content = fs::read(files.join(file.trim_start_matches('/')));
            let content = content.expect("the file exists");
            while line != "\r\n" {
                line.clear();
                stream.read_line(&mut line).expect("the request has an end");
            }
            let sent = if file.ends_with(".tar.gz") {
                content.len() / 2
            } else {
                content.len()
            };
            let length = content.len();
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n");
            let stream = stream.get_mut();
            stream.write_all(head.as_bytes()).expect("curl should read");
            stream
                .write_all(&content[..sent])
                .expect("curl should read");
        }
    });
    for shell in shells() {
        let mut script = machine.install_script(shell);
        script.env("NOOK_DOWNLOAD_URL", format!("http://{address}"));
        let says =
            format!("could not download http://{address}/nook-x86_64-unknown-linux-musl.tar.gz");
        machine.assert_refused(&mut script, &says);
    }
}

#[test]
fn a_first_installation_that_fails_creates_no_directory() {
    let machine = Machine::new();
    machine.runs_on("Linux", "x86_64");
    fs::write(machine.path("files/SHA256SUMS"), "").expect("the file should be written");

    let output = machine.install_script("/bin/sh").output();

    assert!(!output.expect("the script should run").status.success());
    assert!(!machine.path(".local").exists());
}

#[test]
fn a_directory_that_cannot_be_used_is_refused() {
    let machine = Machine::new();
    let mut relative = machine.install_script("/bin/sh");
    relative.env("NOOK_INSTALL_DIR", "bin");
    machine.assert_refused(
        &mut relative,
        "NOOK_INSTALL_DIR is not an absolute path: bin",
    );

    fs::create_dir_all(machine.path("other/nook")).expect("the directory should be created");
    let mut taken = machine.install_script("/bin/sh");
    taken.env("NOOK_INSTALL_DIR", machine.path("other"));
    machine.assert_refused(&mut taken, "/other/nook is a directory");
    assert_eq!(names_in(&machine.path("other/nook")), [""; 0]);
}

#[test]
fn a_system_without_curl_or_a_tool_for_checksums_changes_nothing() {
    let machine = Machine::new();
    machine.runs_on("Linux", "x86_64");
    let tools = machine.path("tools");
    fs::create_dir(&tools).expect("the directory should be created");
    for (tool, says) in [
        ("uname", "curl is not installed"),
        ("curl", "neither sha256sum nor shasum is installed"),
    ] {
        // As `uname`. It is not called as `curl`.
        let says_linux = "#!/bin/sh\n[ \"$1\" = -m ] && echo x86_64 || echo Linux\n";
        write_executable(&tools.join(tool), says_linux);
        let mut script = machine.install_script("/bin/sh");
        script.env("PATH", &tools);
        machine.assert_refused(&mut script, says);
    }
}

#[test]
fn it_says_what_to_add_to_path_only_if_the_directory_is_missing_there() {
    let machine = Machine::new();
    machine.runs_on("Linux", "x86_64");
    let directory = machine.path("my programs");
    let install = |path: &str| {
        let mut script = machine.install_script("/bin/sh");
        script.env("NOOK_INSTALL_DIR", &directory).env("PATH", path);
        succeeded(&script.output().expect("the script should run"))
    };
    let tools = std::env::var("PATH").expect("PATH is set");
    let tools = format!("{}:{tools}", machine.path("bin").display());
    let directory = directory.display();
    let line = format!("\n    export PATH=\"{directory}:$PATH\"\n");

    let missing = install(&tools);
    let longer = install(&format!("{directory}/other:{tools}"));
    let there = install(&format!("{directory}:{tools}"));

    assert!(missing.ends_with(&line), "{missing}");
    assert!(longer.ends_with(&line), "{longer}");
    let last = format!("Installed nook for x86_64-unknown-linux-musl as {directory}/nook\n");
    assert!(there.ends_with(&last), "{there}");
}

#[test]
fn the_files_come_from_the_latest_release_or_from_that_of_a_version() {
    const RELEASES: &str = "https://github.com/yournook/nook/releases";
    let machine = Machine::new();
    machine.runs_on("Linux", "x86_64");
    let curl = "#!/bin/sh\n\
                for argument; do\n\
                [ \"$before\" != --output ] || to=\"$argument\"\n\
                before=\"$argument\"\n\
                done\n\
                echo \"$argument\" >> \"$HOME/asked\"\n\
                cp \"$HOME/files/${argument##*/}\" \"$to\"\n";
    write_executable(&machine.path("bin/curl"), curl);
    for (version, from) in [
        (None, "latest/download"),
        (Some("0.1.0"), "download/v0.1.0"),
        (Some("v0.1.0"), "download/v0.1.0"),
    ] {
        let _ = fs::remove_file(machine.path("asked"));
        let mut script = machine.install_script("/bin/sh");
        script.env_remove("NOOK_DOWNLOAD_URL");
        if let Some(version) = version {
            script.env("NOOK_VERSION", version);
        }

        succeeded(&script.output().expect("the script should run"));

        let asked = fs::read_to_string(machine.path("asked")).expect("curl should run");
        let expected = format!(
            "{RELEASES}/{from}/SHA256SUMS\n\
             {RELEASES}/{from}/nook-x86_64-unknown-linux-musl.tar.gz\n"
        );
        assert_eq!(asked, expected);
    }
}

#[test]
fn a_release_has_the_archives_the_script_the_formula_and_the_checksums() {
    let machine = Machine::new();

    let mut expected = vec!["SHA256SUMS".to_owned(), "install.sh".to_owned()];
    expected.extend(TARGETS.map(|target| format!("nook-{target}.tar.gz")));
    expected.extend([APP_ARCHIVE, APP_IMAGE].map(str::to_owned));
    expected.sort();
    expected.push("nook.rb".to_owned());
    assert_eq!(names_in(&machine.path("files")), expected);
    let read = |name: &str| fs::read_to_string(machine.path("files").join(name)).expect(name);
    let sums = read("SHA256SUMS");
    let mut pairs: Vec<_> = sums
        .lines()
        .map(|line| line.split_once("  ").expect("a checksum and a name"))
        .collect();
    pairs.sort_by_key(|(_, name)| *name);
    let names: Vec<_> = pairs.iter().map(|(_, name)| *name).collect();
    assert_eq!(names, expected[1..]);
    let formula = read("nook.rb");
    assert!(formula.starts_with("class Nook < Formula\n"), "{formula}");
    assert!(formula.contains(&format!("\n  version \"{VERSION}\"\n")));
    assert!(!formula.contains('@'), "{formula}");
    for target in TARGETS {
        let file = format!("nook-{target}.tar.gz");
        let (sum, _) = pairs.iter().find(|(_, name)| *name == file).expect(&file);
        let expected = format!(
            "      url \"https://github.com/yournook/nook/releases/download/v{VERSION}/{file}\"\n      \
             sha256 \"{sum}\"\n"
        );
        assert!(formula.contains(&expected), "{expected}: {formula}");
    }
    let licenses = "prefix.install \"THIRD-PARTY-LICENSES.txt\"\n";
    assert!(formula.contains(licenses), "{formula}");
    for target in TARGETS {
        let archive = format!("files/nook-{target}.tar.gz");
        let tar = |arguments: &[&str]| {
            let output = machine.command("tar").args(arguments).output();
            succeeded(&output.expect("tar should run"))
        };
        assert_eq!(
            tar(&["-tzf", &archive]),
            "nook\nLICENSE\nTHIRD-PARTY-LICENSES.txt\n"
        );
        let licenses = tar(&["-xzOf", &archive, "THIRD-PARTY-LICENSES.txt"]);
        assert_eq!(licenses, LICENSES);
    }
}

#[test]
fn an_archive_without_the_licenses_of_the_libraries_is_refused() {
    let machine = Machine::without_files();
    fs::write(machine.path("program"), "").expect("the program should be written");
    fs::write(machine.path("empty"), "").expect("the file should be written");
    for licenses in ["missing", "empty"] {
        let output = machine.release(&["package", "program", TARGETS[0], "files", licenses]);

        assert!(!output.status.success());
        let says = format!("error: there are no licenses of the libraries in {licenses}\n");
        assert_eq!(stderr_of(&output), says);
        assert_eq!(names_in(&machine.path("files")), [""; 0]);
    }
}

#[test]
fn only_an_app_of_this_release_with_its_licenses_is_packaged() {
    let machine = Machine::without_files();
    let app = machine.path("made/nook.app");
    let package = || machine.release(&["package-app", "made/nook.app", "files"]);
    let refused = |says: &str| {
        let output = package();
        assert!(!output.status.success());
        assert_eq!(stderr_of(&output), format!("error: {says}\n"));
        assert_eq!(names_in(&machine.path("files")), [""; 0]);
    };
    write_app(&app, "99.0.0");
    refused(&format!("made/nook.app is not nook {VERSION}"));
    write_app(&app, VERSION);
    let about = app.join("Contents/Info.plist");
    let of_release = fs::read_to_string(&about).expect("the file should be read");
    let of_developers = of_release.replace("NookRelease", "CFBundleName");
    fs::write(&about, of_developers).expect("the file should be written");
    refused("made/nook.app was not built for a release");
    fs::write(&about, of_release).expect("the file should be written");
    let licenses = app.join("Contents/Resources/THIRD-PARTY-LICENSES.txt");
    fs::write(&licenses, "").expect("the file should be written");
    refused("there are no licenses of the libraries in made/nook.app");
    fs::write(&licenses, LICENSES).expect("the file should be written");

    succeeded(&package());

    let mut tar = machine.command("tar");
    let tar = tar.args(["-xzf", &format!("files/{APP_ARCHIVE}")]).output();
    succeeded(&tar.expect("tar should run"));
    let mut same = machine.command("diff");
    let same = same.args(["-r", "nook.app", "made/nook.app"]).output();
    assert_eq!(succeeded(&same.expect("diff should run")), "");
}

/// With the tools of macOS, which are on no other system.
#[cfg(target_os = "macos")]
#[test]
fn the_disk_image_has_the_app_of_this_release_and_the_way_to_the_applications() {
    let machine = Machine::without_files();
    let app = machine.path("made/nook.app");
    let signed = || {
        let sign = Command::new("codesign")
            .args(["--force", "--sign", "-"])
            .arg(&app)
            .output();
        succeeded(&sign.expect("codesign should run"));
    };
    write_app(&app, "99.0.0");
    let package = || machine.release(&["package-image", "made/nook.app", "files"]);
    let says = format!("error: made/nook.app is not nook {VERSION}\n");
    assert_eq!(stderr_of(&package()), says);

    write_app(&app, VERSION);
    signed();
    succeeded(&package());
    assert_eq!(names_in(&machine.path("files")), [APP_IMAGE]);
    succeeded(&machine.release(&["check-image", "files"]));

    let program = app.join("Contents/MacOS/nook");
    fs::write(&program, "#!/bin/sh\necho nook 99.0.0\n").expect("the program should be written");
    signed();
    succeeded(&package());
    let refused = machine.release(&["check-image", "files"]);
    assert!(stderr_of(&refused).contains("and not nook"), "{refused:?}");
}

#[test]
fn a_release_without_one_of_the_archives_is_refused() {
    let archives = TARGETS.map(|target| format!("nook-{target}.tar.gz"));
    let of_app = [APP_ARCHIVE, APP_IMAGE].map(str::to_owned);
    for archive in archives.into_iter().chain(of_app) {
        let machine = Machine::new();
        fs::remove_file(machine.path("files").join(&archive)).expect("it should be deleted");

        let output = machine.release(&["assemble", "files"]);

        assert!(!output.status.success());
        assert_eq!(
            stderr_of(&output),
            format!("error: there is no {archive}\n")
        );
    }
}

#[test]
fn the_tag_has_to_be_the_version() {
    let machine = Machine::without_files();
    for (reference, tag) in [
        (format!("refs/tags/v{VERSION}"), format!("v{VERSION}\n")),
        (
            "refs/heads/release-test/one".to_owned(),
            format!("test-v{VERSION}-42\n"),
        ),
    ] {
        assert_eq!(succeeded(&machine.release(&["tag", &reference, "42"])), tag);
    }
    for (reference, says) in [
        ("refs/tags/v99.0.0", "the tag v99.0.0 is not v"),
        ("refs/heads/main", "refs/heads/main is neither a tag"),
    ] {
        let output = machine.release(&["tag", reference, "42"]);

        assert!(!output.status.success(), "{}", stdout_of(&output));
        assert!(stderr_of(&output).contains(says), "{}", stderr_of(&output));
    }
}

/// The program `gh` records how it is called. It says that there is a release only if there is a
/// file `released`.
fn repository(machine: &Machine) -> TestRepo {
    let repo = TestRepo::init(machine.path("repo"));
    for (name, from) in [("scripts/release.sh", RELEASE), ("Cargo.toml", CARGO_TOML)] {
        repo.write(name, fs::read(from).expect("the file exists"));
    }
    repo.commit("Add the first feature");
    repo.write("more", "more\n")
        .commit("Add the second feature");
    let gh = "#!/bin/sh\n\
              if [ \"$2\" = view ]; then echo \"$3\" > \"$HOME/viewed\"; test -e \"$HOME/released\"; exit; fi\n\
              printf '%s\\n' \"$@\" > \"$HOME/gh-arguments\"\n\
              cat > \"$HOME/gh-notes\"\n";
    write_executable(&machine.path("bin/gh"), gh);
    repo
}

fn release_in(machine: &Machine, repo: &TestRepo, arguments: &[&str]) -> Output {
    let mut script = machine.command("bash");
    script
        .arg(repo.path().join("scripts/release.sh"))
        .args(arguments);
    script.output().expect("the script should run")
}

#[test]
fn the_notes_are_the_subjects_of_the_commits_since_the_last_release() {
    let machine = Machine::without_files();
    let repo = repository(&machine);
    let notes = |tag: &str| succeeded(&release_in(&machine, &repo, &["notes", tag]));

    repo.git(&["tag", "v0.0.1"]);
    assert_eq!(notes("v0.0.1"), "The first release of nook.\n");

    repo.git(&["checkout", "-q", "-b", "change"]);
    repo.write("third", "3\n").commit("Add the third feature");
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["merge", "-q", "--no-ff", "-m", "Merge the change", "change"]);
    repo.write("fourth", "4\n").commit("Add the fourth feature");
    // Neither the new tag nor one that is no version is the last release.
    repo.git(&["tag", "v0.0.2"]);
    repo.git(&["tag", "vacation"]);
    assert_eq!(
        notes("v0.0.2"),
        "Changes since v0.0.1:\n\n- Add the fourth feature\n- Add the third feature\n"
    );
}

#[test]
fn a_draft_is_made_with_all_files_and_is_never_published() {
    let machine = Machine::without_files();
    let repo = repository(&machine);
    for name in ["SHA256SUMS", "nook.rb"] {
        fs::write(machine.path("files").join(name), "").expect("the file should be written");
    }
    for (tag, title, option) in [
        ("v0.1.0", "nook 0.1.0", "--verify-tag"),
        ("test-v0.1.0-42", "nook test-v0.1.0-42", "--prerelease"),
    ] {
        succeeded(&release_in(&machine, &repo, &["draft", tag, "files"]));

        let read = |name| fs::read_to_string(machine.path(name)).expect("gh should run");
        assert_eq!(read("viewed"), format!("{tag}\n"));
        assert_eq!(
            read("gh-arguments"),
            format!(
                "release\ncreate\n{tag}\n--draft\n--title\n{title}\n--notes-file\n-\n{option}\n\
                 files/SHA256SUMS\nfiles/nook.rb\n"
            )
        );
        assert_eq!(read("gh-notes"), "The first release of nook.\n");
    }
}

#[test]
fn a_release_that_is_there_stays_as_it_is() {
    let machine = Machine::without_files();
    let repo = repository(&machine);
    fs::write(machine.path("released"), "").expect("the file should be written");

    let output = release_in(&machine, &repo, &["draft", "v0.1.0", "files"]);

    assert!(!output.status.success());
    let error = stderr_of(&output);
    assert!(
        error.contains("there is a release or a draft for v0.1.0 already"),
        "{error}"
    );
    assert!(!machine.path("gh-arguments").exists());
}

#[test]
fn a_wrong_call_prints_the_usage() {
    let machine = Machine::without_files();
    for arguments in [&[][..], &["publish"], &["tag", "refs/tags/v0.1.0"]] {
        let output = machine.release(arguments);

        assert_eq!(output.status.code(), Some(64));
        assert!(stderr_of(&output).starts_with("usage: scripts/release.sh"));
    }
}

#[test]
fn a_trial_goes_the_way_of_a_new_user_with_the_nook_of_this_build() {
    // The later version is this build too, and only says another number. It goes back by itself,
    // because the program that it starts is at another place.
    let newer = Machine::without_files();
    let nook = env!("CARGO_BIN_EXE_nook");
    let program = format!(
        "#!/bin/sh\n\
         case \"$*\" in\n\
         --version) echo nook 99.0.0 ;;\n\
         'self rollback') exec mv \"$HOME/.nook/replaced-nook\" \"$HOME/.local/bin/nook\" ;;\n\
         *) exec '{nook}' \"$@\" ;;\n\
         esac\n"
    );
    for target in TARGETS {
        newer.package(target, &program);
    }
    newer.assemble_with_app("99.0.0");
    let formula = newer.path("files/nook.rb");
    let text = fs::read_to_string(&formula).expect("the formula should be read");
    let text = text.replace(&format!("version \"{VERSION}\""), "version \"99.0.0\"");
    fs::write(&formula, text).expect("the formula should be written");

    let machine = Machine::with_this_build();
    let mut trial = machine.trial();
    let text = succeeded(&trial.arg(newer.path("files")).output().expect("it runs"));

    let end = format!("The release {VERSION} works.\n");
    assert!(text.ends_with(&end), "{text}");
    assert!(text.contains("to 99.0.0."), "{text}");
    for says in [
        format!("Updated the app from {VERSION} to 99.0.0."),
        format!("The app went back from 99.0.0 to {VERSION}."),
    ] {
        assert_eq!(text.contains(&says), OS == "macos", "{says}: {text}");
    }
}

#[test]
fn a_trial_that_fails_or_is_stopped_prints_what_nook_and_the_check_said() {
    for (ends, code) in [("exit 4", 4), ("kill -TERM $PPID", 143)] {
        let machine = Machine::with_program(&format!(
            "case \"$1\" in\n\
             run) mkdir -p \"$HOME/.nook\"; echo from the check > \"$HOME/.nook/check.stdout\"; {ends} ;;\n\
             status) echo from nook ;;\n\
             self) echo nook and the app are up to date ;;\n\
             esac"
        ));

        let output = machine.try_release();

        let error = stderr_of(&output);
        assert_eq!(output.status.code(), Some(code), "{error}");
        assert!(error.contains("from the check\n"), "{error}");
        assert!(error.contains("from nook\n"), "{error}");
    }
}

#[test]
fn a_trial_never_runs_another_nook_of_the_user() {
    let machine = Machine::without_files();
    let ran = machine.path("ran");
    let other = format!("#!/bin/sh\necho \"$@\" >> '{}'\n", ran.display());
    write_executable(&machine.path("bin/nook"), &other);
    for name in ["install.sh", "nook.rb"] {
        fs::write(machine.path("files").join(name), "exit 1\n").expect("it should be written");
    }

    assert_eq!(machine.try_release().status.code(), Some(1));

    assert!(!ran.exists(), "{:?}", fs::read_to_string(&ran));
}

#[test]
fn every_command_of_the_install_page_is_there() {
    let in_text = INSTALL_PAGE
        .lines()
        .flat_map(|line| line.split('`').skip(1).step_by(2));
    let in_blocks = { INSTALL_PAGE.split("```").skip(1).step_by(2) }.flat_map(str::lines);
    let commands: Vec<Vec<&str>> = { in_blocks.chain(in_text) }
        .filter_map(|code| code.strip_prefix("nook "))
        .map(|rest| {
            let is_name = |word: &&str| word.bytes().all(|byte| byte.is_ascii_lowercase());
            rest.split_whitespace().take_while(is_name).collect()
        })
        .collect();
    let help = |command: &[&str]| {
        let mut nook = Command::new(env!("CARGO_BIN_EXE_nook"));
        succeeded(&nook.args(command).arg("--help").output().unwrap())
    };

    for command in &commands {
        help(command);
    }
    // The page says that it signs out.
    let remove = ["account", "remove"];
    assert!(commands.iter().any(|it| it == &remove), "{commands:?}");
    assert!(help(&remove).starts_with("Sign out of an account"));
}
