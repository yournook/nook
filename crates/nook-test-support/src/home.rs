use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use tempfile::{NamedTempFile, TempDir};

use crate::git::isolate_git;

/// How the names of the homes begin.
const PREFIX: &str = "nk";

/// The directory that the homes are in.
fn parent() -> PathBuf {
    std::env::var_os("NOOK_TEST_TMP").map_or_else(|| "/tmp".into(), PathBuf::from)
}

/// Whether `text` has the path of a [`TempHome`] of any test in it.
pub(crate) fn names_a_home(text: &[u8]) -> bool {
    let home = parent().join(PREFIX).into_os_string();
    let home = home.as_encoded_bytes();
    text.windows(home.len()).any(|part| part == home)
}

/// A temporary home directory with a path short enough for a Unix socket.
///
/// Socket paths are limited to about 104 bytes on macOS, and the default
/// temporary directory there is much longer. The directory is removed when the
/// value is dropped. Tests also use it as their scratch space.
#[derive(Debug)]
pub struct TempHome {
    _dir: TempDir,
    path: PathBuf,
}

impl TempHome {
    /// Creates a directory under `/tmp`, or under the directory that the variable
    /// `NOOK_TEST_TMP` names. `scripts/mutants.sh` sets it, to find and delete what
    /// the tests that it killed have left.
    ///
    /// # Panics
    ///
    /// Panics if the directory cannot be created.
    #[must_use]
    pub fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix(PREFIX)
            .tempdir_in(parent())
            .expect("temporary home should be created");
        let path = dir
            .path()
            .canonicalize()
            .expect("temporary home should resolve");
        Self { _dir: dir, path }
    }

    /// The home directory, with symbolic links resolved (`/tmp` is a link to
    /// `/private/tmp` on macOS).
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The nook data directory inside the home, `<home>/.nook`. It is not
    /// created.
    #[must_use]
    pub fn nook_dir(&self) -> PathBuf {
        self.path.join(".nook")
    }

    /// Registers the repository at `repo` under the internal name `name`, so
    /// that a test knows the directories of the project under `.nook`.
    ///
    /// It adds an entry to `<home>/.nook/projects.toml` in the format that
    /// nook wrote before projects had a display name: a key and a `git_dir`.
    /// The file is replaced in one rename, as nook does it, so a daemon may run.
    /// The project shows its key as its display name. Create `repo` first, and
    /// call this once per project, without running `nook init` for the same
    /// repository.
    ///
    /// # Panics
    ///
    /// Panics if the repository has no `.git` directory, or if the registry
    /// cannot be written.
    pub fn register_project(&self, name: &str, repo: &Path) {
        let git_dir = repo
            .join(".git")
            .canonicalize()
            .expect("the repository should have a .git directory");
        fs::create_dir_all(self.nook_dir()).expect("the data directory should be created");
        let path = self.nook_dir().join("projects.toml");
        let mut registry = match fs::read_to_string(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            text => text.expect("the registry should be read"),
        };
        write!(
            registry,
            "[projects.{name}]\ngit_dir = {:?}\n\n",
            git_dir.to_str().expect("the path should be UTF-8")
        )
        .expect("writing to a string does not fail");
        // A daemon that starts meanwhile exits if it reads half an entry.
        let new = NamedTempFile::new_in(&self.path).expect("a file should be created");
        fs::write(new.path(), registry).expect("the registry should be written");
        new.persist(&path).expect("the registry should be replaced");
    }

    /// Builds a command to run with this home as its whole environment:
    /// `HOME` and `XDG_CONFIG_HOME` point inside the home, `NOOK_LOG` and
    /// every variable that names a login of an agent are removed, and Git is
    /// isolated as by [`isolate_git`]. A
    /// daemon that the command starts stops when this process is gone, also when
    /// it was killed (`NOOK_STOP_WITH_PID`). Nook asks nobody for a newer version
    /// (`NOOK_NO_UPDATE_CHECK`), and does not measure how full this machine is
    /// ([`TempHome::set_room`]).
    #[must_use]
    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        isolate_git(&mut command)
            .env("HOME", &self.path)
            .env("XDG_CONFIG_HOME", self.path.join(".config"))
            .env("NOOK_STOP_WITH_PID", std::process::id().to_string())
            .env("NOOK_NO_UPDATE_CHECK", "1")
            .env("NOOK_ROOM_FILE", self.room_file())
            .env_remove("CODEX_HOME")
            .env_remove("NOOK_LOG");
        // The login of whoever runs the tests decides nothing.
        let logins = nook_agent::Kind::all().filter_map(|kind| kind.login());
        for variable in logins.flat_map(nook_agent::Login::variables) {
            command.env_remove(variable);
        }
        command
    }

    fn room_file(&self) -> PathBuf {
        self.path.join("room")
    }

    /// Says to a daemon of [`TempHome::command`] how many bytes the disk has free and whether
    /// memory is short (`NOOK_ROOM_FILE`). Until then, there is room.
    ///
    /// # Panics
    ///
    /// Panics if it cannot be written.
    pub fn set_room(&self, free: u64, is_memory_short: bool) {
        let memory = if is_memory_short { "short" } else { "enough" };
        // A daemon never reads half of it.
        let new = NamedTempFile::new_in(&self.path).expect("a file should be created");
        fs::write(new.path(), format!("{free} {memory}")).expect("the room should be written");
        { new.persist(self.room_file()) }.expect("the room should be replaced");
    }

    /// The file with what the daemon of [`TempHome::start_daemon`] printed to its standard
    /// error.
    fn daemon_stderr(&self) -> PathBuf {
        self.path.join("daemon.stderr")
    }

    /// Starts `<nook> daemon run` on this home, without waiting until it is ready. Whoever
    /// waits for something of it calls [`TempHome::assert_daemon_runs`] meanwhile.
    ///
    /// # Panics
    ///
    /// Panics if it cannot be started.
    pub fn start_daemon(&self, nook: impl AsRef<OsStr>) -> Child {
        let stderr = File::create(self.daemon_stderr()).expect("the file should be created");
        self.command(nook)
            .args(["daemon", "run"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()
            .expect("nook should start")
    }

    /// Fails if `daemon`, the last one that [`TempHome::start_daemon`] started, has exited,
    /// and says what it printed to its standard error.
    ///
    /// # Panics
    ///
    /// Panics if it has exited.
    #[track_caller]
    pub fn assert_daemon_runs(&self, daemon: &mut Child) {
        let status = daemon.try_wait().expect("the daemon should be waited for");
        if let Some(status) = status {
            let stderr = fs::read(self.daemon_stderr()).expect("the file should be read");
            let stderr = String::from_utf8_lossy(&stderr);
            panic!("the daemon exited early with {status}, and its stderr is:\n{stderr}");
        }
    }
}

impl Default for TempHome {
    fn default() -> Self {
        Self::new()
    }
}
