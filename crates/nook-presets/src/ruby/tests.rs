use toml::{Table, Value};

use crate::fixture::{allowed, file, gates, needs_localhost, setup, writes};

const LOCK: &str = "GEM\n  remote: https://rubygems.org/\n  specs:\n    \
                    brakeman (7.1.0)\n    rubocop (1.80.0)\n      rubocop-ast (>= 1.0)\n\n\
                    DEPENDENCIES\n  brakeman\n  rubocop\n";
const WITH_RSPEC: &str = "GEM\n  specs:\n    rspec-core (3.13.0)\n    rspec-rails (8.0.0)\n";
const POSTGRESQL: &str = "default: &default\n  adapter: postgresql\n  encoding: unicode\n\n\
                          development:\n  <<: *default\n  database: shop_development\n\n\
                          # Erased by the tests.\ntest:\n  <<: *default\n  \
                          database: shop_test\n\n\
                          production:\n  primary: &primary\n    <<: *default\n    \
                          database: shop\n  cache:\n    <<: *primary\n    database: cache\n";

/// The file for a Rails application with `files` on top.
fn rails(files: &[(&str, &str)]) -> Table {
    let base = [
        ("Gemfile", ""),
        ("bin/rails", ""),
        ("config/application.rb", ""),
    ];
    file("ruby", &[&base, files].concat())
}

fn database_url(file: &Table) -> Option<&str> {
    file.get("env")?.get("DATABASE_URL")?.as_str()
}

fn runs_alone(file: &Table) -> bool {
    file.get("max_parallel").and_then(Value::as_integer) == Some(1)
}

#[test]
fn rails_with_its_own_tests_has_every_gate_and_a_database_for_each_task() {
    let file = rails(&[
        ("Gemfile.lock", LOCK),
        ("config/database.yml", POSTGRESQL),
        ("test/models/a_test.rb", ""),
        ("config/master.key", "secret"),
        (".env", ""),
    ]);
    let prepared = "bundle install && bin/rails db:create db:test:prepare test:prepare";
    assert_eq!(setup(&file), Some(prepared));
    let gates = gates(&file);
    let (rubocop, command) = gates[0];
    assert_eq!(rubocop, "rubocop");
    assert!(command.contains("|| bundle exec rubocop --force-exclusion \"$@\""));
    assert_eq!(
        gates[1..],
        [
            ("brakeman", "bundle exec brakeman --no-pager"),
            ("test", "bin/rails db:test:prepare test"),
        ]
    );
    assert_eq!(
        allowed(&file),
        [
            "bundle exec rubocop",
            "bundle exec brakeman",
            "bin/rails test"
        ]
    );
    assert_eq!(file["env"]["RAILS_ENV"].as_str(), Some("test"));
    let url = "postgresql:///nook-$NOOK_TASK_ID-$NOOK_PROJECT";
    assert_eq!(database_url(&file), Some(url));
    assert!(!runs_alone(&file));
    // Git has none of the files here.
    let copied = vec![".env", "config/database.yml", "config/master.key"];
    assert_eq!(file["worktree"]["copy"], Value::from(copied));
}

#[test]
fn rails_with_rspec_runs_that_after_the_schema_is_loaded() {
    let with_rspec = rails(&[
        ("Gemfile.lock", WITH_RSPEC),
        ("config/database.yml", POSTGRESQL),
        ("spec/a_spec.rb", ""),
    ]);
    let command = "bin/rails db:test:prepare spec:prepare && bundle exec rspec";
    assert_eq!(gates(&with_rspec), [("rspec", command)]);
    assert_eq!(allowed(&with_rspec), ["bundle exec rspec"]);
    assert!(database_url(&with_rspec).is_some());
    let prepared = "bundle install && bin/rails db:create db:test:prepare spec:prepare";
    assert_eq!(setup(&with_rspec), Some(prepared));

    let with_both = rails(&[
        ("Gemfile.lock", WITH_RSPEC),
        ("spec/a_spec.rb", ""),
        ("test/a_test.rb", ""),
    ]);
    let rspec = "bin/rails spec:prepare && bundle exec rspec";
    let without_a_database = [("test", "bin/rails test"), ("rspec", rspec)];
    assert_eq!(gates(&with_both), without_a_database);
    let prepared = "bundle install && bin/rails spec:prepare";
    assert_eq!(setup(&with_both), Some(prepared));
    assert!(!runs_alone(&with_both));
}

