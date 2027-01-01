# The databases of the releases

Each `<version>.sql` is a database as a release of nook wrote it, with tasks in every state. The number is its `PRAGMA user_version`. `<version>.json.txt` is what `nook status --json` says about these tasks.

A test gives each database to the daemon of today, which converts it, and compares what `nook status --json` says then. So never change a `.sql` file. The `.json.txt` may change when `docs/status-json.md` does, with `UPDATE_GOLDEN=1`, but a task must not lose anything.

| File | Written by |
| --- | --- |
| `60.sql` | nook 0.1.0 for macOS on Apple silicon, as it was published: `gh release download v0.1.0 -R yournook/nook` |

`60.json.txt` is the same for nook 0.1.0 itself and for the code that first had this test.

## Add one

Do this in the pull request that raises `VERSION`, with a build of it:

```sh
cargo build -p nook-cli
crates/nook-cli/tests/fixtures/releases/make.sh target/debug/nook >61.sql
mv 61.sql crates/nook-cli/tests/fixtures/releases/
UPDATE_GOLDEN=1 cargo test -p nook-cli --test all -- status::the_tasks_of_each_release
```

`make.sh` has a home directory of its own in `/tmp/nook-release`, where its agents and GitHub are scripts. It writes `{home}` for that directory and replaces the ID of the boot. Look through the file before you commit it: there must be no path of your machine in it, no name, and no address.
