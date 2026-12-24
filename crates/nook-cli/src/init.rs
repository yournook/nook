//! `nook init`: register the current repository as a project.

mod trial;

use std::io::{self, IsTerminal, Write as _};
use std::process::ExitCode;

use anyhow::Context;
use clap::Args;
use nook_client::text::one_line;
use nook_core::config::Kind;
use nook_core::init::{self, Draft, Initialized, NookToml, Preset, Proposal};
use nook_core::paths::NookDir;
use nook_core::project::{DisplayName, Registration};

const ONLY_THE_TOP: &str = "Nook looked only at the files in the top directory, not below it.";

/// Commits nothing but the file, from any directory of the working tree.
const HOW_TO_COMMIT: &str =
    "  git add :/nook.toml && git commit -m \"Add nook.toml\" -- :/nook.toml";

/// Register the current repository as a project.
///
/// Creates a nook.toml at the root of the working tree if there is none. An
/// existing one is never changed. The new one has the gates for the kinds of
/// project that the files in the top directory show. In a terminal, you see
/// it first, and can choose another kind.
///
/// None is created if ~/.nook/nook.toml, which applies to every project,
/// already has an agent and a gate.
///
/// The project is shown under the name of the folder unless you give a
/// name. The name can be changed later with `nook project rename`.
#[derive(Debug, Args)]
pub struct InitArgs {
    /// The name to show for the project [default: the name of the folder].
    ///
    /// It may be any text without control characters, and other projects
    /// may have the same name.
    name: Option<DisplayName>,

    /// Create the nook.toml for this kind of project, without asking.
    ///
    /// Repeat it to put several kinds together. With `none`, the file has only
    /// examples of gates. An unknown name lists those that there are.
    #[arg(long = "preset", value_name = "NAME", value_parser = Preset::named)]
    presets: Vec<&'static Preset>,

    /// The kind of the agent in the nook.toml, such as `codex` [default: claude-code].
    ///
    /// An unknown name lists those that there are.
    #[arg(long, value_name = "KIND")]
    agent: Option<Kind>,

    /// Run the setup and the gates once now, without asking.
    ///
    /// This runs commands of the project on your computer: those of the nook.toml
    /// in the working tree, on the commit that is checked out, in a worktree that is
    /// removed afterwards. A gate that does not pass now would fail every task. It
    /// also works for a project that is registered already. The exit code is 1 if
    /// something did not pass. Ctrl-C stops it.
    #[arg(long = "try")]
    try_gates: bool,
}

