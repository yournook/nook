//! The new program is made ready next to the installed one and takes its place with a rename, so
//! there is a whole nook at every moment, and a failure before leaves the old one.
//!
//! The one that was replaced last is kept in the data directory. [`rollback`] goes back to it, and
//! the [hook](crate::hook) of an agent that its daemon still runs asks through it.

pub mod notice;
mod release;

use std::fs::{self, File, Permissions};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use anyhow::{Context, bail, ensure};
use clap::Subcommand;
use nook_client::clock::{Now, TimeZone};
use nook_client::text::at;
use nook_client::{self as client, Attempt, data_dir, unexpected};
use nook_core::records::store::{ensure_readable, is_too_new, newer};
use nook_core::service::protocol::{Request, Response};
use nook_core::system::paths::{self, DATA_DIR, NookDir};
use nook_core::system::update::Version;
use tempfile::TempPath;

use self::release::Source;

#[derive(Debug, Clone, Copy, Subcommand)]
pub enum SelfCommand {
    /// Update nook to the newest release.
    ///
    /// Active tasks go on with the version that they started with, and the daemon starts
    /// again with the new one after them. The version before is kept for `nook self rollback`.
    Update,
    /// Go back to the version before the last update.
    ///
    /// This works once, and not if the newer version has changed a database in a way that the
    /// older one cannot read.
    Rollback,
    /// Ask for the newest version, for a later command to tell the user.
    #[command(hide = true)]
    Ask,
    /// Fail if this nook cannot read a database that is there.
    #[command(hide = true)]
    CheckDatabases,
}

pub fn run(command: SelfCommand) -> anyhow::Result<()> {
    let nook = data_dir::own()?;
    match command {
        SelfCommand::Update => update(&nook),
        SelfCommand::Rollback => rollback(&nook),
        SelfCommand::Ask => notice::ask(&nook),
        SelfCommand::CheckDatabases => Ok(ensure_readable(&nook)?),
    }
}

fn update(nook: &NookDir) -> anyhow::Result<()> {
    let program = replaceable_program()?;
    // Its agents need the program that is kept now, see the documentation of the module.
    if let Attempt::OtherVersion {
        active_tasks: active @ 1..,
        ..
    } = client::attempt(nook)?
    {
        bail!(
            "{active} task(s) or lead(s) are still active with the version before this one, so \
             nook cannot be updated again yet. Try again when they have ended, or end them with \
             `nook daemon stop`."
        );
    }
    let source = Source::from_environment()?;
    let (own, newest) = (Version::own(), source.newest()?);
    if newest <= own {
        println!("nook {own} is up to date. The newest release is {newest}.");
        return Ok(());
    }
    println!("Downloading nook {newest} ...");
    let download = source.download(newest)?;
    let new = stage(&download.program(), &program)?;
    let version = version_of(&new)?;
    ensure!(
        version == newest,
        "the release {newest} has the program of nook {version}"
    );
    replace(nook, &program, new)?;
    println!("Updated nook from {own} to {newest}. `nook self rollback` goes back.");
    restart_daemon(nook, newest)
}

fn rollback(nook: &NookDir) -> anyhow::Result<()> {
    let program = replaceable_program()?;
    let own = Version::own();
    let kept = nook.replaced_program();
    // After going back, the newer one is kept.
    let is_kept = kept.try_exists();
    let is_kept = is_kept.with_context(|| format!("could not look for {}", kept.display()))?;
    let earlier = if is_kept {
        Some(version_of(&kept)?).filter(|&kept| kept < own)
    } else {
        None
    };
    let earlier = earlier.context("there is no earlier version of nook to go back to")?;
    ensure!(
        earlier.knows_data_dir() || !data_dir::is_elsewhere(nook),
        "nook stays at {own}, because nook {earlier} does not know {DATA_DIR}. It would use the \
         `.nook` in your home directory, and not {}.",
        nook.root().display()
    );
    let check = output_of(&kept, &["self", "check-databases"])?;
    if !check.status.success() {
        let error = String::from_utf8_lossy(&check.stderr);
        let error = error.trim().trim_start_matches("Error: ");
        bail!(
            "nook stays at {own}, because nook {earlier} cannot read what is there now: {error}{}",
            way_back(nook, earlier, error)?
        );
    }
    let staged = stage(&kept, &program)?;
    replace(nook, &program, staged)?;
    println!("Went back from nook {own} to {earlier}.");
    restart_daemon(nook, earlier)
}

