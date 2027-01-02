//! The service of the system that starts the daemon when the person logs in: a job of launchd on
//! macOS, a unit of `systemd --user` on Linux. `docs/install.md` has what a person can expect.
//!
//! It only runs `nook daemon start`, as every command does when it needs the daemon, and is over
//! then. So there is one way in which a daemon begins, and the lock of the data directory decides
//! if something else starts one at the same time. Nothing here starts, stops, or loads anything: a
//! change counts from the next login.

use std::fs::{self, DirBuilder, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use nook_protocol::paths::{DATA_DIR, NookDir};
use nook_words::say;
use tempfile::NamedTempFile;

use crate::data_dir;
use crate::text::one_line;
use crate::update::{Program, is_in_task};

const LABEL: &str = "dev.yournook.nook.daemon";
const UNIT: &str = "nook.service";
/// What systemd starts at the login.
const WANTED_BY: &str = "default.target";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Off,
    On,
    /// It starts a program elsewhere, or for another data directory, or in another way.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Manager {
    Launchd,
    Systemd {
        /// The directory in which a person keeps settings.
        config: PathBuf,
        /// The program that turns a unit on.
        systemctl: PathBuf,
    },
}

/// What starts one `nook`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtLogin {
    manager: Manager,
    program: PathBuf,
    home: PathBuf,
    nook: NookDir,
    /// The program is a build, whose place can be empty at the next login.
    is_for_developers: bool,
}

impl AtLogin {
    /// For the program that runs.
    pub fn own(nook: &NookDir) -> Result<Self, String> {
        let program = Program::own().map_err(|error| one_line(&format!("{error:#}")))?;
        let home = std::env::home_dir()
            .ok_or_else(|| say!("The home directory is not known").to_owned())?;
        Ok(Self {
            is_for_developers: !program.can_be_replaced,
            ..Self::of(&program.path, &home, nook)
        })
    }

    /// For the `program` that is installed for the person with this `home`.
    #[must_use]
    pub fn of(program: &Path, home: &Path, nook: &NookDir) -> Self {
        let manager = if cfg!(target_os = "macos") {
            Manager::Launchd
        } else {
            let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
            let config = config.filter(|dir| dir.is_absolute());
            Manager::Systemd {
                config: config.unwrap_or_else(|| home.join(".config")),
                systemctl: "systemctl".into(),
            }
        };
        Self {
            manager,
            program: program.to_owned(),
            home: home.to_owned(),
            nook: nook.clone(),
            is_for_developers: false,
        }
    }

    /// Where the system looks for it.
    #[must_use]
    pub fn file(&self) -> PathBuf {
        match &self.manager {
            Manager::Launchd => {
                let agents = self.home.join("Library/LaunchAgents");
                agents.join(format!("{LABEL}.plist"))
            }
            Manager::Systemd { config, .. } => config.join("systemd/user").join(UNIT),
        }
    }

    /// An error says what is wrong, in a sentence without its end.
    pub fn look(&self) -> Result<State, String> {
        let file = self.file();
        let found = match fs::read(&file) {
            Ok(found) => found,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(State::Off),
            Err(error) => {
                let file = file.display();
                return Err(say!("{file} cannot be read: {error}", file, error));
            }
        };
        Ok(if !self.is_turned_on(&file) {
            State::Off
        } else if self.text().is_ok_and(|text| text.as_bytes() == found) {
            State::On
        } else {
            State::Other
        })
    }

    /// launchd takes every file that is there.
    fn is_turned_on(&self, file: &Path) -> bool {
        match self.manager {
            Manager::Launchd => true,
            Manager::Systemd { .. } => {
                let wants = file.with_file_name(format!("{WANTED_BY}.wants"));
                wants.join(UNIT).is_symlink()
            }
        }
    }