/// Registers the current repository and creates its `nook.toml` if it is missing
/// and `~/.nook/nook.toml` does not already have an agent and a gate. Those of the
/// new file would replace them.
///
/// Running it again succeeds if it gives no name or the name that the project
/// has, so that a run that stopped between the two steps can be completed.
///
/// Then tries the gates if the user agrees, and fails if something did not pass.
pub fn init(args: InitArgs) -> anyhow::Result<ExitCode> {
    let InitArgs {
        name,
        presets,
        agent,
        try_gates,
    } = args;
    let agent = agent.unwrap_or_else(Kind::of_template);
    let dir = std::env::current_dir().context("could not find the current directory")?;
    let nook = NookDir::from_home()?;
    let mut about_the_file = String::new();
    let mut may_ask = false;
    let Initialized {
        registration,
        nook_toml,
        kind_hints,
    } = init::init(&nook, &dir, name, |proposal| {
        let draft = if !presets.is_empty() {
            about_the_file = kinds(&presets);
            Some(without_asking(proposal, &presets, agent))
        } else if io::stdin().is_terminal() && io::stdout().is_terminal() {
            let draft = ask(proposal, agent)?;
            may_ask = draft.as_ref().is_some_and(|draft| draft.has_gate);
            draft
        } else {
            about_the_file = format!("{}{ONLY_THE_TOP}\n", kinds(&proposal.found));
            Some(without_asking(proposal, &proposal.found, agent))
        };
        if draft.as_ref().is_some_and(|draft| !draft.has_gate) {
            about_the_file += "It has no gate, so a person has to look at every task until you \
                               write one.\n";
        }
        Ok(draft)
    })?;
    let (Registration::Added(project)
    | Registration::Restored(project)
    | Registration::AlreadyRegistered(project)) = &registration;
    let git_dir = one_line(&project.git_dir.to_string_lossy());
    let shown = one_line(project.display_name.as_str());
    match registration {
        Registration::Added(_) => println!("registered {git_dir} as the project \"{shown}\""),
        Registration::Restored(_) => {
            println!(
                "registered {git_dir} again as the project \"{shown}\", with the tasks it had"
            );
        }
        Registration::AlreadyRegistered(_) => {
            println!("{git_dir} is already registered as the project \"{shown}\"");
        }
    }
    // What to do about the file comes after the trial, which may show that it has to change.
    let (is_declined, to_do) = match nook_toml? {
        NookToml::NotNeeded => {
            println!("created no nook.toml, because ~/.nook/nook.toml has an agent and a gate");
            let to_do =
                "To change a setting for this project, commit a nook.toml to the default branch.";
            (false, Some(to_do.to_owned()))
        }
        NookToml::Declined => {
            println!("created no nook.toml");
            let to_do = "To create one later, run `nook init` again.";
            (true, Some(to_do.to_owned()))
        }
        NookToml::Created(path) => {
            print!(
                "created {}\n{about_the_file}",
                one_line(&path.to_string_lossy())
            );
            let to_do = format!(
                "Review it, then commit it to the default branch. Nook reads it only from \
                 there.\n{HOW_TO_COMMIT}"
            );
            (false, Some(to_do))
        }
        NookToml::Kept(path) => {
            println!("kept the existing {}", one_line(&path.to_string_lossy()));
            let to_do = try_gates.then(|| {
                format!(
                    "If nook.toml is new or has changed, commit it to the default branch. Nook \
                     reads it only from there.\n{HOW_TO_COMMIT}"
                )
            });
            (false, to_do)
        }
    };
    let is_wanted = !is_declined && (try_gates || may_ask && trial::wants_trial()?);
    let has_passed = if is_wanted {
        trial::try_gates(&nook, dir)
    } else {
        Ok(true)
    };
    // Also if the trial could not run, because the project is registered and the file is there.
    if let Some(to_do) = to_do {
        println!("{to_do}");
    }
    for hint in kind_hints {
        println!("{}", one_line(&hint));
    }
    Ok(if has_passed? {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The line that says which kinds of project a file is for.
fn kinds(presets: &[&Preset]) -> String {
    let titles: Vec<_> = presets.iter().map(|preset| preset.title).collect();
    format!("kind of project: {}\n", titles.join(" and "))
}

/// The line that says which files each worktree gets a copy of, or nothing if there are none.
fn copies(draft: &Draft) -> String {
    if draft.copied.is_empty() {
        return String::new();
    }
    format!(
        "Git does not have {}. The worktree of each task gets a copy, which the agent can read.\n",
        draft.copied.join(", ")
    )
}

/// The file for the kinds `presets` with an `agent`. Says which files it has copied before it is
/// written.
fn without_asking(proposal: &Proposal, presets: &[&'static Preset], agent: Kind) -> Draft {
    let draft = proposal.draft(presets, agent);
    print!("{}", copies(&draft));
    draft
}

/// What the user answers to the question whether to create the file.
enum Answer {
    Create,
    Decline,
    /// Show the file for these kinds instead.
    Other(Vec<&'static Preset>),
}

/// Shows the file, and lets the user take it, take none, or look at that for other kinds.
fn ask(proposal: &Proposal, agent: Kind) -> io::Result<Option<Draft>> {
    let path = one_line(&proposal.path().to_string_lossy());
    let mut presets = proposal.found.clone();
    loop {
        let draft = proposal.draft(&presets, agent);
        println!(
            "{}\n{}{}{ONLY_THE_TOP}",
            draft.text,
            kinds(&presets),
            copies(&draft)
        );
        match read_answer(&path)? {
            Answer::Create => return Ok(Some(draft)),
            Answer::Decline => return Ok(None),
            Answer::Other(others) => presets = others,
        }
    }
}

/// Asks until there is an answer that Nook understands.
fn read_answer(path: &str) -> io::Result<Answer> {
    loop {
        print!("Create {path}? [Y/n, or other kinds: {}] ", Preset::names());
        io::stdout().flush()?;
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let line = line.trim().to_lowercase();
        match line.as_str() {
            "" | "y" | "yes" => return Ok(Answer::Create),
            "n" | "no" => return Ok(Answer::Decline),
            _ => {}
        }
        let names = line.split([' ', ',']).filter(|name| !name.is_empty());
        match names.map(Preset::named).collect::<Result<Vec<_>, _>>() {
            Ok(presets) if !presets.is_empty() => return Ok(Answer::Other(presets)),
            Ok(_) => {}
            Err(unknown) => println!("{unknown}"),
        }
    }
}
