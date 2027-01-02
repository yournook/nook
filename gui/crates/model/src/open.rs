//! The ways to a daemon.

use std::io::{self, Read as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use nook_client::at_login::AtLogin;
use nook_protocol::paths::NookDir;
use nook_words::say;

/// A new connection to the same daemon each time, before any handshake. It may block for some
/// seconds.
pub trait Open: Send + Sync {
    fn open(&self) -> Result<UnixStream, NoWay>;

    /// For a conversation, in which the person has to know whether something has arrived. A way that
    /// carries the bytes over a network itself gives what knows that.
    fn open_carried(&self) -> Result<(UnixStream, Option<Arc<dyn Carrier>>), NoWay> {
        self.open().map(|stream| (stream, None))
    }

    /// Before the first connection, and when a person asks to connect again, if [`Open::open`] said
    /// [`NoWay::NotRunning`]. A daemon that somebody stopped is not started by itself.
    fn start(&self) -> Result<(), NoWay> {
        Err(NoWay::NotRunning)
    }
}

/// Of one connection.
pub trait Carrier: Send + Sync {
    /// Whether the machine has everything that was written to the stream so far.
    fn has_all(&self) -> bool;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoWay {
    /// The machine answers, but no daemon runs there.
    NotRunning,
    /// The next try can succeed. In a sentence for a person, without its end.
    Failed(String),
    /// No try will succeed before a person does something, such as pairing again.
    Refused(String),
}

fn not_installed() -> String {
    say!("nook is not installed; install it, and try again").to_owned()
}

/// The daemon of the person on this computer.
#[derive(Debug, Clone)]
pub struct LocalDaemon {
    home: PathBuf,
    nook: NookDir,
    programs: Vec<PathBuf>,
}

impl LocalDaemon {
    /// `home` is the home directory in which `.nook` is.
    #[must_use]
    pub fn new(home: &Path) -> Self {
        let programs = [home.join(".local/bin/nook"), "/usr/local/bin/nook".into()];
        Self {
            home: home.to_owned(),
            nook: NookDir::new(home.join(".nook")),
            programs: programs.into(),
        }
    }

    /// Starts this program and no other if no daemon runs.
    #[must_use]
    pub fn with_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.programs = vec![program.into()];
        self
    }

    /// The `nook` that is installed on this computer.
    #[must_use]
    pub fn program(&self) -> Option<&Path> {
        let mut programs = self.programs.iter();
        programs.find(|it| it.is_file()).map(PathBuf::as_path)
    }

    /// The service that starts the installed `nook` when the person logs in. An error says why there
    /// is none, in a sentence without its end.
    pub fn at_login(&self) -> Result<AtLogin, String> {
        // As the program itself says where it is.
        let program = self.program().and_then(|it| it.canonicalize().ok());
        let program = program.ok_or_else(not_installed)?;
        Ok(AtLogin::of(&program, &self.home, &self.nook))
    }

    #[must_use]
    pub fn nook(&self) -> &NookDir {
        &self.nook
    }
}

impl Open for LocalDaemon {
    fn open(&self) -> Result<UnixStream, NoWay> {
        UnixStream::connect(self.nook.socket()).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => NoWay::NotRunning,
            _ => NoWay::Failed(say!("could not connect to the nook daemon: {error}", error)),
        })
    }

    fn start(&self) -> Result<(), NoWay> {
        let Some(program) = self.program() else {
            return Err(NoWay::Failed(not_installed()));
        };
        let failed =
            |why: String| NoWay::Failed(say!("could not start the nook daemon: {why}", why));
        let mut child = Command::new(program)
            .args(["daemon", "start"])
            .env("HOME", &self.home)
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| failed(error.to_string()))?;
        let mut said = String::new();
        if let Some(stderr) = &mut child.stderr {
            // What cannot be read is left out of the message.
            let _ = stderr.read_to_string(&mut said);
        }
        match child.wait() {
            Ok(status) if status.success() => Ok(()),
            Ok(_) => Err(failed(said.trim().to_owned())),
            Err(error) => Err(failed(error.to_string())),
        }
    }
}