#[test]
fn the_adapter_of_the_tests_decides_how_tasks_get_along() {
    let own = |adapter| format!("{adapter}:///nook-$NOOK_TASK_ID-$NOOK_PROJECT");
    for (settings, url, alone) in [
        ("test:\n  adapter: mysql2\n", Some(own("mysql2")), false),
        ("test:\n  adapter: 'trilogy'\n", Some(own("trilogy")), false),
        // A file in the worktree, whatever the other environments use.
        (
            "a: &a\n  adapter: sqlite3\ntest:\n  <<: *a\n  database: storage/a\n\
             production:\n  adapter: postgresql\n",
            None,
            false,
        ),
        (
            "test:\n  primary:\n    adapter: sqlite3\n    database: a\n  \
             cache:\n    adapter: sqlite3\n    database: b\n",
            None,
            false,
        ),
        // DATABASE_URL cannot name these.
        (
            "a: &a\n  adapter: postgresql\ntest:\n  primary:\n    <<: *a\n    \
             database: a\n  cache:\n    <<: *a\n    database: b\n",
            None,
            true,
        ),
        (
            "test:\n  adapter: postgresql\n  url: <%= ENV['TEST_DATABASE'] %>\n",
            None,
            true,
        ),
        ("test:\n  adapter: <%= ENV['ADAPTER'] %>\n", None, true),
        ("development:\n  adapter: postgresql\n", None, true),
    ] {
        let file = rails(&[("config/database.yml", settings), ("test/a_test.rb", "")]);
        assert_eq!(database_url(&file), url.as_deref(), "{settings}");
        assert_eq!(runs_alone(&file), alone, "{settings}");
        let on_a_server = url.is_some() || alone;
        assert_eq!(needs_localhost(&file), on_a_server, "{settings}");
        let prepares = setup(&file).unwrap().contains("db:create");
        assert_eq!(prepares, url.is_some(), "{settings}");
        let teardown = file["worktree"].get("teardown");
        assert_eq!(teardown.is_some(), url.is_some(), "{settings}");
    }
}

/// Runs the teardown with a shell function in place of `bin/rails`, whose `runner` exits
/// with `code`. Returns what it was asked to do, and whether the teardown succeeded.
fn tear_down(code: u8) -> (Vec<String>, bool) {
    let file = rails(&[("config/database.yml", POSTGRESQL), ("test/a_test.rb", "")]);
    let teardown = file["worktree"]["teardown"].as_str().unwrap();
    let teardown = teardown.replace("bin/rails", "rails");
    let script = format!(
        "rails() {{ printf '%s\\0' \"$*\"; test \"$1\" != runner || return {code}; }}\n{teardown}"
    );
    let ran = std::process::Command::new("/bin/sh")
        .args(["-c", &script])
        .output()
        .unwrap();
    let asked = String::from_utf8(ran.stdout).unwrap();
    let asked = asked.split_terminator('\0').map(str::to_owned).collect();
    (asked, ran.status.success())
}

#[test]
fn the_teardown_asks_rails_for_the_name_of_the_database_before_it_drops_it() {
    let (asked, succeeded) = tear_down(0);
    assert!(succeeded);
    let [names, drop] = &asked[..] else {
        panic!("{asked:?}");
    };
    // The same name as in DATABASE_URL.
    let ours = "\"nook-#{ENV[\"NOOK_TASK_ID\"]}-#{ENV[\"NOOK_PROJECT\"]}\"";
    assert!(
        names.starts_with("runner ") && names.contains(ours),
        "{names}"
    );
    // The check comes before anything is dropped, also a database of parallel tests.
    let (before, after) = names.split_once("drop_database(name)").unwrap();
    let check = "abort \"Not only the database of the task: #{names}\" \
                 unless Rails.env.test? && names.all?(ours)\n";
    assert!(before.contains(check), "{names}");
    assert!(!after.contains("drop"), "{names}");
    assert_eq!(drop, "db:drop");

    // It has another name.
    let (asked, succeeded) = tear_down(1);
    assert!(!succeeded);
    assert_eq!(asked.len(), 1, "{asked:?}");
}

/// There is no Rails in these tests, so this holds what was decided about the names.
#[test]
fn the_teardown_drops_the_databases_of_parallel_tests_by_their_whole_name() {
    let (asked, _) = tear_down(0);
    let names = r"all.grep(/\A#{Regexp.escape(ours)}[-_]\d+\z/).each";
    assert!(asked[0].contains(names), "{asked:?}");
    // Not the database of the task, which can be gone already.
    let server = "server.merge(database: postgresql ? \"postgres\" : nil)";
    assert!(asked[0].contains(server), "{asked:?}");
}

