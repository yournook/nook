//! `nook` without a command: the live board of the registered projects, beginning
//! with the project of the current directory.

use std::io::{self, BufRead, Write};
use std::process::ExitCode;

use anyhow::Context;
use nook_client as client;
use nook_client::text::one_line;
use nook_core::Error;
use nook_core::paths::NookDir;
use nook_core::project::{self, Project, Registry};

use crate::init;

/// Opens the board. In a repository that is not registered, it first asks
/// whether to register it, and changes nothing if the answer is not yes.
pub fn open() -> anyhow::Result<ExitCode> {
    let nook = NookDir::from_home()?;
    let dir = std::env::current_dir().context("could not find the current directory")?;
    let mut registry = Registry::load(&nook)?;
    let project = match registry.resolve(&dir) {
        Ok(project) => project,
        Err(Error::ProjectNotRegistered { .. }) => {
            let folder = project::worktree_root(&dir)?;
            let name = folder.file_name().unwrap_or(folder.as_os_str());
            let question = format!(
                "{} is not registered with nook. Add it? [y/N] ",
                one_line(&name.to_string_lossy())
            );
            if !confirm(&question, &mut io::stdin().lock(), &mut io::stdout().lock())? {
                return Ok(ExitCode::SUCCESS);
            }
            init(None)?;
            registry = Registry::load(&nook)?;
            registry.resolve(&dir)?
        }
        Err(error) => return Err(error.into()),
    };
    show(&nook, &registry, &project)?;
    Ok(ExitCode::SUCCESS)
}

fn show(nook: &NookDir, registry: &Registry, project: &Project) -> anyhow::Result<()> {
    let connection = client::connect(nook)?;
    nook_tui::run(nook, registry, &project.name, connection)
}

/// Asks `question` and reads one line. Only `y` and `yes`, in any case, are
/// a yes. The end of the input is a no.
fn confirm(
    question: &str,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> anyhow::Result<bool> {
    output
        .write_all(question.as_bytes())
        .and_then(|()| output.flush())
        .context("could not ask the question")?;
    let mut answer = String::new();
    input
        .read_line(&mut answer)
        .context("could not read the answer")?;
    let answer = answer.trim().to_lowercase();
    Ok(answer == "y" || answer == "yes")
}

#[cfg(test)]
mod tests {
    use super::confirm;

    fn answer(input: &str) -> (bool, String) {
        let mut output = Vec::new();
        let yes = confirm("Add it? [y/N] ", &mut input.as_bytes(), &mut output).unwrap();
        (yes, String::from_utf8(output).unwrap())
    }

    #[test]
    fn only_yes_is_yes() {
        for yes in ["y\n", "Y\n", "yes\n", " YES \n", "y"] {
            assert!(answer(yes).0, "{yes:?}");
        }
        for no in ["\n", "n\n", "no\n", "yep\n", "", "maybe\n", "yy\n"] {
            assert!(!answer(no).0, "{no:?}");
        }
    }

    #[test]
    fn the_question_is_printed_as_it_is() {
        assert_eq!(answer("n\n").1, "Add it? [y/N] ");
    }
}
