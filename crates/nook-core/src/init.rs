//! What `nook init` does, without saying it: register a repository and give it
//! a `nook.toml`.

use std::io;
use std::path::{Path, PathBuf};

pub use nook_presets::{Draft, PRESETS, Preset};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::config::{self, Kind, Sandbox, Settings};
use crate::git::{ensure_new_enough, git};
use crate::paths::NookDir;
use crate::project::{self, DisplayName, Registration};

/// What the user has to know about a `nook.toml` without a gate.
pub const NO_GATE: &str =
    "It has no gate, so a person has to look at every task until you write one.";

/// Commits nothing but the file, from any directory of the working tree.
pub const HOW_TO_COMMIT: &str =
    "git add :/nook.toml && git commit -m \"Add nook.toml\" -- :/nook.toml";

/// What happened to the `nook.toml` of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NookToml {
    /// One was created at this path. It is to be reviewed and committed to the
    /// default branch.
    Created(PathBuf),
    /// Something of that name existed at this path, and nothing was written.
    Kept(PathBuf),
    /// None was created, because `~/.nook/nook.toml` has an agent and a gate, and
    /// those of the new file would replace them.
    NotNeeded,
    /// None was created, because the user did not want it.
    Declined,
}

/// A repository without a `nook.toml`, for which one can be created.
#[derive(Debug)]
pub struct Proposal {
    root: PathBuf,
    /// The kinds of project that the files in its top directory show. Never empty.
    pub found: Vec<&'static Preset>,
}

impl Proposal {
    /// The one for the repository with the top directory `root`, or `None` if nook would
    /// create no file there.
    fn new(root: &Path, home: &Settings) -> Option<Self> {
        let is_missing = root.join(config::CONFIG_FILE).symlink_metadata().is_err();
        (is_missing && !home.has_agent_and_gate()).then(|| Self {
            found: Preset::found_in(root),
            root: root.to_owned(),
        })
    }

    /// Where the file will be.
    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.root.join(config::CONFIG_FILE)
    }

    /// The file if the project is of all the kinds `presets` and has an agent of the kind
    /// `agent`.
    #[must_use]
    pub fn draft(&self, presets: &[&'static Preset], agent: Kind) -> Draft {
        nook_presets::draft(
            &self.root,
            presets,
            |file| self.is_tracked(file),
            |needs| {
                let write = needs.write.iter().map(|&dir| dir.to_owned());
                let sandbox = Sandbox {
                    write: write.collect(),
                    localhost: needs.localhost,
                    ..Sandbox::default()
                };
                agent.template(&needs.commands, &sandbox)
            },
        )
    }

    /// Whether Git has `file`, so that every worktree has it too. Nook leaves a copied file out
    /// of the commit of a task, so a change of a tracked one would get lost. If Git cannot say
    /// it, the file is not taken for tracked, because a task that lacks a file fails.
    fn is_tracked(&self, file: &str) -> bool {
        let listed = git(&self.root, ["ls-files", "--error-unmatch", "--", file]).succeeds();
        listed.unwrap_or(false)
    }
}

/// What [`init`] would let the user choose from for the repository that contains `dir`, or
/// `None` if it would create no `nook.toml`. Changes nothing.
///
/// # Errors
///
/// Fails if Git is too old, and returns the errors of [`project::worktree_root`] and
/// [`config::home_settings`].
pub fn propose(nook: &NookDir, dir: &Path) -> Result<Option<Proposal>, Error> {
    ensure_new_enough(None)?;
    let root = project::worktree_root(dir)?;
    Ok(Proposal::new(&root, &config::home_settings(nook)?))
}

/// The result of [`init`].
#[derive(Debug)]
pub struct Initialized {
    /// What happened to the repository in the registry.
    pub registration: Registration,
    /// What happened to its `nook.toml`. The registration stays if this step
    /// fails, so it is told apart from the errors that stop before it.
    pub nook_toml: Result<NookToml, Error>,
    /// What to add to the agents of both files, see
    /// [`Config::kind_hints`](config::Config::kind_hints).
    pub kind_hints: Vec<String>,
}