    /// On replaces what another nook has put there. Returns what is there now, and an error says
    /// what to do, as in [`Self::look`].
    pub fn turn(&self, on: bool) -> Result<State, String> {
        self.may_change()?;
        let file = self.file();
        let failed = |error: io::Error| {
            let file = file.display();
            say!("{file} cannot be written: {error}", file, error)
        };
        if on {
            write(&file, &self.text()?).map_err(failed)?;
            self.tell_systemd("enable")?;
        } else if file.try_exists().map_err(failed)? {
            self.tell_systemd("disable")?;
            fs::remove_file(&file).map_err(failed)?;
        }
        self.look()
    }

    fn may_change(&self) -> Result<(), String> {
        if is_in_task() {
            return Err(say!("A task cannot change this. A person has to do that").to_owned());
        }
        if self.is_for_developers {
            return Err(say!(
                "This is a build for developers, which does not start with your login. Use the \
                 nook that you have installed"
            )
            .to_owned());
        }
        Ok(())
    }

    fn tell_systemd(&self, what: &str) -> Result<(), String> {
        let Manager::Systemd { systemctl, .. } = &self.manager else {
            return Ok(());
        };
        let done = Command::new(systemctl)
            .args(["--user", what, UNIT])
            .stdin(Stdio::null())
            .output();
        let why = match done {
            Ok(done) if done.status.success() => return Ok(()),
            Ok(done) => String::from_utf8_lossy(&done.stderr).trim().to_owned(),
            Err(error) => error.to_string(),
        };
        Err(say!(
            "nook needs systemd for this, and `systemctl --user {what}` failed: {why}",
            what,
            why = one_line(&why)
        ))
    }

    /// What the system reads.
    fn text(&self) -> Result<String, String> {
        let program = plain(&self.program)?;
        let is_elsewhere = data_dir::is_not_in(&self.home, &self.nook);
        let dir = { is_elsewhere.then(|| plain(self.nook.root())) }.transpose()?;
        Ok(match self.manager {
            Manager::Launchd => plist(program, dir),
            Manager::Systemd { .. } => unit(program, dir),
        })
    }
}

/// A path that means itself in both formats.
fn plain(path: &Path) -> Result<&str, String> {
    let means_more = |char: char| char.is_control() || r#"<>&"\$%"#.contains(char);
    path.to_str()
        .filter(|path| !path.contains(means_more))
        .ok_or_else(|| {
            let path = one_line(&path.display().to_string());
            say!(
                "The path {path} has a character that a service cannot have",
                path
            )
        })
}

/// Without `ProcessType`, macOS would slow down the daemon and all that it starts.
fn plist(program: &str, dir: Option<&str>) -> String {
    let variables = dir.map_or_else(String::new, |dir| {
        format!(
            "\t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>{DATA_DIR}</key>\n\
             \t\t<string>{dir}</string>\n\t</dict>\n"
        )
    });
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{program}</string>
		<string>daemon</string>
		<string>start</string>
	</array>
{variables}	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#
    )
}

/// systemd ends what a unit has started when that is over, so this one remains.
fn unit(program: &str, dir: Option<&str>) -> String {
    let variables = dir.map_or_else(String::new, |dir| {
        format!("Environment=\"{DATA_DIR}={dir}\"\n")
    });
    format!(
        "[Unit]\n\
         Description=The nook daemon\n\
         \n\
         [Service]\n\
         Type=oneshot\n\
         RemainAfterExit=yes\n\
         {variables}\
         ExecStart=\"{program}\" daemon start\n\
         ExecStop=\"{program}\" daemon stop\n\
         TimeoutStopSec=90\n\
         \n\
         [Install]\n\
         WantedBy={WANTED_BY}\n"
    )
}

/// The system finds the file from before or the new one, and never a part of it.
fn write(file: &Path, text: &str) -> io::Result<()> {
    let dir = file.parent().unwrap_or(Path::new("/"));
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let mut new = NamedTempFile::new_in(dir)?;
    new.write_all(text.as_bytes())?;
    new.as_file()
        .set_permissions(Permissions::from_mode(0o644))?;
    new.as_file().sync_all()?;
    new.persist(file)?;
    Ok(())
}

#[cfg(test)]
mod tests;
