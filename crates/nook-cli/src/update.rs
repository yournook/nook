//! The new program is made ready next to the installed one and takes its place with a rename, so
//! there is a whole nook at every moment, and a failure before leaves the old one.
//!
//! The one that was replaced last is kept in the data directory. [`rollback`] goes back to it, and
//! the [hook](crate::hook) of an agent that its daemon still runs asks through it.

pub mod notice;
mod release;

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, bail, ensure};
use clap::{Args, Subcommand};
use nook_client::clock::{Now, TimeZone};
use nook_client::ssh::Host;
use nook_client::text::at;
use nook_client::update::{
    Program, Step, Version, ensure_fits, is_in_task, keep_newest, keep_waiting, output_of,
    version_of,
};
use nook_client::{self as client, Address, Attempt, LockHolder, data_dir, unexpected};
use nook_core::records::store::{ensure_readable, is_too_new, newer};
use nook_core::service::protocol::{Request, Response};
use nook_core::system::paths::{self, DATA_DIR, NookDir};
use tempfile::TempPath;

use self::release::Source;

#[derive(Debug, Clone, Subcommand)]
pub enum SelfCommand {
    /// Update nook to the newest release.
    ///
    /// Active tasks go on with the version that they started with, and the daemon starts
    /// again with the new one after them. The version before is kept for `nook self rollback`.
    Update(UpdateArgs),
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
    /// Fail if the screen of this nook cannot work with the daemon that runs.
    #[command(hide = true)]
    CanOpen {
        /// The machine of the daemon, if it is another one.
        #[arg(long)]
        on: Option<String>,
    },
}

#[derive(Debug, Clone, Args)]
pub struct UpdateArgs {
    /// Say each step as a line of JSON, for a screen.
    #[arg(long, hide = true)]
    steps: bool,
}

pub fn run(command: SelfCommand) -> anyhow::Result<()> {
    let nook = data_dir::own()?;
    match command {
        SelfCommand::Update(args) if args.steps => update_in_steps(&nook),
        SelfCommand::Update(_) => update_in_words(&nook),
        SelfCommand::Rollback => rollback(&nook),
        SelfCommand::Ask => notice::ask(&nook),
        SelfCommand::CheckDatabases => Ok(ensure_readable(&nook)?),
        SelfCommand::CanOpen { on } => ensure_fits(&match on {
            Some(name) => Address::Ssh(Host::new(&name, &nook)?),
            None => nook.into(),
        }),
    }
}

fn update_in_words(nook: &NookDir) -> anyhow::Result<()> {
    let done = update(nook, &|step| {
        if let Step::Downloading { version } = step {
            println!("Downloading nook {version} ...");
        }
    })?;
    match done {
        Done::UpToDate { version, newest } => {
            println!("nook {version} is up to date. The newest release is {newest}.");
            Ok(())
        }
        Done::Updated {
            before,
            version,
            daemon,
        } => {
            println!("Updated nook from {before} to {version}. `nook self rollback` goes back.");
            say_when_the_daemon_changes(daemon?, version);
            Ok(())
        }
    }
}

/// The screen that reads it may end meanwhile, and the update goes on.
fn update_in_steps(nook: &NookDir) -> anyhow::Result<()> {
    let tell = |step| {
        if let Ok(line) = serde_json::to_string(&step) {
            let _ = writeln!(std::io::stdout(), "{line}");
        }
    };
    let done = update(nook, &tell);
    tell(match &done {
        Ok(Done::UpToDate { version, newest }) => Step::UpToDate {
            version: *version,
            newest: *newest,
        },
        Ok(Done::Updated {
            version, daemon, ..
        }) => Step::Updated {
            version: *version,
            active_tasks: daemon.as_ref().ok().copied().flatten().unwrap_or_default(),
            problem: daemon.as_ref().err().map(|error| format!("{error:#}")),
        },
        Err(error) => Step::Failed {
            why: format!("{error:#}"),
        },
    });
    done.map(drop)
}

enum Done {
    UpToDate {
        version: Version,
        newest: Version,
    },
    Updated {
        before: Version,
        version: Version,
        /// What [`restart_daemon`] has returned.
        daemon: anyhow::Result<Option<u32>>,
    },
}

fn update(nook: &NookDir, tell: &dyn Fn(Step)) -> anyhow::Result<Done> {
    let program = replaceable_program()?;
    let source = Source::from_environment()?;
    let _lock = lock(nook)?;
    // Another update may have been faster, and this process is still the program before.
    let (before, newest) = (version_of(&program)?, source.newest()?);
    // So no screen offers one that was withdrawn. Without it, the update is the same.
    let _ = keep_newest(nook, newest);
    if newest <= before {
        return Ok(Done::UpToDate {
            version: before,
            newest,
        });
    }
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
    tell(Step::Downloading { version: newest });
    let download = source.download(newest)?;
    tell(Step::Checking);
    let download = download.checked()?;
    let new = stage(&download.program(), &program)?;
    let version = version_of(&new)?;
    ensure!(
        version == newest,
        "the release {newest} has the program of nook {version}"
    );
    tell(Step::Replacing);
    replace(nook, &program, new)?;
    Ok(Done::Updated {
        before,
        version,
        daemon: restart_daemon(nook, version),
    })
}

/// With two updates at once, the second would keep the new program in the place of the one before.
/// The lock is free again when the file is closed.
fn lock(nook: &NookDir) -> anyhow::Result<File> {
    let path = nook.update_lock();
    let lock = || {
        paths::create(nook)?;
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        let file = options.mode(0o600).open(&path)?;
        file.lock()?;
        std::io::Result::Ok(file)
    };
    lock().with_context(|| format!("could not lock {}", path.display()))
}

fn rollback(nook: &NookDir) -> anyhow::Result<()> {
    let program = replaceable_program()?;
    let _lock = lock(nook)?;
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
    say_when_the_daemon_changes(restart_daemon(nook, earlier)?, earlier);
    Ok(())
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

/// The path of this program, unless nook must not replace it.
fn replaceable_program() -> anyhow::Result<PathBuf> {
    // The variables of a task can come from the project, and an update uses some.
    ensure!(
        !is_in_task(),
        "nook cannot be updated from a task. A person has to do that."
    );
    let program = Program::own()?;
    ensure!(
        program.can_be_replaced,
        "nothing was changed, because this is a build for developers, which does not replace \
         itself. Build it again from newer code, or install a release from \
         https://github.com/yournook/nook/releases."
    );
    Ok(program.path)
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
            "nook was not changed, because nothing can be written to {}. Install the new version \
             in the way in which you installed this one, or install nook in a directory of your \
             own",
            dir.display()
        )
    })
}

fn replace(nook: &NookDir, program: &Path, new: TempPath) -> anyhow::Result<()> {
    let kept = nook.replaced_program();
    stage(program, &kept)?.persist(kept)?;
    new.persist(program)?;
    Ok(())
}

/// Lets the daemon start again with `version`, which is in place. Returns how many tasks and leads
/// it waits for, or `None` if none runs.
fn restart_daemon(nook: &NookDir, version: Version) -> anyhow::Result<Option<u32>> {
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
    if planned.is_some_and(|active| active > 0)
        && let Ok(LockHolder::Daemon(Some(daemon))) = LockHolder::find(nook)
    {
        // Without it, only the line on the screens is missing.
        let _ = keep_waiting(nook, daemon.as_raw_nonzero().get(), version);
    }
    Ok(planned)
}

fn say_when_the_daemon_changes(planned: Option<u32>, version: Version) {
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
}
