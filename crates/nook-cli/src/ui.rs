//! `nook ui`: the settings that a person chooses for the screen.

use std::io::{self, Write};
use std::process::ExitCode;

use anyhow::Context;
use clap::Args;
use nook_client::text::lines;
use nook_core::paths::NookDir;
use nook_core::ui_settings::{InUse, Look, UI_FILE, check, look, move_over, old_place};

use crate::status::table;

/// Show the settings of the screen in use, and where each comes from.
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
    let rows: Vec<_> = settings
        .all()
        .map(|(setting, used)| {
            [
                format!("{setting} = {}", used.is_on),
                used.source.to_string(),
            ]
        })
        .collect();
    write!(io::stdout(), "{}", table("", &rows)).context("could not print the settings")?;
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
