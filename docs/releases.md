# Make a release

For the tag of a version, [a workflow](../.github/workflows/release.yml) builds `nook`, tries the files, and puts them into a draft on GitHub. It publishes nothing. You look at the draft and publish it.

## Prepare the version

Do this in one pull request, and merge it.

1. Choose the version. Before 1.0, raise the second number if something works differently than before or was added, and the third if the release only repairs something.
2. Set `version` in [Cargo.toml](../Cargo.toml), and run `cargo check`, which updates `Cargo.lock`. The first release is `0.1.0`, which is there already.
3. [Raise the versions of the formats](#raise-the-versions-of-the-formats) if they changed.

### Raise the versions of the formats

`VERSION` in [store.rs](../crates/nook-core/src/records/store.rs) is the version of the database, and `PROTOCOL_VERSION` in [protocol.rs](../crates/nook-protocol/src/protocol.rs) that of the messages between `nook` and its daemon. An older `nook` refuses what has a higher version, instead of failing at something that it does not know. A `nook` also refuses a database with a lower `VERSION`, because it reads only its own and cannot convert one. So after a raise, everybody [starts again without the old tasks](terminal-ui/projects.md).

Only a release raises them. If each pull request did, all open ones would conflict. So look at what changed since the last release, here `v0.1.0`:

```sh
git diff v0.1.0 -- crates/nook-core/src/records/store/ crates/nook-protocol/tests/golden/protocol/
```

| What changed | What to raise, by one |
| --- | --- |
| A table in `store/*.sql` | `VERSION` |
| An event in the golden files: a new kind, a new field, or a new value, such as a state, a signal, or a kind of agent | `VERSION` and `PROTOCOL_VERSION` |
| Another message in the golden files | `PROTOCOL_VERSION` |

If nothing of this changed, leave both as they are. Raise each one once, however much changed. Then write the golden files again, because two messages contain `PROTOCOL_VERSION`:

```sh
UPDATE_GOLDEN=1 cargo test -p nook-protocol --lib protocol::
```

For `0.1.0`, `PROTOCOL_VERSION` has been raised for everything up to #464. `VERSION` is 59, since Nook reads only databases of its own version. Raise them again only if a format changed after that and you want to tell builds from `main` apart.

## Try the workflow

Push the commit to a branch whose name begins with `release-test/`:

```sh
git push origin HEAD:refs/heads/release-test/1
```

This also works for a branch that is not merged, because GitHub runs the workflow as it is in the pushed commit. The run does the same as for a tag, but the draft is called `test-v<version>-<number of the run>` and is marked as a pre-release. Nobody but you and others with write access can see it. Delete the draft and the branch afterwards:

```sh
gh release delete test-v0.1.0-123456 --yes
git push origin --delete release-test/1
```

## Make the draft

1. Check that CI passed for the commit on `main` that you want to release, including the last nightly run, which tests `main` on macOS.
2. Tag that commit, and push the tag. The tag is a `v` and the version in `Cargo.toml`. The workflow refuses any other.

   ```sh
   git tag v0.1.0
   git push origin v0.1.0
   ```

3. Wait for the workflow "Release". If a job failed for a reason outside of the repository, run the failed jobs again. If there is a draft already, delete it first.

## Check the draft

1. The draft has seven files: four archives, `install.sh`, `nook.rb`, and `SHA256SUMS`. Each archive contains `nook`, `LICENSE`, and `THIRD-PARTY-LICENSES.txt`, which begins with the C code, such as SQLite.
2. Edit the notes. The workflow writes the subject of each commit since the last release, without merges. Take out what a user does not notice, join what belongs together, and begin with what somebody has to do after the update. If `VERSION` was raised, say that this `nook` cannot read the tasks of an older one, nor the other way round, and [what to do](terminal-ui/projects.md). For the first release, write the notes yourself.
3. Install from the files of the draft on your own machine, and run a task:

   ```sh
   gh release download v0.1.0 --dir /tmp/nook-draft
   NOOK_DOWNLOAD_URL=file:///tmp/nook-draft sh /tmp/nook-draft/install.sh
   nook --version
   ```

If something is wrong, delete the draft and the tag, repair it on `main`, and begin again. After a release is published, never change its files or its tag. Make a new version instead.

## Publish

1. Publish the draft on GitHub as the latest release. From then on, [the command to install Nook](install.md) and `nook self update` get it. An installed `nook` reads the version of the latest release from its `nook.rb`, so every release needs this file.
2. Copy `nook.rb` from the release to `Formula/nook.rb` in the repository for the formula, which Homebrew calls a tap. Its version and checksums are filled in from the files of the release. Then `brew install <owner>/<tap>/nook` works. The template is [scripts/nook.rb](../scripts/nook.rb).
3. After the first release, take the note at the top of [Install Nook](install.md) out.

## When a new license appears

`THIRD-PARTY-LICENSES.txt` has the licenses of everything that is built into `nook`. The workflow makes it from `Cargo.lock` with [cargo-about](https://github.com/EmbarkStudios/cargo-about) and [scripts/licenses.py](../scripts/licenses.py), before it builds anything. If the job "Collect the licenses" fails, its log says which of these it is:

- **A library has a license that nobody has agreed to.** cargo-about names both. Read the license, and find out what it asks of a program that contains the library.
  - If it only asks for its text to go with each copy, like MIT and BSD, add its [SPDX name](https://spdx.org/licenses/) to `accepted` in [scripts/about.toml](../scripts/about.toml), and say in the pull request why that is fine.
  - If it asks for more, such as the source code of the whole program, like the GPL, or if you are not sure, do not add it. Use another library.
- **A crate contains C code that `scripts/licenses.py` does not name.** cargo-about knows only the license of the crate. Look in the crate for the C code and its license, and add them to `C_CODE` in the script.

The script does not notice if a crate that is in `C_CODE` already gets other C code. So look for it when you update one of them.

A note in the log that there is no file with a license does not stop the workflow. It names libraries that do not contain the text of their license. The file then has the usual text, and the authors if the library names them.

To try a change on your own machine, install the version of cargo-about that [the workflow](../.github/workflows/release.yml) names. The first argument is the file with the license of musl. Any other text does for a try:

```sh
cargo install cargo-about@0.8.2 --locked --all-features
python3 scripts/licenses.py LICENSE target/THIRD-PARTY-LICENSES.txt
```

## Update an action

The workflow names each action by its commit, because a tag can be moved to other code. To update one, look up the commit of the new version, and write the version behind it as a comment:

```sh
gh api repos/actions/checkout/commits/v5.0.0 --jq .sha
```
