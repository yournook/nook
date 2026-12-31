# Go

If the top directory of a repository has a `go.mod`, `nook init` writes a `nook.toml` for Go. `nook init --preset go` does so without asking.

## Setup and gates

`go mod download` prepares each worktree. All worktrees use the module cache and the build cache of your user.

The agent runs in [a sandbox](../terminal-ui/agents.md#the-sandbox) in which commands cannot write to your home folder. Go builds nothing without its build cache, which is in that folder. So `sandbox_write` in the `nook.toml` opens `~/Library/Caches/go-build` and `~/.cache/go-build`, the locations of the cache on macOS and on Linux. If `go env GOCACHE` prints another directory, put that one there. The gates run outside of the sandbox and use the same cache.

- The module cache stays closed. If the agent adds a dependency, `go mod download` fails for it.
- If your tests start a server, such as one from `httptest`, set `sandbox_localhost = true`. Otherwise they fail when the agent runs them. Codex does not start with that key, so a Codex agent cannot run such tests.

| Gate | Command |
|---|---|
| `fmt` | `gofmt -l` on the `.go` files that the task changed, see below |
| `vet` | `go vet ./...` |
| `test` | `go test ./...` |

The gate `fmt` checks only the `.go` files that the task added or changed. Different versions of `gofmt` format some code differently, so it can list files of your project that no task touched. If the gate checked those too, every task would fail. A task that changes such a file has to format it.

```sh
changes=$(git -c core.quotePath=false apply --allow-empty --whitespace=nowarn --numstat "$NOOK_DIFF") || exit 1
files=$(printf '%s\n' "$changes" | cut -f3- | while IFS= read -r file; do
  case $file in (*.go) if test -f "$file"; then gofmt -l "./$file" || exit 1; fi ;; esac
done) || exit 1
echo "$files"
test -z "$files"
```

`git apply --numstat` reads the names of the files from the diff of the task and changes nothing. `gofmt -l` exits with code 0 even if it lists files, so the gate looks at the list. It prints the names, and it also fails if `gofmt` cannot read a file.

- `./...` covers only the module in the top directory. For another module of the repository, add a gate such as `cd tools && go test ./...`.
- The file contains a commented-out gate for mutation testing with [gremlins](https://gremlins.dev). It changes the Go code of the task and tells you whether a test notices. To use it, install gremlins, remove the `#` signs, and replace `main` if your tasks start from another branch.

## Files that need a person

| Files | Rule |
|---|---|
| `.golangci.*` and `staticcheck.conf` | Protected |
| Everything in `testdata` | Protected, but a task may add new files |
| `go.mod`, `go.sum`, `go.work`, `go.work.sum`, `vendor`, `migrations`, and the settings of CI | High risk |

The `*_test.go` files are not protected, because nook compares the tests in them, including those of testify, Ginkgo, and Gomega. A task that [weakens or focuses a test](../security-model.md#what-nook-protects) needs a person. A task that only adds or renames tests does not. For what this check misses, see weak tests in [the security model](../security-model.md#what-nook-does-not-protect-against). To see every changed test file, add a `[[protect]]` rule for `**/*_test.go` with `added = false`.

No gate runs `golangci-lint`. If your project uses it, add a gate with `golangci-lint run`.
