# Make a release

When you push the tag of a version, [a workflow](../.github/workflows/release.yml) builds `nook`, tries the files, and puts them into a draft on GitHub. It publishes nothing: you check the draft and publish it yourself.

Only this workflow marks what it builds as a release, with the environment variable `NOOK_RELEASE`. Any other build is one [for developers](develop-nook-with-nook.md#try-a-build), which does not open `~/.nook` by itself. So never set the variable anywhere else. The workflow checks that each program it has built is marked, and a test that only the workflow sets it. For the app, [bundle.sh](../gui/apps/desktop/bundle.sh) also writes `NookRelease` into its `Info.plist`, because `nook self update --app` replaces only such an app.

## Prepare the version

Do this in one pull request, and merge it.

1. Choose the version. Raise the third number, also if something was added or works differently than before. The second number is for a milestone, such as the first release of the apps.
2. Set it in the three places that have it, because the terminal and the apps are released as one. A test fails if they differ.
   - `version` in [Cargo.toml](../Cargo.toml) and in [gui/Cargo.toml](../gui/Cargo.toml). Then run `cargo check` in both directories, which updates both `Cargo.lock`.
   - `MARKETING_VERSION` in [project.pbxproj](../gui/apps/ios/Nook.xcodeproj/project.pbxproj), twice.
3. [Raise the versions of the formats](#raise-the-versions-of-the-formats) if they changed.

### Raise the versions of the formats

`VERSION` in [store.rs](../crates/nook-core/src/records/store.rs) is the version of the database, and `PROTOCOL_VERSION` in [protocol.rs](../crates/nook-protocol/src/protocol.rs) is the version of the messages between `nook` and its daemon. An older `nook` refuses anything with a higher version, instead of failing on something it doesn't know. After an update, the daemon [converts](../crates/nook-core/src/records/store/convert.rs) a database with a lower `VERSION`, so nobody loses a task. It refuses one from before `0.1.0`.

Only a release raises them. If each pull request did, all the open ones would conflict. So check what has changed since the last release, such as `v0.1.0`:

```sh
git diff v0.1.0 -- crates/nook-core/src/records/store/ crates/nook-protocol/tests/golden/protocol/
```

| What changed | What to raise, by one |
| --- | --- |
| A table in `store/*.sql` | `VERSION` |
| An event in the golden files: a new kind, a new field, or a new value, such as a state, a signal, or a kind of agent | `VERSION` and `PROTOCOL_VERSION` |
| Another message in the golden files | `PROTOCOL_VERSION` |

If none of this changed, leave both as they are. Raise each one only once, however much changed.

If you raised `VERSION`:

1. Add a step to `EACH` in [convert.rs](../crates/nook-core/src/records/store/convert.rs). It changes the tables of the last release into those of this one. Without it, nook doesn't compile. If only events changed, the step does nothing.
2. Add [a database of this version](../crates/nook-cli/tests/fixtures/releases/README.md) for the tests. The next releases convert it too, and compare what `nook status --json` says about its tasks.

If you raised `PROTOCOL_VERSION`, write the golden files again, because two messages contain it. This also adds the events of this version in `tests/golden/events`, which every later version has to read:

```sh
UPDATE_GOLDEN=1 cargo test -p nook-protocol --lib protocol::
```

| Release | `VERSION` | `PROTOCOL_VERSION` |
| --- | --- | --- |
| `0.1.0` | 60 | 80 |
| `0.1.1` | 60 | 81 |
| `0.1.2` | 60 | 82 |

### Change an event

No step changes the events of a task: what happened stays as it was written. So every version reads what the ones before it wrote, and a test fails if it can't:

- **A new field** needs `#[serde(default)]`. The default means that an older nook did not say.
- **A new name** of a kind, a field, or a value needs the one from before as `#[serde(alias = "…")]`. A query for a kind, such as `events_of_kind`, has to ask for both.
- **A kind that nook no longer writes** stays in `Event`.

## Try the workflow

Push the commit to a branch whose name begins with `release-test/`:

```sh
git push origin HEAD:refs/heads/release-test/1
```

This also works for a branch that isn't merged, because GitHub runs the workflow as it is in the pushed commit. The run does the same as for a tag, except that the draft is called `test-v<version>-<number of the run>` and is marked as a pre-release. Only people with write access, including you, can see it. Delete the draft and the branch afterwards:

```sh
gh release delete test-v0.1.0-123456 --yes
git push origin --delete release-test/1
```

## Make the draft

1. Check that CI passed for the commit on `main` that you want to release, including the last nightly run, which tests `main` on macOS.
2. Tag that commit, and push the tag. The tag is a `v` followed by the version in `Cargo.toml`. The workflow refuses any other tag.

   ```sh
   git tag v0.1.0
   git push origin v0.1.0
   ```

3. Wait for the workflow "Release". If a job failed for a reason outside the repository, run the failed jobs again. If there is already a draft, delete it first.

## Check the draft

1. The draft has eight files: three archives of `nook`, the archive of the app, the disk image of the app, `install.sh`, `nook.rb`, and `SHA256SUMS`. Each archive of `nook` contains `nook`, `LICENSE`, and `THIRD-PARTY-LICENSES.txt`, which begins with the C code, such as SQLite. `nook-app-aarch64-apple-darwin.tar.gz` contains only `nook.app`, which has its own two files with licenses in `Contents/Resources`. `nook-app-aarch64-apple-darwin.dmg` has the same app beside a link to `Applications`.
2. Edit the notes. The workflow writes the subject of each commit since the last release, without merges. Take out what users won't notice, combine what belongs together, and begin with anything people have to do after the update. If `VERSION` was raised, say that an older `nook` can't read the tasks after the update, and [how to go back](install.md#go-back). For the first release, write the notes yourself.
3. Install from the files of the draft on your own machine, and run a task:

   ```sh
   gh release download v0.1.0 --dir /tmp/nook-draft
   NOOK_DOWNLOAD_URL=file:///tmp/nook-draft sh /tmp/nook-draft/install.sh
   nook --version
   ```

   The workflow has already gone the way of a new user on each system with [scripts/try-release.sh](../scripts/try-release.sh): install, one task with a script as its agent, and remove. On macOS, it also unpacks the app and checks that `nook` takes it for the app of this release, but doesn't open it. Another job has opened the disk image and checked the version and the signature of the app in it. The script also tries an update and the way back if you give it the files of a later version, on macOS with the app. To get some, raise `version` in `Cargo.toml`, `gui/Cargo.toml`, and both `Cargo.lock` on a branch `release-test/...` only, and [try the workflow](#try-the-workflow) with it. `VERSION` of the database has to be the same in both, or the script can't go back:

   ```sh
   scripts/try-release.sh /tmp/nook-draft /tmp/nook-newer
   ```

If something is wrong, delete the draft and the tag, fix the problem on `main`, and start again. Once a release is published, never change its files or its tag. Make a new version instead.

## Publish

Publish the draft on GitHub as the latest release. From then on, [the command to install nook](install.md) and `nook self update` download it. An installed `nook` reads the version of the latest release from its `nook.rb`, so every release needs this file.

## When a new license appears

`THIRD-PARTY-LICENSES.txt` has the licenses of everything built into `nook`, and the one in the app those of the app. Before it builds anything, the workflow generates both files from the two `Cargo.lock` with [cargo-about](https://github.com/EmbarkStudios/cargo-about) and [scripts/licenses.py](../scripts/licenses.py). If the job "Collect the licenses" fails, its log says which of these is the reason:

- **A library has a license that nobody has agreed to.** cargo-about names both. Read the license, and find out what it requires of a program that contains the library.
  - If it only requires its text to be included with each copy, like MIT and BSD, add its [SPDX name](https://spdx.org/licenses/) to `accepted` in [scripts/about.toml](../scripts/about.toml), and say in the pull request why that is fine.
  - If it requires more, such as the source code of the whole program, like the GPL, or if you aren't sure, don't add it. Use another library.
- **A crate contains C code that `scripts/licenses.py` does not name.** cargo-about knows only the license of the crate. Look in the crate for the C code and its license, and add them to `C_CODE` in the script.

The script doesn't notice when a crate that is already in `C_CODE` gets other C code. So check for that when you update one of these crates.

The log can also have a note that there is no file with a license. This doesn't stop the workflow. The note names libraries that don't contain the text of their license. `THIRD-PARTY-LICENSES.txt` then has the usual text of that license, and the authors if the library names them.

To try a change on your own machine, install the version of cargo-about that [the workflow](../.github/workflows/release.yml) names. After `nook` comes the file with the license of musl. For a test, any other text will do:

```sh
cargo install cargo-about@0.8.2 --locked --all-features
python3 scripts/licenses.py nook LICENSE target/THIRD-PARTY-LICENSES.txt
python3 scripts/licenses.py app target/app/THIRD-PARTY-LICENSES.txt
```

## Update an action

The workflow names each action by its commit, because a tag can be moved to other code. To update an action, look up the commit of the new version, and add the version after it as a comment:

```sh
gh api repos/actions/checkout/commits/v5.0.0 --jq .sha
```