/// Registers the repository that contains `dir`, as [`project::register`] does,
/// and creates its `nook.toml` if it is missing and `~/.nook/nook.toml` does not
/// already have an agent and a gate. Those of the new file would replace them.
///
/// Before anything is written, and only if a file is to be created, `choose` says
/// which one, or `None` for none.
///
/// It succeeds again if it is run for a registered repository without a name or
/// with the name that the project has, so that a run that stopped between the
/// two steps can be completed.
///
/// # Errors
///
/// Fails if Git is too old, and returns the errors of [`project::worktree_root`],
/// [`config::home_settings`], `choose`, and [`project::register`]. Nothing is registered
/// then. Also fails, and writes nothing, if the repository is registered under another name
/// than `name`.
pub fn init(
    nook: &NookDir,
    dir: &Path,
    name: Option<DisplayName>,
    choose: impl FnOnce(&Proposal) -> io::Result<Option<Draft>>,
) -> Result<Initialized, Error> {
    ensure_new_enough(None)?;
    let root = project::worktree_root(dir)?;
    let home = config::home_settings(nook)?;
    let path = root.join(config::CONFIG_FILE);
    let is_missing = path.symlink_metadata().is_err();
    let proposal = Proposal::new(&root, &home);
    let draft = match &proposal {
        Some(proposal) => choose(proposal)
            .map_err(|source| Error::failed("could not ask about the nook.toml", source))?,
        None => None,
    };
    let registration = project::register(nook, dir, name.clone())?;
    if let Registration::AlreadyRegistered(project) = &registration
        && name.is_some_and(|name| name != project.display_name)
    {
        return Err(Error::other(format!(
            "{} is already registered as the project \"{}\"; to change the name, run \
             `nook project rename <name>`",
            project.git_dir.display(),
            project.display_name
        )));
    }
    let nook_toml = match draft {
        Some(draft) => config::create(&root, &draft.text).map(|created| {
            if created {
                NookToml::Created(path)
            } else {
                NookToml::Kept(path)
            }
        }),
        None if proposal.is_some() => Ok(NookToml::Declined),
        None if is_missing => Ok(NookToml::NotNeeded),
        None => Ok(NookToml::Kept(path)),
    };
    Ok(Initialized {
        registration,
        nook_toml,
        kind_hints: config::kind_hints_in(home, &root),
    })
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::Path;

    use nook_test_support::{TempHome, TestRepo};

    use super::{Draft, Initialized, NookToml, Preset, Proposal};
    use crate::Error;
    use crate::config::{Config, ConfigFile, Kind, Sandbox, Settings};
    use crate::paths::NookDir;
    use crate::pattern::PathPattern;
    use crate::project::{DisplayName, Registration, Registry};

    /// Takes what was found, without asking.
    fn init(nook: &NookDir, dir: &Path, name: Option<DisplayName>) -> Result<Initialized, Error> {
        super::init(nook, dir, name, |it| Ok(Some(draft(it, &it.found))))
    }

    /// The file with the agent that it has unless the user chooses another one.
    fn draft(proposal: &Proposal, presets: &[&'static Preset]) -> Draft {
        proposal.draft(presets, Kind::of_template())
    }

    /// The configuration of a project whose `nook.toml` is `draft`.
    fn read(draft: &Draft) -> Config {
        let settings = Settings::parse(ConfigFile::Project, &draft.text).unwrap();
        Config::merge(Settings::default(), settings)
    }

    fn repository(temp: &TempHome) -> TestRepo {
        let repo = TestRepo::init(temp.path().join("repo"));
        repo.write("README", "hi").commit("init");
        repo
    }

    fn display(name: &str) -> DisplayName {
        name.parse().unwrap()
    }

    #[test]
    fn a_repository_is_registered_and_gets_a_template_once() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = repository(&temp);
        let path = repo.path().join("nook.toml");

        let first = init(&nook, repo.path(), None).unwrap();
        assert!(matches!(first.registration, Registration::Added(_)));
        assert_eq!(first.nook_toml.unwrap(), NookToml::Created(path.clone()));
        let template = std::fs::read_to_string(&path).unwrap();

        let second = init(&nook, repo.path(), None).unwrap();
        assert!(matches!(
            second.registration,
            Registration::AlreadyRegistered(_)
        ));
        assert_eq!(second.nook_toml.unwrap(), NookToml::Kept(path.clone()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), template);
        assert_eq!(Registry::load(&nook).unwrap().projects().count(), 1);
    }

    #[test]
    fn without_an_answer_nothing_is_written_and_without_the_file_the_project_is_registered() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = repository(&temp);
        let init = |answer| super::init(&nook, repo.path(), None, |_| answer);

        let failed = init(Err(io::ErrorKind::UnexpectedEof.into())).unwrap_err();
        assert_eq!(failed.to_string(), "could not ask about the nook.toml");
        assert!(!nook.projects_file().exists());

        let declined = init(Ok(None)).unwrap();
        assert!(matches!(declined.registration, Registration::Added(_)));
        assert_eq!(declined.nook_toml.unwrap(), NookToml::Declined);
        assert!(!repo.path().join("nook.toml").exists());
    }

    static OTHER: Preset = Preset {
        name: "other",
        title: "Other",
        found_by: &[],
        setup: &[nook_presets::Setup {
            command: "other install",
            applies: |_| true,
        }],
        prepare: &[],
        teardown: &[],
        reclaim: &[],
        reclaim_with_setup: &[],
        env: &[],
        write: &[],
        localhost: |_| false,
        gates: &[nook_presets::Gate {
            name: "test",
            command: "other test",
            timeout: "5m",
            agent_runs: "other test",
            applies: |_| true,
        }],
        choices: None,
        review_gate: None,
        tests: &["tests/**"],
        protect: &[],
        risk: &[],
        copy: &[],
        parallel: |_| nook_presets::Parallel::Safe,
    };

    #[test]
    fn nook_reads_the_file_of_every_kind_and_its_agent_may_run_the_gates() {
        let temp = TempHome::new();
        let [rust, none] = ["rust", "none"].map(|name| Preset::named(name).unwrap());
        let proposal = Proposal {
            root: temp.path().to_owned(),
            found: Vec::new(),
        };
        let gates_of = |presets: &[&'static Preset]| {
            let config = read(&draft(&proposal, presets));
            assert_eq!(config.agents.len(), 1);
            let agent = &config.agents[0];
            assert_eq!(agent.kind, Some(Kind::of_template()));
            assert_eq!(agent.sandbox, Some(Sandbox::default()));
            assert_eq!(config.kind_hints(), [""; 0]);
            for gate in &config.gates {
                let command: Vec<_> = gate.command.split(' ').take(2).collect();
                let command = command.join(" ");
                let is_allowed = agent.args.iter().any(|arg| arg.contains(&command));
                assert!(is_allowed, "{command}: {agent:?}");
            }
            config.gates.into_iter().map(|gate| gate.name)
        };
        assert!(gates_of(&[none]).eq([""; 0]));
        assert!(gates_of(&[rust]).eq(["fmt", "clippy", "test"]));
        assert!(gates_of(&[rust, &OTHER]).eq(["fmt", "clippy", "rust-test", "other-test"]));

        let both = read(&draft(&proposal, &[rust, &OTHER]));
        assert_eq!(both.worktree.setup.as_deref(), Some("other install"));
        let added: Vec<_> = both.protect.iter().map(|rule| rule.added).collect();
        assert_eq!(added, [true, false, false]);
        assert_eq!(both.risk.len(), 2);
    }

    #[test]
    fn the_sandbox_opens_what_the_project_needs_as_far_as_the_agent_can() {
        let temp = TempHome::new();
        std::fs::write(temp.path().join("requirements.txt"), "psycopg\n").unwrap();
        std::fs::write(temp.path().join("manage.py"), "").unwrap();
        let proposal = Proposal {
            root: temp.path().to_owned(),
            found: Vec::new(),
        };
        let presets = ["go", "python"].map(|name| Preset::named(name).unwrap());
        let caches = ["~/Library/Caches/go-build", "~/.cache/go-build"];
        // Codex would not start with an open `localhost`.
        for (kind, localhost) in [("claude-code", true), ("codex", false)] {
            let config = read(&proposal.draft(&presets, kind.parse().unwrap()));
            let expected = Sandbox {
                write: caches.map(str::to_owned).to_vec(),
                localhost,
                ..Sandbox::default()
            };
            assert_eq!(config.agents[0].sandbox, Some(expected), "{kind}");
        }
    }

    /// What the rules of the kind `name` say about a changed file: whether only a new one is
    /// free, whether it is protected at all, and whether it is a high risk.
    fn said_about(name: &str, path: &str) -> &'static str {
        let temp = TempHome::new();
        let proposal = Proposal {
            root: temp.path().to_owned(),
            found: Vec::new(),
        };
        let config = read(&draft(&proposal, &[Preset::named(name).unwrap()]));
        let matches = |paths: &[PathPattern]| paths.iter().any(|pattern| pattern.matches(path));
        let mut protect = config.protect.iter().filter(|rule| matches(&rule.paths));
        let is_risk = config.risk.iter().any(|rule| matches(&rule.paths));
        match (protect.next(), is_risk) {
            (Some(rule), false) if rule.added => "protected",
            (Some(_), false) => "test",
            (None, true) => "high risk",
            (None, false) => "free",
            (Some(_), true) => "both",
        }
    }

    fn assert_said(cases: &[(&str, &str, &str)]) {
        for (name, path, expected) in cases {
            assert_eq!(said_about(name, path), *expected, "{name}: {path}");
        }
    }

    #[test]
    fn the_rules_of_javascript_and_go_are_about_these_files() {
        assert_said(&[
            ("javascript", "tsconfig.json", "protected"),
            ("javascript", "packages/a/tsconfig.build.json", "protected"),
            ("javascript", "eslint.config.mjs", "protected"),
            ("javascript", ".eslintrc", "protected"),
            ("javascript", "biome.json", "protected"),
            ("javascript", "next.config.ts", "protected"),
            ("javascript", "e2e/playwright.config.ts", "protected"),
            ("javascript", "cypress.config.js", "protected"),
            ("javascript", "stryker.config.json", "protected"),
            ("javascript", ".oxfmtrc.json", "protected"),
            ("javascript", "src/a.test.tsx", "free"),
            ("javascript", "src/__tests__/a.js", "free"),
            ("javascript", "test/a.js", "free"),
            ("javascript", "tests/a.spec.ts", "free"),
            ("javascript", "src/a.snap", "test"),
            ("javascript", "src/__snapshots__/a.txt", "test"),
            ("javascript", "src/__fixtures__/a.json", "test"),
            ("javascript", "test/fixtures/a.json", "test"),
            ("javascript", "package.json", "high risk"),
            ("javascript", "package-lock.json", "high risk"),
            ("javascript", "pnpm-lock.yaml", "high risk"),
            ("javascript", "yarn.lock", "high risk"),
            ("javascript", "bun.lock", "high risk"),
            ("javascript", "prisma/migrations/1/a.sql", "high risk"),
            ("javascript", ".github/workflows/ci.yml", "high risk"),
            ("javascript", "src/latest.ts", "free"),
            ("javascript", "app/page.tsx", "free"),
            ("go", ".golangci.yml", "protected"),
            ("go", "internal/a_test.go", "free"),
            ("go", "internal/testdata/a.golden", "test"),
            ("go", "go.sum", "high risk"),
            ("go", "go.mod", "high risk"),
            ("go", "db/migrations/1.sql", "high risk"),
            ("go", ".github/workflows/ci.yml", "high risk"),
            ("go", "internal/a.go", "free"),
        ]);
    }

    #[test]
    fn the_rules_of_ruby_python_and_rust_are_about_these_files() {
        assert_said(&[
            ("ruby", ".rubocop.yml", "protected"),
            ("ruby", "engines/a/.rubocop_todo.yml", "protected"),
            ("ruby", ".rspec", "protected"),
            ("ruby", "config/brakeman.ignore", "protected"),
            ("ruby", ".mutant.yml", "protected"),
            ("ruby", "mutant.yml", "protected"),
            ("ruby", "config/mutant.yml", "protected"),
            ("ruby", "test/models/a_test.rb", "free"),
            ("ruby", "spec/models/a_spec.rb", "free"),
            ("ruby", "spec/support/a_examples.rb", "free"),
            ("ruby", "lib/a_spec.rb", "free"),
            ("ruby", "test/fixtures/a.yml", "test"),
            ("ruby", "spec/cassettes/a.yml", "test"),
            ("ruby", "spec/__snapshots__/a.snap", "test"),
            ("ruby", "spec/rails_helper.rb", "test"),
            ("ruby", "spec/spec_helper.rb", "test"),
            ("ruby", "engines/a/test/test_helper.rb", "test"),
            ("ruby", "Gemfile", "high risk"),
            ("ruby", "Gemfile.lock", "high risk"),
            ("ruby", "small.gemspec", "high risk"),
            ("ruby", "Rakefile", "high risk"),
            ("ruby", "lib/tasks/test.rake", "high risk"),
            ("ruby", "bin/rails", "high risk"),
            ("ruby", "db/migrate/1_a.rb", "high risk"),
            ("ruby", "db/cache_migrate/1_a.rb", "high risk"),
            ("ruby", ".github/workflows/ci.yml", "high risk"),
            ("ruby", "app/models/latest.rb", "free"),
            ("python", "ruff.toml", "protected"),
            ("python", "mypy.ini", "protected"),
            ("python", "pyrightconfig.json", "protected"),
            ("python", "backend/pytest.ini", "protected"),
            ("python", "test_small.py", "free"),
            ("python", "small/a_test.py", "free"),
            ("python", "shop/tests.py", "free"),
            ("python", "test/a.py", "free"),
            ("python", "tests/unit/a.py", "free"),
            ("python", "tests/conftest.py", "test"),
            ("python", "tests/__snapshots__/test_a.ambr", "test"),
            ("python", "tests/fixtures/a.json", "test"),
            ("python", "small/testdata/a.json", "test"),
            ("python", "pyproject.toml", "high risk"),
            ("python", "backend/manage.py", "high risk"),
            ("python", "setup.cfg", "high risk"),
            ("python", "uv.lock", "high risk"),
            ("python", "poetry.lock", "high risk"),
            ("python", "pdm.lock", "high risk"),
            ("python", "Pipfile.lock", "high risk"),
            ("python", "requirements-dev.txt", "high risk"),
            ("python", "requirements/base.txt", "high risk"),
            ("python", "shop/migrations/0001_initial.py", "high risk"),
            ("python", "app/alembic/versions/1_a.py", "high risk"),
            ("python", ".github/workflows/ci.yml", "high risk"),
            ("python", "small/latest.py", "free"),
            ("rust", ".cargo/config.toml", "protected"),
            ("rust", "crates/a/clippy.toml", "protected"),
            ("rust", "rustfmt.toml", "protected"),
            ("rust", "rust-toolchain.toml", "protected"),
            ("rust", "tests/a.rs", "free"),
            ("rust", "src/snapshots/a.snap", "test"),
            ("rust", "crates/a/Cargo.toml", "high risk"),
            ("rust", "Cargo.lock", "high risk"),
            ("rust", ".github/workflows/ci.yml", "high risk"),
            ("rust", "src/lib.rs", "free"),
        ]);
    }

    #[test]
    fn a_file_that_git_has_is_not_copied() {
        let temp = TempHome::new();
        let repo = TestRepo::init(temp.path().join("repo"));
        repo.write("config/database.yml", "").commit("start");
        repo.write("config/master.key", "secret");
        let proposal = Proposal {
            root: repo.path().to_owned(),
            found: Vec::new(),
        };

        let draft = draft(&proposal, &[Preset::named("ruby").unwrap()]);

        assert_eq!(draft.copied, ["config/master.key"]);
        assert_eq!(read(&draft).worktree.copy, [Path::new("config/master.key")]);
    }

    #[test]
    fn no_template_is_created_where_the_home_has_an_agent_and_a_gate() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        nook.create().unwrap();
        std::fs::write(
            nook.config_file(),
            "[[agent]]\nname = \"a\"\ncommand = \"agent\"\n\
             [[gate]]\nname = \"t\"\ncommand = \"true\"\n",
        )
        .unwrap();
        let repo = repository(&temp);

        assert!(super::propose(&nook, repo.path()).unwrap().is_none());
        let done = init(&nook, repo.path(), None).unwrap();

        assert_eq!(done.nook_toml.unwrap(), NookToml::NotNeeded);
        assert!(!repo.path().join("nook.toml").exists());
    }

    #[test]
    fn a_different_name_for_a_registered_project_writes_nothing() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = repository(&temp);
        let Registration::Added(project) =
            crate::project::register(&nook, repo.path(), Some(display("Shop"))).unwrap()
        else {
            panic!("the repository was not registered");
        };
        let registry = std::fs::read(nook.projects_file()).unwrap();

        let refused = init(&nook, repo.path(), Some(display("Other"))).unwrap_err();

        assert_eq!(
            refused.to_string(),
            format!(
                "{} is already registered as the project \"Shop\"; to change the name, run \
                 `nook project rename <name>`",
                project.git_dir.display()
            )
        );
        assert_eq!(std::fs::read(nook.projects_file()).unwrap(), registry);
        assert!(!repo.path().join("nook.toml").exists());
    }
}
