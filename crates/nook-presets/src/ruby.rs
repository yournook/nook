//! Ruby projects, which have a `Gemfile`, and what Rails needs on top.

use std::path::Path;

use crate::changed_files::changed_files;
use crate::rules::CI;
use crate::{Env, Gate, Parallel, Preset, Rule, Setup, Write};

pub(crate) static RUBY: Preset = Preset {
    name: "ruby",
    title: "Ruby",
    found_by: &["Gemfile"],
    setup: &[Setup {
        command: "bundle install",
        applies: |dir| dir.join("Gemfile").is_file(),
    }],
    // The agent runs tests before any gate does, in a new worktree and with a new database.
    // `bin/rails test` with files and `rspec` do not prepare anything themselves. The tasks
    // of Rails build assets, which needs the JavaScript packages.
    prepare: &[
        Setup {
            command: "bin/rails db:create db:test:prepare spec:prepare",
            applies: |dir| has_own_database(dir) && has_rails_specs(dir),
        },
        Setup {
            command: "bin/rails db:create db:test:prepare test:prepare",
            applies: |dir| has_own_database(dir) && !has_rails_specs(dir) && has_rails_tests(dir),
        },
        Setup {
            command: "bin/rails db:create db:test:prepare",
            applies: |dir| has_own_database(dir) && !has_rails_specs(dir) && !has_rails_tests(dir),
        },
        Setup {
            command: "bin/rails spec:prepare",
            applies: |dir| !has_own_database(dir) && has_rails_specs(dir),
        },
        Setup {
            command: "bin/rails test:prepare",
            applies: |dir| !has_own_database(dir) && !has_rails_specs(dir) && has_rails_tests(dir),
        },
    ],
    teardown: &[Setup {
        command: DROP_DATABASES,
        applies: has_own_database,
    }],
    reclaim: &["tmp/cache"],
    reclaim_with_setup: &[],
    env: &[
        Env {
            env: &[("DATABASE_CLEANER_ALLOW_REMOTE_DATABASE_URL", "true")],
            why: NOT_REMOTE,
            applies: |dir| has_own_database(dir) && has_gem(dir, "database_cleaner"),
        },
        // jsbundling-rails reads this name also with npm, and so does cssbundling-rails.
        Env {
            env: &[("SKIP_YARN_INSTALL", "1")],
            why: INSTALLED,
            applies: |dir| has_gem(dir, "jsbundling-rails") || has_gem(dir, "cssbundling-rails"),
        },
    ],
    // Where RuboCop keeps its results. Standard runs RuboCop.
    write: &[Write {
        dirs: &["~/.cache/rubocop_cache"],
        applies: |dir| has_gem(dir, "rubocop") || uses_standard(dir),
    }],
    localhost: |dir| database(dir) != Database::None,
    gates: &[
        // RuboCop skips files that its settings exclude only with --force-exclusion if they are
        // named.
        Gate {
            name: "rubocop",
            command: changed_files!(
                "*.rb | *.rake | *.ru | *.gemspec | Gemfile | */Gemfile | Rakefile | */Rakefile",
                "bundle exec rubocop --force-exclusion"
            ),
            timeout: "10m",
            agent_runs: "bundle exec rubocop",
            applies: |dir| has_gem(dir, "rubocop") && !uses_standard(dir),
        },
        // It brings RuboCop, whose own style the project does not follow.
        Gate {
            name: "standard",
            command: changed_files!(
                "*.rb | *.rake | *.ru | *.gemspec | Gemfile | */Gemfile | Rakefile | */Rakefile",
                "bundle exec standardrb --force-exclusion"
            ),
            timeout: "10m",
            agent_runs: "bundle exec standardrb",
            applies: uses_standard,
        },
        Gate {
            name: "brakeman",
            command: "bundle exec brakeman --no-pager",
            timeout: "10m",
            agent_runs: "bundle exec brakeman",
            applies: |dir| has_gem(dir, "brakeman"),
        },
        // The schema in the database can be from before the last change of the task.
        Gate {
            name: "test",
            command: "bin/rails db:test:prepare test",
            timeout: "10m",
            agent_runs: "bin/rails test",
            applies: |dir| has_rails_tests(dir) && has_database(dir),
        },
        Gate {
            name: "test",
            command: "bin/rails test",
            timeout: "10m",
            agent_runs: "bin/rails test",
            applies: |dir| has_rails_tests(dir) && !has_database(dir),
        },
        Gate {
            name: "test",
            command: "bundle exec rake test",
            timeout: "10m",
            agent_runs: "bundle exec rake test",
            applies: has_rake_tests,
        },
        // spec:prepare builds what the tests need, such as assets.
        Gate {
            name: "rspec",
            command: "bin/rails db:test:prepare spec:prepare && bundle exec rspec",
            timeout: "10m",
            agent_runs: "bundle exec rspec",
            applies: |dir| has_rails_specs(dir) && has_database(dir),
        },
        Gate {
            name: "rspec",
            command: "bin/rails spec:prepare && bundle exec rspec",
            timeout: "10m",
            agent_runs: "bundle exec rspec",
            applies: |dir| has_rails_specs(dir) && !has_database(dir),
        },
        Gate {
            name: "rspec",
            command: "bin/rails db:test:prepare && bundle exec rspec",
            timeout: "10m",
            agent_runs: "bundle exec rspec",
            applies: |dir| has_rspec(dir) && !has_rails_specs(dir) && has_database(dir),
        },
        Gate {
            name: "rspec",
            command: "bundle exec rspec",
            timeout: "10m",
            agent_runs: "bundle exec rspec",
            applies: |dir| has_rspec(dir) && !has_rails_specs(dir) && !has_database(dir),
        },
    ],
    choices: None,
    review_gate: Some(MUTANTS),
    // Nook compares the tests themselves, but not the files that they read. The helpers have
    // no tests and can skip those of others.
    tests: &[
        "**/spec_helper.rb",
        "**/rails_helper.rb",
        "**/test_helper.rb",
        "**/__snapshots__/**",
        "**/cassettes/**",
        "**/fixtures/**",
    ],
    // Each of them can turn a gate off, also when a task adds it.
    protect: &[Rule {
        paths: &[
            "**/.rubocop.yml",
            "**/.rubocop_todo.yml",
            "**/.standard.yml",
            "**/.standard_todo.yml",
            "**/.rspec",
            "config/brakeman.ignore",
            "config/brakeman.yml",
            ".mutant.yml",
            "mutant.yml",
            "config/mutant.yml",
        ],
        reason: "Decides how the gates judge a change",
    }],
    risk: &[
        Rule {
            paths: &["**/Gemfile", "**/Gemfile.lock", "**/*.gemspec"],
            reason: "Dependency change",
        },
        Rule {
            paths: &["**/Rakefile", "**/*.rake", "**/bin/rails", "**/bin/rake"],
            reason: "Can change what the gates run",
        },
        // Rails keeps those of a further database in a directory such as db/cache_migrate.
        Rule {
            paths: &["**/db/migrate/**", "**/db/*_migrate/**"],
            reason: "Changes a database",
        },
        CI,
    ],
    copy: &[
        ".env",
        ".env.local",
        ".env.test",
        ".env.test.local",
        "config/database.yml",
        "config/master.key",
        "config/credentials/development.key",
        "config/credentials/test.key",
    ],
    parallel: |dir| match database(dir) {
        Database::None => Parallel::Safe,
        Database::OfTheTask(env) => Parallel::With { env, why: OWN },
        Database::Shared => Parallel::OneAtATime { why: SHARED },
    },
};

