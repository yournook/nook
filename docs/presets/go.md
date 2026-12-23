# Go

If the top directory of a repository has a `go.mod`, `nook init` writes a `nook.toml` for Go. `nook init --preset go` does so without asking.

## Setup and gates

`go mod download` prepares each worktree. All worktrees use the module cache and the build cache of your user.

The agent runs in [a sandbox](../terminal-ui/agents.md#the-sandbox), whose commands cannot write in your home folder. The build cache is there, so let them write to the directory that `go env GOCACHE` prints, with `allowWrite` as described there. The gates run outside of the sandbox and need nothing.

| Gate | Command |
|---|---|
| `fmt` | `gofmt -l` on the `.go` files that the task changed, see below |
| `vet` | `go vet ./...` |
| `test` | `go test ./...` |

The gate `fmt` checks only the `.go` files that the task added or changed. Versions of `gofmt` format some code differently, so it can list files of your project that no task touched, and every task would fail. A task that changes such a file has to format it.

```sh
changes=$(git -c core.quotePath=false apply --allow-empty --whitespace=nowarn --numstat "$NOOK_DIFF") || exit 1
files=$(printf '%s\n' "$changes" | cut -f3- | while IFS= read -r file; do
  case $file in (*.go) if test -f "$file"; then gofmt -l "./$file" || exit 1; fi ;; esac
done) || exit 1
echo "$files"
test -z "$files"
```

`git apply --numstat` reads the names of the files from the diff of the task and changes nothing. `gofmt -l` exits with code 0 even if it lists files. The gate therefore looks at the list. It prints the names, and it also fails if `gofmt` cannot read a file.

- `./...` covers only the module in the top directory. For another module of the repository, add a gate such as `cd tools && go test ./...`.

## Files that need a person

| Files | Rule |
|---|---|
| `.golangci.*` and `staticcheck.conf` | Protected |
| `*_test.go` and everything in `testdata` | Protected, but a task may add new ones |
| `go.mod`, `go.sum`, `go.work`, `go.work.sum`, `vendor`, `migrations`, and the settings of CI | High risk |

No gate runs `golangci-lint`. If your project uses it, add a gate with `golangci-lint run`.
