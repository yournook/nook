# Ruby

If the top directory of a repository has a `Gemfile`, `nook init` writes a `nook.toml` for Ruby. `nook init --preset ruby` does so without asking. Rails needs no preset of its own: nook recognizes it by `bin/rails` and `config/application.rb`.

## Setup

`bundle install` prepares each worktree. All worktrees use the gems of your user.

If a Rails application has tests, the setup then prepares it for them, because the agent runs tests before any gate does. This step comes after the setup of every other kind, such as `npm ci` for JavaScript:

| If the project has | Command |
|---|---|
| RSpec with `rspec-rails` | `bin/rails spec:prepare` |
| `test/` | `bin/rails test:prepare` |

If each task has its own database, the command is `bin/rails db:create db:test:prepare` followed by the Rails task from the table. These Rails tasks also build assets, for example with jsbundling-rails. `rspec`, and `bin/rails test` with files, do not do that themselves.

If the project has `jsbundling-rails` or `cssbundling-rails`, the `nook.toml` sets `SKIP_YARN_INSTALL = "1"` in `[env]`, which also applies to npm and the other package managers. Without it, each build installs the packages again and can rewrite the lock file in Git. If you use only `--preset ruby`, add the install command to `setup` yourself.

- Commit a `Gemfile.lock` that includes your platform, or let Git ignore the file. Otherwise `bundle install` changes the file, and the change becomes part of every task. If the project has no `Gemfile.lock`, the one that `bundle install` creates [is left out of the change](../task-model.md#what-the-setup-made).
- Each worktree gets a copy of `.env`, `.env.local`, `.env.test`, `.env.test.local`, `config/database.yml`, `config/master.key`, and the keys for `development` and `test` in `config/credentials`, if they exist when you run `nook init` and Git does not have them. `nook init` names them before it writes the file. The agent can read the copies.
- `reclaim` lists `tmp/cache`, so nook [removes it](../security-model.md#what-nook-protects) from the worktree of a task that nobody has continued for a while. The setup runs again before the next run.

## Gates

A project gets gates only for what it has. nook looks for the gems in the `Gemfile.lock`, or in the `Gemfile` and the gemspec if there is none.

| Gate | If the project has | Command |
|---|---|---|
| `standard` | A `.standard.yml`, or `standard` in your own dependencies | `bundle exec standardrb --force-exclusion` with the Ruby files that the task changed |
| `rubocop` | The gem `rubocop` or an extension of it, and no `standard` | `bundle exec rubocop --force-exclusion` with the Ruby files that the task changed |
| `brakeman` | The gem `brakeman` | `bundle exec brakeman --no-pager` |
| `test` | Rails and `test/` | `bin/rails db:test:prepare test` |
| `test` | No Rails, and a `TestTask` in the `Rakefile` | `bundle exec rake test` |
| `rspec` | RSpec and `spec/` | `bundle exec rspec`, in Rails after `bin/rails db:test:prepare`, and with `rspec-rails` after `bin/rails db:test:prepare spec:prepare` |

- Rails without a `config/database.yml` gets the same gates without `db:test:prepare`.
- Standard uses RuboCop, but with its own style, so a project with Standard gets no gate `rubocop`.
- The gates `rubocop` and `standard` skip files that no task touched, because another version may find problems in them. A task that changes such a file has to correct it.
- Brakeman checks the whole application. If it already reports warnings on your default branch, every task fails. Put those warnings into `config/brakeman.ignore` first.
- The agent may run the commands of the gates, but not `bin/rails db:migrate`. To let it write migrations and update the schema, add `"Bash(bin/rails db:migrate *)"` to `args`.

### Mutation testing

The file contains a commented-out gate with [mutant](https://github.com/mbj/mutant). It changes the Ruby code that differs from the branch `main`, and tells you whether a test notices. mutant is free only for open source projects. Any other project needs a commercial license. To use it:

1. Add mutant and its integration for RSpec or Minitest to the `Gemfile`.
2. Write its settings into `.mutant.yml`: how to load your code, which classes to change, and which kind of license you use.
3. Remove the `#` signs. If your tasks start from a branch other than `main`, name that one in the command.

## The test database

Tasks run at the same time. If their tests use the same database on a server, they change and delete each other's rows. The adapter for `test` in `config/database.yml` determines what the `nook.toml` does about that:

| Adapter | In the `nook.toml` |
|---|---|
| `postgresql`, `mysql2`, `trilogy` | A database for each task, through `[env]` |
| `sqlite3` | Nothing, because the database is a file in the worktree |
| Another one, several databases, or a `url` | `max_parallel = 1` |

```toml
[env]
RAILS_ENV = "test"
DATABASE_URL = "postgresql:///nook-$NOOK_TASK_ID-$NOOK_PROJECT"
```

If the project also has DatabaseCleaner, the `[env]` sets `DATABASE_CLEANER_ALLOW_REMOTE_DATABASE_URL = "true"`. DatabaseCleaner refuses a `DATABASE_URL` that does not name a local host, and this one names none.

Rails takes only the adapter and the name of the database from this `DATABASE_URL`. The host, the user, and the password still come from `config/database.yml`. The setup creates the database, and the agent and the gates use it.

When the task is dropped, merged, or cleaned, the `teardown` in the `nook.toml` runs `bin/rails db:drop`, and then nook removes the worktree. The command first asks Rails which databases it would drop. The name of each has to be `nook-`, the number of the task, `-`, and the name of the project. If one has another name, or if Rails does not run in `test`, the command drops nothing and fails.

- **If the teardown fails or takes longer than `teardown_timeout`,** which is 2 minutes unless you set it, the worktree is removed anyway. The reason of the task says so, and so does the output of a drop or a clean. `nook task log <task-id> teardown` shows why. In that case, delete the database yourself, for example with `dropdb` on PostgreSQL.
- **Tests that run in parallel have more databases.** Rails gives each process of `parallelize` its own, such as `nook-5-shop_0`, or `nook-5-shop-0` in older versions. `db:drop` does not know about these, so the `teardown` asks the server for them and drops them first, however many there are. For the project `shop`, task 5 also drops `nook-5-shop_3`, even if that belongs to task 5 of a project called `shop_3`.
- **An older `nook.toml` has no `teardown`, or one that leaves the databases of parallel tests.** Copy the `teardown` from a new one, which `nook init` writes in a clone without a `nook.toml`.

Ports are shared too. If your tests listen on a fixed port, for example with `Capybara.server_port = 7654` for system specs, nook cannot know that, and the gates of two tasks fail when they run at the same time. Add `exclusive = true` to that gate:

```toml
[[gate]]
name = "rspec"
command = "bin/rails db:test:prepare spec:prepare && bundle exec rspec"
timeout = "30m"
exclusive = true
```

At most one exclusive gate runs at a time, even among the tasks of one project, and the others wait. This covers [only the gates](../terminal-ui/gates.md#exclusive-gates). If an agent runs these tests while another task runs them, they can still fail, unless you set `max_parallel = 1`.

Other servers, such as Redis, are still shared. If your tests write to one, put `$NOOK_TASK_ID` into its settings as well, or set `max_parallel = 1`.

## What the agent can open

The agent runs in [a sandbox](../terminal-ui/agents.md#open-what-your-tools-need). The `nook.toml` opens in it what the gates need:

| If the project has | In the `[[agent]]` |
|---|---|
| A database for each task or `max_parallel = 1`, as the table above says | `sandbox_localhost = true` |
| RuboCop or Standard | `sandbox_write = ["~/.cache/rubocop_cache"]`, where RuboCop keeps its results |

- With `sandbox_localhost`, the agent can reach every database on your machine, including the one for development.
- If your server listens on a socket other than `/tmp/.s.PGSQL.5432` or `/tmp/mysql.sock`, set `host: localhost` in `config/database.yml`, or [open that socket](../terminal-ui/agents.md#open-what-your-tools-need).
- Tests that use a browser, or that use a server without Rails, need `sandbox_localhost = true` as well. Add it yourself.
- Codex cannot open a database, so a Codex agent cannot run such tests.

## Files that need a person

| Files | Rule |
|---|---|
| `.rubocop.yml`, `.rubocop_todo.yml`, `.standard.yml`, `.standard_todo.yml`, `.rspec`, `config/brakeman.ignore`, `config/brakeman.yml`, `.mutant.yml`, `mutant.yml`, and `config/mutant.yml` | Protected |
| `spec_helper.rb`, `rails_helper.rb`, `test_helper.rb`, and everything in `__snapshots__`, `cassettes`, and `fixtures` | Protected, but a task may add new ones |
| `Gemfile`, `Gemfile.lock`, gemspecs, `Rakefile`, `*.rake`, `bin/rails`, `bin/rake`, `db/migrate`, `db/*_migrate`, and the settings of CI | High risk |

The test files are not protected, because nook compares the tests in them. It knows those of RSpec, Minitest, Rails, and test-unit. A task that [weakens a test](../security-model.md#what-nook-protects) needs a person. A task that only adds or renames tests does not. For what this check misses, see weak tests in [the security model](../security-model.md#what-nook-does-not-protect-against). For example, nook does not look for a test's assertions in shared examples or helpers. To see every changed file in `spec`, including the shared examples and helpers in `spec/support`, add this rule:

```toml
[[protect]]
paths = ["spec/**"]
reason = "Tests"
added = false
```

If a repository is of several kinds, such as Ruby and JavaScript, a rule that they share, such as the one for CI, is written only once.
