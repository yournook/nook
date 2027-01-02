//! The new program is made ready next to the installed one and takes its place with a rename, so
//! there is a whole nook at every moment, and a failure before leaves the old one.
//!
//! The one that was replaced last is kept in the data directory. [`rollback`] goes back to it, and
//! the [hook](crate::hook) of an agent that its daemon still runs asks through it.

mod app;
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
    Program, Step, Target, Version, ensure_fits, is_in_task, keep_newest, keep_waiting, output_of,
    version_of,
};
use nook_client::{self as client, Address, Attempt, LockHolder, data_dir, unexpected};
use nook_core::records::store::{ensure_readable, is_too_new, newer};
use nook_core::service::protocol::{Request, Response};
use nook_core::system::paths::{self, DATA_DIR, NookDir};
use nook_protocol::open_terminal::BusyTerminal;
use tempfile::TempPath;

use self::app::App;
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
    Rollback {
        /// Also go back with the app at this path.
        #[arg(long, value_name = "PATH")]
        app: Option<PathBuf>,
    },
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
    /// Also update the app for the Mac at this path, such as `/Applications/nook.app`.
    #[arg(long, value_name = "PATH")]
    app: Option<PathBuf>,
    /// Say each step as a line of JSON, for a screen.
    #[arg(long, hide = true)]
    steps: bool,
}

pub fn run(command: SelfCommand) -> anyhow::Result<()> {
    let nook = data_dir::own()?;
    match command {
        SelfCommand::Update(args) if args.steps => update_in_steps(&nook, args.app.as_deref()),
        SelfCommand::Update(args) => update_in_words(&nook, args.app.as_deref()),
        SelfCommand::Rollback { app } => rollback(&nook, app.as_deref()),
        SelfCommand::Ask => notice::ask(&nook),
        SelfCommand::CheckDatabases => Ok(ensure_readable(&nook)?),
        SelfCommand::CanOpen { on } => ensure_fits(&match on {
            Some(name) => Address::Ssh(Host::new(&name, &nook)?),
            None => nook.into(),
        }),
    }
}

fn update_in_words(nook: &NookDir, app: Option<&Path>) -> anyhow::Result<()> {
    let done = update(nook, app, &|step| {
        if let Step::Downloading { version, of } = step {
            println!("Downloading {} {version} ...", name_of(of));
        }
    })?;
    match done {
        Done::UpToDate {
            version,
            app,
            newest,
        } => {
            let (and_app, are) = match app {
                Some(_) => (" and the app", "are"),
                None => ("", "is"),
            };
            println!("nook {version}{and_app} {are} up to date. The newest release is {newest}.");
            Ok(())
        }
        Done::Updated {
            version,
            program,
            app,
        } => {
            if let Some(before) = &program {
                println!(
                    "Updated nook from {} to {version}. `nook self rollback` goes back.",
                    before.version
                );
            }
            if let Some(Ok(before)) = &app {
                println!(
                    "Updated the app from {before} to {version}. `nook self rollback --app PATH` \
                     goes back with both."
                );
            }
            if let Some(before) = program {
                say_when_the_daemon_changes(before.daemon?, version);
            }
            app.transpose().context("the app was not changed")?;
            Ok(())
        }
    }
}

fn name_of(target: Target) -> &'static str {
    match target {
        Target::Nook => "nook",
        Target::App => "the app of nook",
    }
}

/// The screen that reads it may end meanwhile, and the update goes on.
fn update_in_steps(nook: &NookDir, app: Option<&Path>) -> anyhow::Result<()> {
    let tell = |step| {
        if let Ok(line) = serde_json::to_string(&step) {
            let _ = writeln!(std::io::stdout(), "{line}");
        }
    };
    let done = update(nook, app, &tell).and_then(Done::step);
    tell(match &done {
        Ok(step) => step.clone(),
        Err(error) => Step::Failed {
            why: format!("{error:#}"),
        },
    });
    done.map(drop)
}

enum Done {
    UpToDate {
        version: Version,
        app: Option<Version>,
        newest: Version,
    },
    Updated {
        version: Version,
        /// If it was replaced.
        program: Option<Before>,
        /// The version of the app before, if that was to be replaced.
        app: Option<anyhow::Result<Version>>,
    },
}