#[test]
fn rails_with_plain_rspec_has_no_task_of_rspec_rails_to_run() {
    let lock = ("Gemfile.lock", "GEM\n  specs:\n    rspec-core (3.13.0)\n");
    let spec = ("spec/a_spec.rb", "");
    let without = rails(&[lock, spec]);
    assert_eq!(gates(&without), [("rspec", "bundle exec rspec")]);
    assert_eq!(setup(&without), Some("bundle install"));

    let with = rails(&[lock, spec, ("config/database.yml", POSTGRESQL)]);
    let command = "bin/rails db:test:prepare && bundle exec rspec";
    assert_eq!(gates(&with), [("rspec", command)]);
    let prepared = "bundle install && bin/rails db:create db:test:prepare";
    assert_eq!(setup(&with), Some(prepared));
}

#[test]
fn a_project_that_uses_standard_itself_is_checked_with_that_and_not_with_rubocop() {
    let through_another = "GEM\n  specs:\n    rubocop (1.80.0)\n    standard (1.51.0)\n\n\
                           DEPENDENCIES\n  standard-rails\n";
    let direct = "GEM\n  specs:\n    rubocop (1.80.0)\n\nDEPENDENCIES\n  standard!\n\n\
                  BUNDLED WITH\n   2.7.0\n";
    for (name, content, standard) in [
        ("Gemfile.lock", direct, true),
        ("Gemfile.lock", through_another, false),
        (
            "Gemfile",
            "gem \"rubocop\"\n  gem 'standard', require: false\n",
            true,
        ),
        ("Gemfile", "gem \"rubocop\"\n# gem \"standard\"\n", false),
        (
            "Gemfile",
            "gem \"rubocop\"\ngem \"standard-rails\"\n",
            false,
        ),
    ] {
        let file = file("ruby", &[(name, content), ("Gemfile.lock.md", "")]);
        let names: Vec<_> = gates(&file).iter().map(|(name, _)| *name).collect();
        let expected = if standard { "standard" } else { "rubocop" };
        assert_eq!(names, [expected], "{content}");
        assert_eq!(writes(&file), ["~/.cache/rubocop_cache"], "{content}");
    }
    let only_settings = file("ruby", &[("Gemfile", ""), (".standard.yml", "")]);
    assert_eq!(writes(&only_settings), ["~/.cache/rubocop_cache"]);

    let settings = [
        ("Gemfile", "gem 'rubocop'\n"),
        (".standard.yml", ""),
        (".rubocop.yml", ""),
    ];
    let file = file("ruby", &settings);
    let (name, command) = gates(&file)[0];
    assert_eq!((name, gates(&file).len()), ("standard", 1));
    assert!(command.contains("|| bundle exec standardrb --force-exclusion \"$@\""));
    assert_eq!(allowed(&file), ["bundle exec standardrb"]);
    let protected = file["protect"][0]["paths"].as_array().unwrap();
    for pattern in ["**/.standard.yml", "**/.standard_todo.yml"] {
        assert!(protected.contains(&Value::from(pattern)), "{pattern}");
    }
}

#[test]
fn database_cleaner_may_clean_the_database_of_the_task_and_no_other() {
    for (gem, adapter, allowed) in [
        ("database_cleaner", "postgresql", true),
        ("database_cleaner-core", "mysql2", true),
        ("database_cleaner-active_record", "postgresql", true),
        ("database_cleanerish", "postgresql", false),
        // There is no DATABASE_URL here.
        ("database_cleaner", "sqlite3", false),
        ("database_cleaner", "oracle", false),
    ] {
        let gemfile = format!("gem '{gem}'\n");
        let settings = format!("test:\n  adapter: {adapter}\n");
        let file = rails(&[
            ("Gemfile", &gemfile),
            ("config/database.yml", &settings),
            ("test/a_test.rb", ""),
        ]);
        let variable = "DATABASE_CLEANER_ALLOW_REMOTE_DATABASE_URL";
        let value = file.get("env").and_then(|env| env.get(variable));
        let value = value.and_then(Value::as_str);
        assert_eq!(value, allowed.then_some("true"), "{gem} with {adapter}");
    }
}

#[test]
fn a_build_of_assets_does_not_install_the_packages_again() {
    for (gemfile, skips) in [
        ("gem 'jsbundling-rails'\n", true),
        ("gem 'cssbundling-rails'\n", true),
        ("gem 'propshaft'\n", false),
    ] {
        let file = rails(&[("Gemfile", gemfile)]);
        let skip = file.get("env").and_then(|env| env.get("SKIP_YARN_INSTALL"));
        assert_eq!(
            skip.and_then(Value::as_str) == Some("1"),
            skips,
            "{gemfile}"
        );
    }
}