const MUTANTS: &str = r#"# Changes the Ruby code that differs from the branch `main`, and tells whether a test
# notices. Name the branch that your tasks start from. It needs
# https://github.com/mbj/mutant and its settings in `.mutant.yml`. mutant is free only for
# open source projects. Any other project needs a commercial license.
[[gate]]
name = "mutants"
command = 'base=$(git merge-base main HEAD) && bundle exec mutant run --since "$base"'
timeout = "30m"
on_fail = "review"
exclusive = true"#;

/// `config/database.yml` or the `[env]` can have changed since this was written, so it looks at
/// what Rails would drop. In development, Rails would drop the test database as well.
///
/// It asks the server for the databases of parallel tests, because their number can differ
/// between runs. For that it connects to no database of the task, which can be gone already if
/// a teardown was stopped and runs again. The separator is `_` or `-`, by the version of Rails.
const DROP_DATABASES: &str = r#"# Drops the database of the task, and those that Rails makes from it for parallel tests,
# which have the same name with "_" or "-" and a number at the end. If Rails would drop
# any other database, or does not run in test, this drops none and fails.
bin/rails runner '
  ours = "nook-#{ENV["NOOK_TASK_ID"]}-#{ENV["NOOK_PROJECT"]}"
  configs = ActiveRecord::Base.configurations.configs_for(env_name: Rails.env)
  names = configs.map(&:database)
  abort "Not only the database of the task: #{names}" unless Rails.env.test? && names.all?(ours)

  server = configs.first.configuration_hash
  postgresql = server[:adapter] == "postgresql"
  ActiveRecord::Base.establish_connection(server.merge(database: postgresql ? "postgres" : nil))
  ActiveRecord::Base.connection_pool.with_connection do |db|
    all = db.select_values(postgresql ? "SELECT datname FROM pg_database" : "SHOW DATABASES")
    all.grep(/\A#{Regexp.escape(ours)}[-_]\d+\z/).each { |name| db.drop_database(name) }
  end
' && bin/rails db:drop"#;

const NOT_REMOTE: &str = "\
DatabaseCleaner refuses a DATABASE_URL that does not name a local host. This one names no
host at all, so config/database.yml decides it, and its database belongs to the task.";

const INSTALLED: &str = "\
jsbundling-rails and cssbundling-rails install the packages again before each build, which
can rewrite the lock file in Git. The setup has installed them already.";

const OWN: &str = "\
Tasks run at the same time, and their tests would change and delete the same rows. So each
task has a database of its own. Rails takes its name from DATABASE_URL and everything else
from config/database.yml. RAILS_ENV is there because Rails reads DATABASE_URL only for the
environment that it runs in, and `bin/rails db:test:prepare` alone runs in development.";

const SHARED: &str = "\
The tests use a database server, and Nook does not know how to give each task a database of
its own there. The tests of two tasks would disturb each other. If you put $NOOK_TASK_ID
into the name of the database, you can delete this line.";

type Variables = &'static [(&'static str, &'static str)];

/// The database that the tests use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Database {
    /// None, or a file in the worktree.
    None,
    /// One on a server, which these variables give a name of its own for each task.
    OfTheTask(Variables),
    /// One on a server, whose name is the same for all tasks.
    Shared,
}

