//! `nook init`: register the current repository as a project.

use std::io::{self, IsTerminal, Write as _};

use anyhow::Context;
use clap::Args;
use nook_client::text::one_line;
use nook_core::records::config::Kind;
use nook_core::repository::project::{DisplayName, Registration};
use nook_core::service::init::{
    self, Draft, HOW_TO_COMMIT, Initialized, NO_GATE, NookToml, Preset, Proposal,
};
use nook_core::system::paths::NookDir;

const ONLY_THE_TOP: &str = "nook looked only at the files in the top directory, not below it.";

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
}

/// Registers the current repository and creates its `nook.toml` if it is missing
/// and `~/.nook/nook.toml` does not already have an agent and a gate. Those of the
/// new file would replace them.
///
/// Running it again succeeds if it gives no name or the name that the project
/// has, so that a run that stopped between the two steps can be completed.
pub fn init(args: InitArgs) -> anyhow::Result<()> {
    let InitArgs {
        name,
        presets,
        agent,
    } = args;
    let agent = agent.unwrap_or_else(Kind::of_template);
    let dir = std::env::current_dir().context("could not find the current directory")?;
    let nook = NookDir::from_home()?;
    let mut about_the_file = String::new();
    let initialized = init::init(&nook, &dir, name, |proposal| {
        let draft = if !presets.is_empty() {
            about_the_file = kinds(&presets);
            Some(without_asking(proposal, &presets, agent))
        } else if io::stdin().is_terminal() && io::stdout().is_terminal() {
            ask(proposal, agent)?
        } else {
            about_the_file = format!("{}{ONLY_THE_TOP}\n", kinds(&proposal.found));
            Some(without_asking(proposal, &proposal.found, agent))
        };
        if draft.as_ref().is_some_and(|draft| !draft.has_gate) {
            about_the_file = format!("{about_the_file}{NO_GATE}\n");
        }
        Ok(draft)
    });
    // Before anything else can fail, because the project may be registered now.
    nook_client::tell_projects_changed(&nook);
    let Initialized {
        registration,
        nook_toml,
        kind_hints,
    } = initialized?;
    say_registered(&registration);
    match nook_toml? {
        NookToml::NotNeeded => println!(
            "created no nook.toml, because ~/.nook/nook.toml has an agent and a gate\n\
             To change a setting for this project, commit a nook.toml to the default branch."
        ),
        NookToml::Declined => {
            println!("created no nook.toml\nTo create one later, run `nook init` again.");
        }
        NookToml::Created(path) => println!(
            "created {}\n{about_the_file}Review it, then commit it to the default branch. nook \
             reads it only from there.\n  {HOW_TO_COMMIT}",
            one_line(&path.to_string_lossy())
        ),
        NookToml::Kept(path) => {
            println!("kept the existing {}", one_line(&path.to_string_lossy()));
        }
    }
    for hint in kind_hints {
        println!("{}", one_line(&hint));
    }
    Ok(())
}

/// Says which project the repository is now.
fn say_registered(registration: &Registration) {
    let (Registration::Added(project)
    | Registration::Restored(project)
    | Registration::AlreadyRegistered(project)) = registration;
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
}

/// The line that says which kinds of project a file is for.
fn kinds(presets: &[&Preset]) -> String {
    let titles: Vec<_> = presets.iter().map(|preset| preset.title).collect();
    format!("kind of project: {}\n", titles.join(" and "))
}

/// The line that says which files each worktree gets a copy of, or nothing if there are none.
fn copies(draft: &Draft) -> String {
    let copies = draft.copies();
    copies.map_or_else(String::new, |copies| copies + "\n")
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