#[test]
fn a_project_without_a_linter_has_only_its_tests() {
    let lock = ("Gemfile.lock", "GEM\n  specs:\n    minitest (5.25.0)\n");
    let with_tests = rails(&[lock, ("test/a_test.rb", "")]);
    assert_eq!(gates(&with_tests), [("test", "bin/rails test")]);
    assert_eq!(writes(&with_tests), [""; 0]);
    let prepared = "bundle install && bin/rails test:prepare";
    assert_eq!(setup(&with_tests), Some(prepared));

    let settings = ("config/database.yml", POSTGRESQL);
    let without = rails(&[lock, settings]);
    assert_eq!(gates(&without), []);
    assert_eq!(setup(&without), Some("bundle install"));
    assert_eq!(database_url(&without), None);
}

#[test]
fn a_gem_is_tested_without_rails_and_says_in_its_gemspec_what_it_needs() {
    let gemfile = (
        "Gemfile",
        "source 'https://rubygems.org'\ngemspec\n# gem 'brakeman'\ngem 'pg_query'\n",
    );
    let gemspec = (
        "small.gemspec",
        "Gem::Specification.new do |s|\n  s.add_development_dependency \"rspec\"\n  \
         s.add_development_dependency 'rubocop-performance'\nend\n",
    );
    let with_rspec = file("ruby", &[gemfile, gemspec, ("spec/a_spec.rb", "")]);
    let names: Vec<_> = gates(&with_rspec).iter().map(|(name, _)| *name).collect();
    assert_eq!(names, ["rubocop", "rspec"]);
    assert!(!runs_alone(&with_rspec));

    let rakefile = ("Rakefile", "Rake::TestTask.new(:test)\n");
    for (gemfile, alone) in [("gem \"minitest\"\n", false), ("gem \"pg\"\n", true)] {
        let with_rake = file("ruby", &[("Gemfile", gemfile), rakefile]);
        assert_eq!(gates(&with_rake), [("test", "bundle exec rake test")]);
        assert_eq!(runs_alone(&with_rake), alone, "{gemfile}");
    }

    // Without tests there is nothing that could disturb another task.
    assert!(!runs_alone(&file("ruby", &[("Gemfile", "gem \"pg\"\n")])));
}

#[test]
fn a_gem_that_extends_rails_is_tested_as_a_gem() {
    // It has bin/rails, and only the application of its tests has config/application.rb.
    let engine = file(
        "ruby",
        &[
            ("Gemfile", "gemspec\n"),
            ("Rakefile", "Rake::TestTask.new(:test)\n"),
            ("bin/rails", ""),
            ("test/dummy/config/application.rb", ""),
        ],
    );
    assert_eq!(gates(&engine), [("test", "bundle exec rake test")]);
}

#[test]
fn rspec_runs_only_if_it_is_installed_and_has_specs() {
    let gem = ("Gemfile", "gem 'rspec'\n");
    let specs = ("spec/a_spec.rb", "");
    let without_specs = file("ruby", &[gem]);
    assert_eq!(gates(&without_specs), []);
    // Minitest can have its tests in spec/ too.
    let without_the_gem = file("ruby", &[("Gemfile", "gem 'minitest'\n"), specs]);
    assert_eq!(gates(&without_the_gem), []);
    let with_both = file("ruby", &[gem, specs]);
    assert_eq!(gates(&with_both), [("rspec", "bundle exec rspec")]);
}

/// How the gate for mutants ends, and what it prints, where `git` ends with `found` and
/// `bundle` with `killed`.
fn run_mutants(found: u8, killed: u8) -> (Option<i32>, String) {
    let gate: Table = super::MUTANTS.parse().unwrap();
    let gate = &gate["gate"][0];
    assert_eq!(gate["on_fail"].as_str(), Some("review"));
    let programs = format!(
        "git() {{ echo \"$*\" | tr ' ' '-'; return {found}; }}\n\
         bundle() {{ echo \"$@\"; return {killed}; }}"
    );
    let command = format!("{programs}\n{}", gate["command"].as_str().unwrap());
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", &command])
        .output()
        .unwrap();
    let printed = String::from_utf8(output.stdout).unwrap();
    (output.status.code(), printed)
}

#[test]
fn the_gate_for_mutants_starts_where_the_task_did_and_fails_if_one_survives() {
    let run = "exec mutant run --since merge-base-main-HEAD\n";
    assert_eq!(run_mutants(0, 0), (Some(0), run.to_owned()));
    assert_eq!(run_mutants(0, 1), (Some(1), run.to_owned()));
    assert_eq!(run_mutants(1, 0), (Some(1), String::new()));
}

#[test]
fn the_gate_for_mutants_says_that_mutant_needs_a_license() {
    let comment = super::MUTANTS.replace("\n# ", " ");
    assert!(comment.contains("free only for open source projects"));
    assert!(comment.contains("needs a commercial license"));
}

#[test]
fn someone_can_name_the_kind_before_there_is_a_project() {
    let file = file("ruby", &[]);
    assert_eq!(setup(&file), None);
    assert_eq!(gates(&file), []);
}