/// The adapters of Rails whose database can be named with `DATABASE_URL`, which starts with
/// the name of the adapter.
const SERVERS: [(&str, Variables); 3] = [
    (
        "postgresql",
        &[
            ("RAILS_ENV", "test"),
            (
                "DATABASE_URL",
                "postgresql:///nook-$NOOK_TASK_ID-$NOOK_PROJECT",
            ),
        ],
    ),
    (
        "mysql2",
        &[
            ("RAILS_ENV", "test"),
            ("DATABASE_URL", "mysql2:///nook-$NOOK_TASK_ID-$NOOK_PROJECT"),
        ],
    ),
    (
        "trilogy",
        &[
            ("RAILS_ENV", "test"),
            (
                "DATABASE_URL",
                "trilogy:///nook-$NOOK_TASK_ID-$NOOK_PROJECT",
            ),
        ],
    ),
];

fn database(dir: &Path) -> Database {
    if !has_rails_tests(dir) && !has_rake_tests(dir) && !has_rspec(dir) {
        return Database::None;
    }
    if !is_rails(dir) {
        let has_driver = ["pg", "mysql2", "trilogy"]
            .iter()
            .any(|gem| has_gem(dir, gem));
        return if has_driver {
            Database::Shared
        } else {
            Database::None
        };
    }
    match std::fs::read_to_string(dir.join("config/database.yml")) {
        Ok(settings) => database_in(&settings),
        Err(_) => Database::None,
    }
}

/// The database of the tests by the text of a `config/database.yml`. It can have ERB, so it is
/// not read as YAML. What this does not understand is taken for shared, which is never wrong.
fn database_in(text: &str) -> Database {
    let own = section(text, |line| line.starts_with("test:"));
    let inherited = own.iter().find_map(|line| line.strip_prefix("<<: *"));
    let inherited = inherited.map(|name| {
        let anchor = format!("&{name}");
        section(text, |line| line.ends_with(&anchor))
    });
    let settings = [&own[..], inherited.as_deref().unwrap_or_default()].concat();
    let values = |key: &str| {
        let values = settings.iter().filter_map(|line| line.strip_prefix(key));
        let values = values.map(|value| value.trim().trim_matches(['"', '\'']));
        values.collect::<Vec<_>>()
    };
    let adapters = values("adapter:");
    if !adapters.is_empty() && adapters.iter().all(|adapter| *adapter == "sqlite3") {
        return Database::None;
    }
    // DATABASE_URL names only one database, and none that has a URL in the file.
    let names = own.iter().filter(|line| line.starts_with("database:"));
    if names.count() > 1 || !values("url:").is_empty() {
        return Database::Shared;
    }
    let server = SERVERS
        .iter()
        .find(|(name, _)| adapters.first() == Some(name));
    server.map_or(Database::Shared, |(_, env)| Database::OfTheTask(env))
}