/// The program before.
struct Before {
    version: Version,
    /// What [`restart_daemon`] has returned.
    daemon: anyhow::Result<Option<Waits>>,
}

impl Done {
    /// The last one, for a screen.
    fn step(self) -> anyhow::Result<Step> {
        Ok(match self {
            Self::UpToDate {
                version,
                app,
                newest,
            } => Step::UpToDate {
                // The screen is the app then.
                version: app.unwrap_or(version),
                newest,
            },
            Self::Updated {
                version,
                program,
                app,
            } => {
                let is_program_new = program.is_some();
                if let Some(Err(error)) = app {
                    return Err(if is_program_new {
                        error.context(format!(
                            "only the program `nook` was updated, to {version}, and not the app"
                        ))
                    } else {
                        error
                    });
                }
                let daemon = program.map_or(Ok(None), |before| before.daemon);
                let (waits, problem) = match daemon {
                    Ok(waits) => (waits.unwrap_or_default(), None),
                    Err(error) => (Waits::default(), Some(format!("{error:#}"))),
                };
                Step::Updated {
                    version,
                    active_tasks: waits.active,
                    terminals: waits.terminals,
                    problem,
                }
            }
        })
    }
}

fn update(nook: &NookDir, app: Option<&Path>, tell: &dyn Fn(Step)) -> anyhow::Result<Done> {
    let program = replaceable_program()?;
    let source = Source::from_environment()?;
    let _lock = lock(nook)?;
    let app = app.map(App::at).transpose()?;
    // Another update may have been faster, and this process is still the program before.
    let (before, newest) = (version_of(&program)?, source.newest()?);
    // So no screen offers one that was withdrawn. Without it, the update is the same.
    let _ = keep_newest(nook, newest);
    // The one of the program can be newer than the last release, if that was withdrawn.
    let version = newest.max(before);
    let is_old = before < version;
    let old_app = app.as_ref().filter(|app| app.version < version);
    if !is_old && old_app.is_none() {
        return Ok(Done::UpToDate {
            version,
            app: app.map(|app| app.version),
            newest,
        });
    }
    // Its agents need the program that is kept now, see the documentation of the module.
    if is_old
        && let Attempt::OtherVersion {
            active_tasks: active @ 1..,
            ..
        } = client::attempt(nook)?
    {
        bail!(
            "{active} task(s), lead(s), or terminal(s) are still active with the version before this one, so \
             nook cannot be updated again yet. Try again when they have ended, or end them with \
             `nook daemon stop`."
        );
    }

    let files = source.files(version)?;
    let download = |of| {
        tell(Step::Downloading { version, of });
        files.download(of)
    };
    let new_program = is_old.then(|| download(Target::Nook)).transpose()?;
    let new_app = { old_app.map(|app| anyhow::Ok((app, download(Target::App)?))) }.transpose()?;
    tell(Step::Checking);
    let new_program = new_program.map(|archive| {
        archive.unpack("nook", files.dir(), &[])?;
        let new = stage(&files.dir().join("nook"), &program)?;
        let says = version_of(&new)?;
        ensure!(
            says == version,
            "the release {version} has the program of nook {says}"
        );
        Ok(new)
    });
    let new_program = new_program.transpose()?;
    let new_app = new_app.map(|(app, archive)| {
        // Without its own directory, whose name the app at this place may not have.
        let unpack = |to: &Path| archive.unpack("nook.app", to, &["--strip-components=1"]);
        app.make_ready(nook, version, unpack)
    });
    let new_app = new_app.transpose()?;

    let replaced = new_program.map(|new| {
        tell(Step::Replacing { of: Target::Nook });
        replace(nook, &program, new)?;
        anyhow::Ok(Before {
            version: before,
            daemon: restart_daemon(nook, version),
        })
    });
    Ok(Done::Updated {
        version,
        program: replaced.transpose()?,
        app: new_app.map(|new| {
            tell(Step::Replacing { of: Target::App });
            new.put_in_place(nook)
        }),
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

fn rollback(nook: &NookDir, app: Option<&Path>) -> anyhow::Result<()> {
    let program = replaceable_program()?;
    let _lock = lock(nook)?;
    let app = app.map(App::at).transpose()?;
    let old_app = app.as_ref().map(|app| {
        let kept = app::kept(nook)?.filter(|kept| kept.version < app.version);
        let kept = kept.context("there is no earlier version of the app to go back to")?;
        anyhow::Ok((app, kept))
    });
    let old_app = old_app.transpose()?;
    let old_program = program_before(nook)?;
    // The program alone may have gone back already.
    ensure!(
        old_program.is_some() || old_app.is_some(),
        "there is no earlier version of nook to go back to"
    );
    let old_program = old_program
        .map(|version| anyhow::Ok((version, stage(&nook.replaced_program(), &program)?)))
        .transpose()?;
    let old_app = old_app.map(|(app, kept)| {
        let ready = app.make_ready(nook, kept.version, |to| kept.copy(to))?;
        anyhow::Ok((ready, kept.version))
    });
    let old_app = old_app.transpose()?;

    if let Some((earlier, staged)) = old_program {
        replace(nook, &program, staged)?;
        println!("Went back from nook {} to {earlier}.", Version::own());
        say_when_the_daemon_changes(restart_daemon(nook, earlier)?, earlier);
    }
    if let Some((ready, earlier)) = old_app {
        let version = ready.put_in_place(nook)?;
        println!("The app went back from {version} to {earlier}.");
    }
    Ok(())
}

/// The version of the program that is kept, if that is an earlier one. Fails if nook cannot go back
/// to it.
fn program_before(nook: &NookDir) -> anyhow::Result<Option<Version>> {
    let own = Version::own();
    let kept = nook.replaced_program();
    // After going back, the newer one is kept.
    let is_kept = kept.try_exists();
    let is_kept = is_kept.with_context(|| format!("could not look for {}", kept.display()))?;
    let earlier = is_kept.then(|| version_of(&kept)).transpose()?;
    let Some(earlier) = earlier.filter(|&kept| kept < own) else {
        return Ok(None);
    };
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
    Ok(Some(earlier))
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

/// What a daemon waits for before it starts again.
#[derive(Debug, Default)]
struct Waits {
    /// How many tasks, leads, and terminals.
    active: u32,
    terminals: Vec<BusyTerminal>,
}

/// Lets the daemon start again with `version`, which is in place. Returns what it waits for, or
/// `None` if none runs.
fn restart_daemon(nook: &NookDir, version: Version) -> anyhow::Result<Option<Waits>> {
    let planned = || match client::attempt(nook)? {
        // The next command starts one.
        Attempt::NotRunning | Attempt::Stopping => Ok(None),
        // It was told before, or it has stopped if no task is active.
        Attempt::OtherVersion { active_tasks, .. } => Ok(Some(Waits {
            active: active_tasks,
            terminals: Vec::new(),
        })),
        Attempt::Ready(mut connection) => match connection.request(&Request::RestartDaemon)? {
            Response::RestartPlanned {
                active_tasks,
                terminals,
            } => Ok(Some(Waits {
                active: active_tasks,
                terminals,
            })),
            other => Err(unexpected(other)),
        },
    };
    let planned = planned().context(
        "the daemon goes on with the version before. Run `nook daemon stop` when no task is active",
    )?;
    if planned.as_ref().is_some_and(|waits| waits.active > 0)
        && let Ok(LockHolder::Daemon(Some(daemon))) = LockHolder::find(nook)
    {
        // Without it, only the line on the screens is missing.
        let _ = keep_waiting(nook, daemon.as_raw_nonzero().get(), version);
    }
    Ok(planned)
}

fn say_when_the_daemon_changes(planned: Option<Waits>, version: Version) {
    let Some(Waits { active, terminals }) = planned else {
        return;
    };
    if active == 0 {
        println!("The daemon starts again with nook {version}.");
        return;
    }
    println!(
        "{active} task(s), lead(s), or terminal(s) are active. The daemon goes on with the version \
         before until they have ended, and then starts again with nook {version}. If you do not \
         want to wait for a lead, go to it with `nook lead`, or end its conversation with `nook \
         lead clear`. `nook terminal --close` ends the terminal of a project, and `nook terminal \
         <task-id> --close` that of a task. If they cannot reach the daemon now, `nook daemon \
         stop` ends all that is active."
    );
    for terminal in terminals {
        println!("{}.", terminal.waits());
    }
}