/// How a person can still go back to the version `earlier`, which refused a database with `error`.
/// Empty if that is not because of the update.
fn way_back(nook: &NookDir, earlier: Version, error: &str) -> anyhow::Result<String> {
    if !is_too_new(error) {
        return Ok(String::new());
    }
    let zone = &TimeZone::system();
    let now = Now {
        at: SystemTime::now(),
        zone,
    };
    let (mut with_copy, mut without) = (Vec::new(), Vec::new());
    for newer in newer(nook)? {
        let dir = newer.dir.display();
        match newer.copied {
            Some(time) => with_copy.push(format!("\n     {dir} (copied{})", at(time, now))),
            None => without.push(format!("\n     {dir}")),
        }
    }
    let mut steps = vec!["Run `nook daemon stop`. It ends every task that is active.".to_owned()];
    let files = "`nook.db`, and `nook.db-wal` and `nook.db-shm` if they are there";
    if !with_copy.is_empty() {
        steps.push(format!(
            "In each of these directories, move away {files}. Then rename \
             `nook-before-update.db`, the copy from before the update, to `nook.db`.{}",
            with_copy.concat()
        ));
    }
    if !without.is_empty() {
        steps.push(format!(
            "In each of these directories, move away {files}. There is no copy, because the \
             database was made after the update, or the copy was deleted. nook {earlier} then knows \
             no task of the project.{}",
            without.concat()
        ));
    }
    steps.push(
        "Run `nook self rollback` again. Run no other nook command before that, because it would \
         start the newer daemon, which changes the databases again."
            .to_owned(),
    );
    let steps = (1..).zip(steps).fold(String::new(), |all, (number, step)| {
        format!("{all}\n  {number}. {step}")
    });
    Ok(format!(
        "\n\nYou can still go back, but you lose every task and every change since the \
         update:\n{steps}"
    ))
}

/// The path of this program, unless something else than nook has to replace it.
fn replaceable_program() -> anyhow::Result<PathBuf> {
    // The variables of a task can come from the project, and an update uses some.
    ensure!(
        !is_in_task(),
        "nook cannot be updated from a task. A person has to do that."
    );
    let program = own_program()?;
    ensure!(
        !is_from_homebrew(&program),
        "nothing was changed, because Homebrew has installed this nook. Run `brew upgrade nook` \
         for the newest version."
    );
    Ok(program)
}

fn is_in_task() -> bool {
    std::env::var_os("NOOK_TASK_ID").is_some()
}

pub fn own_program() -> anyhow::Result<PathBuf> {
    std::env::current_exe()
        .and_then(fs::canonicalize)
        .context("could not find the nook executable")
}

/// Homebrew links to the program, which is in a directory `Cellar`.
fn is_from_homebrew(program: &Path) -> bool {
    program.iter().any(|part| part == "Cellar")
}

/// Copies `program` into a file next to `place`, so that a rename can put it there. The file
/// is deleted if that does not happen.
fn stage(program: &Path, place: &Path) -> anyhow::Result<TempPath> {
    let dir = place.parent().context("nook is not in a directory")?;
    let copy = || {
        let staged = tempfile::Builder::new()
            .prefix(".nook-")
            .tempfile_in(dir)?
            // Closed, because Linux runs no program that is open for writing.
            .into_temp_path();
        fs::copy(program, &staged)?;
        fs::set_permissions(&staged, Permissions::from_mode(0o755))?;
        File::open(&staged)?.sync_all()?;
        std::io::Result::Ok(staged)
    };
    copy().with_context(|| {
        format!(
            "nook was not changed, because nothing can be written to {}",
            dir.display()
        )
    })
}

fn replace(nook: &NookDir, program: &Path, new: TempPath) -> anyhow::Result<()> {
    paths::create(nook)?;
    let kept = nook.replaced_program();
    stage(program, &kept)?.persist(kept)?;
    new.persist(program)?;
    Ok(())
}

fn output_of(program: &Path, args: &[&str]) -> anyhow::Result<Output> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("could not run {}", program.display()))
}

/// The version that `program` says it is. So it also shows whether the program runs here.
fn version_of(program: &Path) -> anyhow::Result<Version> {
    let output = output_of(program, &["--version"])?;
    let said = String::from_utf8_lossy(&output.stdout);
    // A build for developers adds its commit.
    let version = said.strip_prefix("nook ").unwrap_or_default();
    let version = version.split_whitespace().next().unwrap_or_default();
    version.parse().with_context(|| {
        format!(
            "{} does not run as nook ({}): {}",
            program.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
    })
}

/// Lets the daemon start again with `version`, which is in place, and says when that is.
fn restart_daemon(nook: &NookDir, version: Version) -> anyhow::Result<()> {
    let planned = || match client::attempt(nook)? {
        // The next command starts one.
        Attempt::NotRunning | Attempt::Stopping => Ok(None),
        // It was told before, or it has stopped if no task is active.
        Attempt::OtherVersion { active_tasks, .. } => Ok(Some(active_tasks)),
        Attempt::Ready(mut connection) => match connection.request(&Request::RestartDaemon)? {
            Response::RestartPlanned { active_tasks } => Ok(Some(active_tasks)),
            other => Err(unexpected(other)),
        },
    };
    let planned = planned().context(
        "the daemon goes on with the version before. Run `nook daemon stop` when no task is active",
    )?;
    match planned {
        None => {}
        Some(0) => println!("The daemon starts again with nook {version}."),
        Some(active) => println!(
            "{active} task(s) or lead(s) are active. The daemon goes on with the version before \
             until they have ended, and then starts again with nook {version}. If you do not want to \
             wait for a lead, go to it with `nook lead`, or end its conversation with `nook lead \
             clear`. If they cannot reach the daemon now, `nook daemon stop` ends all that is \
             active."
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
