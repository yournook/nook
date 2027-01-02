//! The app for the Mac. Like the program, a new one is made ready beside the installed one, and one
//! step swaps them, so there is a whole app at every moment.

use std::fs::{self, File, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail, ensure};
use nook_client::update::{Version, output_of, version_of};
use nook_core::system::paths::NookDir;
use rustix::fs::{Access, CWD, RenameFlags, access, renameat_with};
use tempfile::TempDir;

const ID: &str = "dev.yournook.nook";
/// `gui/apps/desktop/bundle.sh` gives it to an app to try something.
const ID_OF_TRIAL: &str = "dev.yournook.nook.trial";
/// The same script writes it into an app of a release. Nobody may start an app to ask it, because
/// one that does not know the question opens its window.
const MARK: &str = "NookRelease";

/// A `nook.app` of a release.
#[derive(Debug)]
pub struct App {
    path: PathBuf,
    pub version: Version,
}

/// Everything that can fail has been done, except for the swap itself.
#[derive(Debug)]
pub struct Ready<'a> {
    app: &'a App,
    new: TempDir,
    /// A copy, beside its later place.
    before: TempDir,
}

impl App {
    pub fn at(path: &Path) -> anyhow::Result<Self> {
        let path = fs::canonicalize(path)
            .with_context(|| format!("could not find the app {}", path.display()))?;
        let shown = path.display();
        // Without the file, or with one of another kind, it is no app of nook either.
        let about = fs::read_to_string(path.join("Contents/Info.plist")).unwrap_or_default();
        match value_of("CFBundleIdentifier", &about) {
            Some(ID) => {}
            Some(ID_OF_TRIAL) => bail!("{shown} is an app to try something, which is not updated"),
            _ => bail!("{shown} is not the app of nook"),
        }
        ensure!(
            value_of(MARK, &about).is_some(),
            "{shown} is a build for developers, which is not replaced. Build it again from newer \
             code, or install the app of a release from https://github.com/yournook/nook/releases."
        );
        let version = value_of("CFBundleShortVersionString", &about).unwrap_or_default();
        let version = version
            .parse()
            .with_context(|| format!("{shown} does not say its version"))?;
        Ok(Self { path, version })
    }

    pub fn copy(&self, to: &Path) -> anyhow::Result<()> {
        copy(&self.path, to)
    }

    fn program(&self) -> PathBuf {
        self.path.join("Contents/MacOS/nook")
    }

    /// Makes an app of this `version` ready to take the place of this one. `fill` puts what is in a
    /// `nook.app` into a directory.
    pub fn make_ready(
        &self,
        nook: &NookDir,
        version: Version,
        fill: impl FnOnce(&Path) -> anyhow::Result<()>,
    ) -> anyhow::Result<Ready<'_>> {
        let new = self.make_room()?;
        fill(new.path())?;
        let filled = Self::at(new.path())?;
        // It also shows whether it runs here.
        for says in [filled.version, version_of(&filled.program())?] {
            ensure!(
                says == version,
                "the app of nook {version} says that it is {says}"
            );
        }
        sync(new.path())?;
        let before = tempfile::Builder::new()
            .prefix("replaced-app-")
            .tempdir_in(nook.root())?;
        copy(&self.path, before.path())?;
        Ok(Ready {
            app: self,
            new,
            before,
        })
    }

    /// A directory beside the app, because a rename goes only within a volume.
    fn make_room(&self) -> anyhow::Result<TempDir> {
        let dir = self
            .path
            .parent()
            .context("the app is not in a directory")?;
        let make = || {
            access(&self.path, Access::WRITE_OK)?;
            tempfile::Builder::new()
                .prefix(".nook-")
                .permissions(Permissions::from_mode(0o755))
                .tempdir_in(dir)
        };
        make().with_context(|| {
            format!(
                "nothing was changed, because you cannot write to {} and to {}. Move the app to a \
                 directory of your own, such as `Applications` in your home directory",
                dir.display(),
                self.path.display()
            )
        })
    }
}

impl Ready<'_> {
    /// Returns the version before.
    pub fn put_in_place(self, nook: &NookDir) -> anyhow::Result<Version> {
        let kept = nook.replaced_app();
        let swap = || {
            remove(&kept)?;
            fs::rename(self.before.path(), &kept)?;
            // The one before is in the other directory then, and goes with it.
            renameat_with(
                CWD,
                self.new.path(),
                CWD,
                &self.app.path,
                RenameFlags::EXCHANGE,
            )?;
            io::Result::Ok(())
        };
        swap().with_context(|| format!("could not replace {}", self.app.path.display()))?;
        Ok(self.app.version)
    }
}

/// The one from before the last update, if there is any.
pub fn kept(nook: &NookDir) -> anyhow::Result<Option<App>> {
    let kept = nook.replaced_app();
    let is_kept = kept.try_exists();
    let is_kept = is_kept.with_context(|| format!("could not look for {}", kept.display()))?;
    is_kept.then(|| App::at(&kept)).transpose()
}

/// Copies what is in the app at `from` into the directory `to`.
fn copy(from: &Path, to: &Path) -> anyhow::Result<()> {
    let [from, to] = [from.join("."), to.to_owned()].map(|path| path.display().to_string());
    let copied = output_of(Path::new("cp"), &["-Rp", &from, &to])?;
    ensure!(
        copied.status.success(),
        "could not copy the app: {}",
        String::from_utf8_lossy(&copied.stderr).trim()
    );
    Ok(())
}

fn remove(directory: &Path) -> io::Result<()> {
    match fs::remove_dir_all(directory) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// So that a whole app is there also if the computer stops right after the swap.
fn sync(directory: &Path) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            sync(&path)?;
        } else {
            File::open(path)?.sync_all()?;
        }
    }
    Ok(())
}

/// The script of the app writes each key and its text one after the other.
fn value_of<'a>(key: &str, about: &'a str) -> Option<&'a str> {
    let (_, after) = about.split_once(&format!("<key>{key}</key>"))?;
    let (text, _) = after
        .trim_start()
        .strip_prefix("<string>")?
        .split_once("</string>")?;
    Some(text)
}
