//! On the other machine, `ssh` runs `nook daemon bridge`, which joins its standard input and output
//! to the socket of that daemon. The daemon opens no port, and OpenSSH does the authentication and
//! the encryption.
//!
//! Only [`Host::sign_in`] may ask the user something. It leaves an SSH connection behind that every
//! later one goes through, also those of the next command within [`KEEP`].

use std::io::{self, BufReader, Read as _};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::process::{ChildStderr, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use std::{fmt, thread};

use anyhow::{Context, bail, ensure};
use nook_protocol::VERSION;
use nook_protocol::paths::NookDir;
use nook_protocol::protocol::{ErrorCode, PROTOCOL_VERSION, Request, Response};

use crate::{Attempt, Connection, START_TIMEOUT, exchange, handshake, has_hung_up};

/// The exit code of `nook daemon bridge` when no daemon runs.
pub const EXIT_NO_DAEMON: u8 = 4;

/// The exit code of `ssh` itself when it could not connect or has lost the connection.
const EXIT_SSH_FAILED: i32 = 255;
/// The exit code of a shell that does not find the program.
const EXIT_NOT_FOUND: i32 = 127;
/// The exit code of a nook that does not know the command.
const EXIT_USAGE: i32 = 2;

/// How long the SSH connection stays open after its last use, in seconds.
const KEEP: &str = "ControlPersist=60";

/// The most bytes of the path of a Unix socket on macOS, with the 0 at its end. Linux
/// allows a few more.
const MAX_SOCKET_PATH: usize = 104;
/// What `ssh` puts in place of `%C`, and what it appends while it creates the socket.
const HASH_AND_SUFFIX: usize = 40 + 17;

/// The most bytes that are kept of what `ssh` prints.
const MAX_REASON: u64 = 4096;

#[derive(Debug, Clone)]
pub enum Address {
    Local(NookDir),
    Ssh(Host),
}

impl From<NookDir> for Address {
    fn from(nook: NookDir) -> Self {
        Self::Local(nook)
    }
}

impl From<&NookDir> for Address {
    fn from(nook: &NookDir) -> Self {
        Self::Local(nook.clone())
    }
}

impl From<Host> for Address {
    fn from(host: Host) -> Self {
        Self::Ssh(host)
    }
}

impl From<&Address> for Address {
    fn from(address: &Address) -> Self {
        address.clone()
    }
}

/// Another machine, as the SSH settings of the user name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    name: String,
    /// The value of `ControlPath`, or `None` if each connection has to log in by itself.
    control: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    NotInstalled(Host),
    /// The nook there does not know the bridge.
    TooOld(Host),
    /// The nook here and the one there do not fit, with what to update.
    Versions(String),
    /// Something else, with what `ssh` or the nook there said.
    Other(Host, String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInstalled(host) => write!(f, "nook is not installed on {host}"),
            Self::TooOld(host) => write!(
                f,
                "the nook on {host} is too old to be used from another machine; run \
                 `nook self update` there"
            ),
            Self::Versions(what) => f.write_str(what),
            Self::Other(host, why) => write!(f, "could not reach nook on {host}: {why}"),
        }
    }
}

impl std::error::Error for Failure {}

impl Failure {
    /// Whether the failure stays until a person has done something about it. A network can come
    /// back by itself.
    #[must_use]
    pub fn stays(error: &anyhow::Error) -> bool {
        let failure = error.downcast_ref();
        failure.is_some_and(|failure| !matches!(failure, Self::Other(..)))
    }
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

/// A shell that `ssh` starts for a command does not read the files that put these directories into
/// the `PATH` of a terminal.
fn script(command: &str) -> String {
    format!(
        "sh -c 'PATH=\"$PATH:$HOME/.local/bin:/usr/local/bin:/opt/homebrew/bin:\
         /home/linuxbrew/.linuxbrew/bin\"; {command}'"
    )
}

impl Host {
    pub fn new(name: &str, nook: &NookDir) -> anyhow::Result<Self> {
        let is_name = !name.is_empty()
            && !name.starts_with('-')
            && !name.chars().any(|c| c.is_whitespace() || c.is_control());
        ensure!(is_name, "this is not the name of a machine: {name:?}");
        Ok(Self {
            name: name.to_owned(),
            control: control_path(nook),
        })
    }

    fn ssh(&self) -> Command {
        let mut ssh = Command::new("ssh");
        ssh.arg("-T");
        for option in [
            // They would run another command, or fail because an earlier connection has the
            // port already.
            "RemoteCommand=none",
            "ClearAllForwardings=yes",
            "ConnectTimeout=10",
            // A network that is gone ends the connection after 15 seconds.
            "ServerAliveInterval=5",
            "ServerAliveCountMax=3",
            KEEP,
        ] {
            ssh.args(["-o", option]);
        }
        let control = self.control.as_deref().unwrap_or("none");
        ssh.arg("-o").arg(format!("ControlPath={control}"));
        ssh
    }

