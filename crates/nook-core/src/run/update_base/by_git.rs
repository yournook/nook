//! Whether a file is from the update: as Git writes it, or the beginning of that, because Git was
//! stopped or the disk was full. Nothing is lost then if it goes.

use std::fs::File;
use std::io::{self, Read as _, Seek as _};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::process::{Command, Stdio};

use rustix::fs::FileType;
use rustix::process::{Pid, Signal, kill_process_group};
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::process::ChildStdout;
use tokio::runtime::Handle;
use tokio::time::{Instant, timeout_at};

use super::FILTERS;
use super::record::{Record, Touched};
use crate::repository::git::{Git, Hooks};
use crate::system::below::{Below, Found};
use crate::system::environment::Environment;
use crate::system::spawn::spawn;

pub(super) const MISSING: &str = "000000";
const SUBMODULE: &str = "160000";

pub(super) struct ByGit<'a> {
    pub(super) record: &'a Record,
    pub(super) place: &'a Below,
    pub(super) environment: &'a Environment,
    /// A filter can hang. What it has not said by then counts as no.
    pub(super) end: Instant,
}

impl ByGit<'_> {
    /// `now` is what is at the path of the `file`.
    pub(super) fn is(&self, file: &Touched, now: Option<&Found>) -> io::Result<bool> {
        // Git deletes a file before it writes the new one.
        let Some(now) = now else {
            return Ok(true);
        };
        if now.is_dir() {
            let has_new = |it: &Touched| it.path != file.path && it.path.starts_with(&*file.path);
            return Ok(file.mode == SUBMODULE || self.record.files.iter().any(has_new));
        }
        if [MISSING, SUBMODULE].contains(&file.mode.as_str()) {
            return Ok(false);
        }
        let blob = || self.git(&["cat-file", "blob", &file.blob]);
        if now.kind == FileType::Symlink {
            let target = self.place.read_link(&file.path)?;
            let target = target.as_os_str().as_bytes();
            return Self::prints(blob(), Stdio::null(), soon(), async |mut printed| {
                let mut written = Vec::new();
                printed.read_to_end(&mut written).await?;
                Ok(written == target)
            });
        }
        if now.kind != FileType::RegularFile {
            return Ok(false);
        }
        let mut content = self.place.open(&file.path)?;
        // Without the filters first: they can change it back into something else, such as if a file
        // with CRLF is in Git, and they can take long.
        if Self::prints(blob(), Stdio::null(), soon(), begins_with(&content))? {
            return Ok(true);
        }
        content.rewind()?;
        Ok(self.is_filtered(file, &content)? || {
            let filtered = self.git(&["cat-file", "--filters"]);
            let filtered = filtered.args([path_option(&file.path), file.blob.clone().into()]);
            content.rewind()?;
            Self::prints(filtered, Stdio::null(), self.end, begins_with(&content))?
        })
    }

    /// Whether the filters make the blob from the `content`. Those that fetch the content, as with
    /// Git LFS, need nobody for this.
    fn is_filtered(&self, file: &Touched, content: &File) -> io::Result<bool> {
        let hash = self.git(&["hash-object", "--stdin"]);
        let hash = hash.args([path_option(&file.path)]);
        Self::prints(
            hash,
            content.try_clone()?.into(),
            self.end,
            async |mut printed| {
                let mut hash = String::new();
                printed.read_to_string(&mut hash).await?;
                Ok(hash.trim() == file.blob)
            },
        )
    }

    fn git(&self, args: &[&str]) -> Git {
        Git::new(Hooks::Off, Some(self.environment), &self.record.place).args(args)
    }

    /// What `says` finds in the output of `git`. Nothing of it runs on after that.
    fn prints(
        git: Git,
        input: Stdio,
        end: Instant,
        says: impl AsyncFnOnce(ChildStdout) -> io::Result<bool>,
    ) -> io::Result<bool> {
        use std::os::unix::process::CommandExt as _;

        let mut command: Command = git.without_prompt();
        command
            .stdin(input)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
        let mut command = tokio::process::Command::from(command);
        Handle::current().block_on(async {
            let mut git = spawn(&mut command)?;
            let group = git.id().and_then(|id| Pid::from_raw(id.cast_signed()));
            let printed = git.stdout.take().expect("the output is a pipe");
            let said = timeout_at(end, says(printed)).await;
            // Before the end of Git is asked for, so nothing else can have its ID.
            if let Some(group) = group {
                let _ = kill_process_group(group, Signal::KILL);
            }
            git.wait().await?;
            said.unwrap_or(Ok(false))
        })
    }
}

/// Git itself needs nobody for this.
fn soon() -> Instant {
    Instant::now() + FILTERS
}

fn path_option(path: &Path) -> std::ffi::OsString {
    let mut option = std::ffi::OsString::from("--path=");
    option.push(path);
    option
}

/// Whether what comes begins with the whole `content`.
fn begins_with<P: AsyncRead + Unpin>(
    mut content: &File,
) -> impl AsyncFnOnce(P) -> io::Result<bool> {
    async move |mut printed: P| {
        let (mut ours, mut theirs) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
        loop {
            let read = content.read(&mut ours)?;
            if read == 0 {
                return Ok(true);
            }
            match printed.read_exact(&mut theirs[..read]).await {
                Ok(_) if ours[..read] == theirs[..read] => {}
                Ok(_) => return Ok(false),
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
                Err(error) => return Err(error),
            }
        }
    }
}