/// The lines below the first one that `starts`, without their indentation, up to the next one
/// that has none.
fn section(text: &str, starts: impl Fn(&str) -> bool) -> Vec<&str> {
    let lines = text.lines().map(str::trim_end);
    let lines = lines.skip_while(|line| !starts(line)).skip(1);
    let lines = lines.take_while(|line| line.is_empty() || line.starts_with([' ', '#']));
    lines.map(str::trim_start).collect()
}

/// Whether this is a Rails application, and not only a gem that extends Rails.
fn is_rails(dir: &Path) -> bool {
    dir.join("bin/rails").is_file() && dir.join("config/application.rb").is_file()
}

/// Whether Rails has a database, so that it knows the task `db:test:prepare`.
fn has_database(dir: &Path) -> bool {
    is_rails(dir) && dir.join("config/database.yml").is_file()
}

fn has_rails_tests(dir: &Path) -> bool {
    is_rails(dir) && dir.join("test").is_dir()
}

fn has_rake_tests(dir: &Path) -> bool {
    let rakefile = std::fs::read_to_string(dir.join("Rakefile")).unwrap_or_default();
    !is_rails(dir) && rakefile.contains("TestTask")
}

fn has_rspec(dir: &Path) -> bool {
    has_gem(dir, "rspec") && dir.join("spec").is_dir()
}

fn has_own_database(dir: &Path) -> bool {
    matches!(database(dir), Database::OfTheTask(_))
}

/// Whether rspec-rails runs the specs of a Rails application, so that it knows `spec:prepare`.
fn has_rails_specs(dir: &Path) -> bool {
    is_rails(dir) && has_rspec(dir) && has_gem(dir, "rspec-rails")
}

/// Whether the project follows the style of Standard: it has its settings, or asks for it
/// itself and not only through another gem.
fn uses_standard(dir: &Path) -> bool {
    if dir.join(".standard.yml").is_file() {
        return true;
    }
    let lock = std::fs::read_to_string(dir.join("Gemfile.lock")).unwrap_or_default();
    let lines = lock.lines().skip_while(|line| *line != "DEPENDENCIES");
    let mut direct = lines.skip(1).take_while(|line| line.starts_with(' '));
    // A gem from a path or from Git has a `!` after its name.
    let is_it = |line: &str| {
        let name = line.split_whitespace().next();
        name.is_some_and(|name| name.trim_end_matches('!') == "standard")
    };
    let gemfile = std::fs::read_to_string(dir.join("Gemfile")).unwrap_or_default();
    let mut asked = gemfile.lines().map(str::trim_start);
    direct.any(is_it)
        || asked.any(|line| {
            line.strip_prefix("gem ").is_some_and(|rest| {
                let rest = rest.trim_start();
                rest.starts_with("\"standard\"") || rest.starts_with("'standard'")
            })
        })
}

/// Whether Bundler installs the gem `name` or one that extends it, such as `rspec-rails`.
fn has_gem(dir: &Path, name: &str) -> bool {
    let is_it = |gem: &str| {
        let rest = gem.strip_prefix(name);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    };
    if let Ok(lock) = std::fs::read_to_string(dir.join("Gemfile.lock")) {
        let mut gems = lock
            .lines()
            .filter_map(|line| line.split_whitespace().next());
        return gems.any(is_it);
    }
    // A gem often has no lock file in Git, and its gemspec has some of what it needs.
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut files = files.map(|file| file.path()).filter(|path| {
        path.file_name().is_some_and(|name| name == "Gemfile")
            || path.extension().is_some_and(|end| end == "gemspec")
    });
    files.any(|path| {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let lines = text.lines().map(str::trim_start);
        let mut lines = lines.filter(|line| !line.starts_with('#'));
        lines.any(|line| line.split(['"', '\'']).any(is_it))
    })
}

#[cfg(test)]
mod tests;