    /// Logs in. `ssh` may ask for a passphrase or whether the machine is the right one.
    pub fn sign_in(&self) -> anyhow::Result<()> {
        let status = self
            .ssh()
            .args(["-o", "ControlMaster=auto", &self.name, "true"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()
            .context("could not start ssh")?;
        ensure!(
            status.code() != Some(EXIT_SSH_FAILED),
            "could not log in to {self} with ssh"
        );
        Ok(())
    }

    pub fn install(&self) -> anyhow::Result<()> {
        let install = format!(
            "curl -fsSL https://github.com/yournook/nook/releases/latest/download/install.sh \
             | NOOK_VERSION={VERSION} sh"
        );
        let status = self
            .ssh()
            // The login from before can be over if the user took long to agree.
            .args(["-o", "ControlMaster=auto", &self.name, &script(&install)])
            .stdin(Stdio::null())
            // The standard output is for what the command prints, such as JSON.
            .stdout(io::stderr())
            .status()
            .context("could not start ssh")?;
        ensure!(status.success(), "could not install nook on {self}");
        Ok(())
    }

    /// This never stops a daemon that has active tasks.
    fn start_daemon(&self) -> anyhow::Result<()> {
        let output = self
            .ssh()
            .args(["-o", "ControlMaster=no", "-o", "BatchMode=yes", &self.name])
            .arg(script("exec nook daemon start"))
            .stdin(Stdio::null())
            .output()
            .context("could not start ssh")?;
        if !output.status.success() {
            let said = self.commands_in(&String::from_utf8_lossy(&output.stderr));
            let status = output.status.to_string();
            let why = Some(said.trim()).filter(|said| !said.is_empty());
            bail!(
                "could not start the daemon on {self}: {}",
                why.unwrap_or(&status)
            );
        }
        Ok(())
    }

    /// Unlike [`crate::attempt_within`], this never makes a daemon stop: the first hello has a
    /// version that no daemon stops for, and the real one follows only if the versions are the
    /// same.
    pub(crate) fn attempt(&self, limit: Duration) -> anyhow::Result<Attempt> {
        let deadline = Instant::now() + limit;
        let (stream, ssh) = self.bridge()?;
        stream.set_read_timeout(Some(limit))?;
        let mut reader = BufReader::new(stream);
        let probe = Request::Hello { protocol: 0 };
        let (daemon_protocol, active_tasks) = match exchange(&mut reader, &probe) {
            Ok(Response::Error {
                code:
                    ErrorCode::VersionMismatch {
                        daemon_protocol,
                        active_tasks,
                        ..
                    },
                ..
            }) => (daemon_protocol, active_tasks),
            Ok(other) => bail!("the daemon on {self} answered the handshake with {other:?}"),
            Err(error) if has_hung_up(&error) => return self.why_it_ended(&ssh, deadline),
            Err(error) => {
                let what = if error.kind() == io::ErrorKind::InvalidData {
                    format!(
                        "something else than nook answered on {self}; the startup files of the \
                         shell there must print nothing without a terminal"
                    )
                } else {
                    format!("{self} does not answer over ssh")
                };
                return Err(error).context(what);
            }
        };
        if daemon_protocol != PROTOCOL_VERSION {
            return Ok(Attempt::OtherVersion {
                daemon_protocol,
                active_tasks,
            });
        }
        // Not zero, which is no timeout.
        let left = deadline.saturating_duration_since(Instant::now());
        let attempt = handshake(reader.into_inner(), left.max(Duration::from_millis(1)))?;
        Ok(match attempt {
            Attempt::Ready(connection) => Attempt::Ready(Connection {
                host: Some(self.clone()),
                ..connection
            }),
            other => other,
        })
    }

    fn why_it_ended(&self, ssh: &Receiver<Ended>, deadline: Instant) -> anyhow::Result<Attempt> {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(Ended { status, said }) = ssh.recv_timeout(left) else {
            let why = "ssh did not end in time".to_owned();
            return Err(Failure::Other(self.clone(), why).into());
        };
        let status = status.context("could not wait for ssh")?;
        Err(match status.code() {
            Some(0) => return Ok(Attempt::Stopping),
            Some(code) if code == i32::from(EXIT_NO_DAEMON) => return Ok(Attempt::NotRunning),
            Some(EXIT_NOT_FOUND) => Failure::NotInstalled(self.clone()),
            Some(EXIT_USAGE) => Failure::TooOld(self.clone()),
            _ if said.is_empty() => Failure::Other(self.clone(), format!("ssh ended, {status}")),
            _ => Failure::Other(self.clone(), said),
        }
        .into())
    }

    /// The bridge ends when the stream is closed, after it has passed on what was written before.
    /// It never asks the user anything, and Ctrl-C in their terminal does not reach it.
    fn bridge(&self) -> anyhow::Result<(UnixStream, Receiver<Ended>)> {
        let (ours, theirs) = UnixStream::pair().context("could not open a pair of sockets")?;
        let input = theirs.try_clone()?;
        // The command is dropped here, so that only `ssh` has its end of the pair.
        let mut child = self
            .ssh()
            .args(["-o", "ControlMaster=auto", "-o", "BatchMode=yes"])
            .arg(&self.name)
            .arg(script("exec nook daemon bridge"))
            .process_group(0)
            .stdin(OwnedFd::from(input))
            .stdout(OwnedFd::from(theirs))
            .stderr(Stdio::piped())
            .spawn()
            .context("could not start ssh")?;
        let said = child.stderr.take().map(read_reason);
        let (ended, end) = mpsc::channel();
        thread::spawn(move || {
            let status = child.wait();
            // The connection that others go through can keep the pipe open in some versions.
            let said = said.and_then(|said| said.recv_timeout(Duration::from_secs(1)).ok());
            // Only a failed handshake asks why.
            let _ = ended.send(Ended {
                status,
                said: said.unwrap_or_default(),
            });
        });
        Ok((ours, end))
    }

    pub(crate) fn connect(&self) -> anyhow::Result<Connection> {
        let mut has_started = false;
        loop {
            match self.attempt(START_TIMEOUT)? {
                Attempt::Ready(connection) => return Ok(connection),
                Attempt::OtherVersion {
                    daemon_protocol, ..
                } if daemon_protocol.cmp(&PROTOCOL_VERSION).is_gt() => {
                    let what = format!(
                        "the daemon on {self} belongs to a newer nook: it speaks protocol \
                         {daemon_protocol}, and the nook on this machine speaks protocol \
                         {PROTOCOL_VERSION}. Update nook on this machine: run `nook self update`."
                    );
                    return Err(Failure::Versions(what).into());
                }
                Attempt::OtherVersion {
                    daemon_protocol,
                    active_tasks,
                } if active_tasks > 0 => {
                    let what = format!(
                        "the daemon on {self} belongs to an older nook: it speaks protocol \
                         {daemon_protocol}, and the nook on this machine speaks protocol \
                         {PROTOCOL_VERSION}. It has {active_tasks} active task(s), lead(s), or terminal(s) and \
                         goes on. Update nook on {self}: run `nook self update` there. The new version \
                         takes over when they have ended, or once you run `nook daemon stop` there."
                    );
                    return Err(Failure::Versions(what).into());
                }
                Attempt::OtherVersion {
                    daemon_protocol, ..
                } if has_started => {
                    let what = format!(
                        "the nook on {self} is older: it speaks protocol {daemon_protocol}, and \
                         the nook on this machine speaks protocol {PROTOCOL_VERSION}. Update nook \
                         on {self}: run `nook self update` there."
                    );
                    return Err(Failure::Versions(what).into());
                }
                Attempt::NotRunning | Attempt::Stopping if has_started => {
                    bail!("the daemon on {self} started, but stopped again")
                }
                // The program there can be newer than a daemon that still runs.
                Attempt::OtherVersion { .. } | Attempt::NotRunning | Attempt::Stopping => {
                    self.start_daemon()?;
                    has_started = true;
                }
            }
        }
    }
}

struct Ended {
    status: io::Result<ExitStatus>,
    said: String,
}

/// Reads all that `stderr` gives, so that its writer never waits.
fn read_reason(mut stderr: ChildStderr) -> Receiver<String> {
    let (sender, said) = mpsc::channel();
    thread::spawn(move || {
        let mut kept = Vec::new();
        // What cannot be read is missing in the message.
        let _ = stderr.by_ref().take(MAX_REASON).read_to_end(&mut kept);
        let _ = io::copy(&mut stderr, &mut io::sink());
        let _ = sender.send(String::from_utf8_lossy(&kept).trim().to_owned());
    });
    said
}

/// The connections to one machine share a login through this socket. It is `None` if `ssh` cannot
/// have one there.
fn control_path(nook: &NookDir) -> Option<String> {
    let path = nook.ssh_control().into_os_string().into_string().ok()?;
    // `ssh` gives the others a meaning.
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
    let fits = path.len() + HASH_AND_SUFFIX < MAX_SOCKET_PATH;
    (fits && path.chars().all(is_plain)).then(|| path + "%C")
}

#[cfg(test)]
mod tests;
