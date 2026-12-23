# Go

If the top directory of a repository has a `go.mod`, `nook init` writes a `nook.toml` for Go. `nook init --preset go` does so without asking.

## Setup and gates

`go mod download` prepares each worktree. All worktrees use the module cache and the build cache of your user.

| Gate | Command |
|---|---|
| `fmt` | `files=$(gofmt -l .) && echo "$files" && test -z "$files"` |
| `vet` | `go vet ./...` |
| `test` | `go test ./...` |

- `gofmt -l` exits with code 0 even if it lists files. The gate `fmt` therefore looks at the list. It prints the names, and it also fails if `gofmt` cannot read a file.
- `gofmt -l .` also lists files in `vendor` and `testdata`. If yours are not formatted, name the directories to check, such as `gofmt -l cmd internal`.
- `./...` covers only the module in the top directory. For another module of the repository, add a gate such as `cd tools && go test ./...`.

## Files that need a person

| Files | Rule |
|---|---|
| `.golangci.*` and `staticcheck.conf` | Protected |
| `*_test.go` and everything in `testdata` | Protected, but a task may add new ones |
| `go.mod`, `go.sum`, `go.work`, `go.work.sum`, `vendor`, `migrations`, and the settings of CI | High risk |

No gate runs `golangci-lint`. If your project uses it, add a gate with `golangci-lint run`.
