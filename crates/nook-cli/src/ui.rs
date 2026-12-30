//! `nook ui`: the settings that a person chooses for the screen.

use std::io::{self, Write};
use std::process::ExitCode;

use anyhow::Context;
use nook_client::text::lines;
use nook_core::records::config::home_settings;
use nook_core::system::paths::NookDir;
use nook_tui::ui_settings::{InUse, Look, OldPlace, UI_FILE, check, look};

use crate::status::table;

use clap::Args;
use move_over::move_over;

mod move_over;

/// Show the settings and the keys of the screen in use, and where each comes from.
///
/// They are in `~/.nook/ui.toml` on the machine where the screen is open, also with `--host`.
#[derive(Debug, Args)]
pub struct UiArgs {
    /// Check `~/.nook/ui.toml`, and exit with 1 if something in it is wrong.
    #[arg(long, conflicts_with = "move_over")]
    check: bool,
    /// Move the settings that are still in `~/.nook/nook.toml` to `~/.nook/ui.toml`.
    #[arg(long = "move")]
    move_over: bool,
}

pub fn run(args: &UiArgs) -> anyhow::Result<ExitCode> {
    let nook = NookDir::from_home()?;
    if args.move_over {
        let said = move_over(&nook)?.join("\n");
        writeln!(io::stdout(), "{}", lines(&said)).context("could not print what was moved")?;
        return Ok(ExitCode::SUCCESS);
    }
    let look = look(&nook);
    if args.check {
        return checked(&look);
    }
    let (settings, wrong) = InUse::begin(&look, old_place(&nook));
    let of_settings = settings.all().map(|(setting, used)| {
        let value = format!("{setting} = {}", used.is_on);
        [value, used.source.to_string()]
    });
    let of_keys = settings.keys().all().map(|(name, keys, source)| {
        let value = format!("{name} = {keys}");
        [value, source.to_string()]
    });
    let [of_settings, of_keys] =
        [of_settings.collect(), of_keys.collect()].map(|rows: Vec<[String; 2]>| table("", &rows));
    write!(io::stdout(), "{of_settings}\n{of_keys}").context("could not print the settings")?;
    let advice = settings.about_the_old_place();
    for line in wrong.into_iter().chain(advice) {
        writeln!(io::stderr(), "{}", lines(&line))?;
    }
    Ok(ExitCode::SUCCESS)
}

/// Prints what is wrong with the file, or that nothing is.
fn checked(look: &Look) -> anyhow::Result<ExitCode> {
    let problems = match look {
        Look::Missing => {
            writeln!(io::stdout(), "There is no {UI_FILE}, which is fine.")?;
            return Ok(ExitCode::SUCCESS);
        }
        Look::Unreadable(problem) => vec![problem.clone()],
        Look::Text(text) => check(text),
    };
    if problems.is_empty() {
        writeln!(io::stdout(), "{UI_FILE} has no mistake.")?;
        return Ok(ExitCode::SUCCESS);
    }
    for problem in problems {
        writeln!(io::stderr(), "{}", lines(&problem.to_string()))?;
    }
    Ok(ExitCode::FAILURE)
}

/// Reads the settings in `~/.nook/nook.toml`.
///
/// # Errors
///
/// Fails if that file cannot be read or is not valid, also in another part of it.
pub(crate) fn old_place(nook: &NookDir) -> OldPlace {
    match home_settings(nook) {
        Ok(settings) => Ok(settings.ui),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests;
