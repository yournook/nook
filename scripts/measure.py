#!/usr/bin/env python3
"""Measures the size and the speed of Nook, so that two commits can be compared.

    scripts/measure.py [--runs N] [--nook FILE] [--diff FILE] [--json FILE] [GROUP ...]

It measures the commit that is checked out, not uncommitted changes, and prints the
median and the range of the runs. Without a GROUP it runs all but `mutants` and `ci`:

    size      Lines and tokens of Rust, apart for the code and for the tests
    build     Clean builds, builds after a change of one line in nook-core, and clippy
    test      The tests of the workspace
    parallel  Building and testing 3 copies at the same time, once
    commands  The commands of the CLI, the first drawing of the terminal UI, and how long
              a new task takes to show on the board
    tasks     From `nook run` to the agent, to the verdict, and to the pull request
    memory    The daemon and the terminal UI: idle, with 50 tasks, while 3 agents write a
              lot of output, and after 300 tasks
    mutants   scripts/mutants.sh on the diff in --diff, which has to end at this commit
    ci        The last runs of CI for pull requests, from GitHub

Needs Python 3.9, git, and cargo. `mutants` needs what scripts/mutants.sh needs, and `ci`
needs `gh`. Nook runs with a HOME of its own, a fake agent, and a fake GitHub, so nothing
leaves the machine and ~/.nook is not touched. Close other programs first: they make
everything slower.

What the numbers mean:
- cpu is the user and system time of a command with everything that it waited for.
- rss is the resident memory. That of a build or a test is the largest single process.
  It counts the pages of the program itself, which `footprint` (only on macOS) leaves out.
"""

import argparse
import fcntl
import json
import os
import platform
import pty
import re
import select
import shutil
import signal
import statistics
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
MAC = sys.platform == "darwin"
DEFAULT = ["size", "build", "test", "parallel", "commands", "tasks", "memory"]
GROUPS = [*DEFAULT, "mutants", "ci"]
# These hold only what tests use.
TEST_CRATES = {"nook-test-support", "nook-platform-experiments"}

results = {}


def report(name, values, unit):
    """Prints and keeps the median of `values`."""
    values = [round(value, 3) for value in values]
    middle = round(statistics.median(values), 3)
    results[name] = {"median": middle, "unit": unit, "runs": values}
    spread = f"  ({min(values):g} to {max(values):g}, {len(values)} runs)" if len(values) > 1 else ""
    print(f"  {name:<58} {middle:>10g} {unit}{spread}", flush=True)


# Size

TOKEN = re.compile(
    r"""(?P<space>\s+|//[^\n]*)
      | (?P<block>/\*)
      | (?P<text>(?:b|c)?r(?P<hashes>\#*)".*?"(?P=hashes)
               | (?:b|c)?"(?:[^"\\]|\\.)*"
               | b?'(?:[^'\\\n]|\\(?:x..|u\{[^}]*\}|.))')
      | (?P<lifetime>'(?:r\#)?\w+)
      | (?P<word>(?:r\#)?[^\W\d]\w*|\d[\w]*(?:\.\d[\w]*)?(?:(?<=[eE])[+-]\d+)?)
      | (?P<mark>.)""",
    re.VERBOSE | re.DOTALL,
)


def tokens(source):
    """The tokens of a Rust file with the line of each, without comments."""
    found, at, line = [], 0, 1
    while at < len(source):
        match = TOKEN.match(source, at)
        end = match.end()
        if match["block"]:
            depth = 1
            while depth:
                mark = re.compile(r"/\*|\*/").search(source, end)
                depth += 1 if mark[0] == "/*" else -1
                end = mark.end()
        elif match["space"] is None:
            found.append((source[at:end], line))
        line += source.count("\n", at, end)
        at = end
    return found


def closing(all_tokens, at):
    """The index after the group that opens at `at`."""
    depth = 0
    while True:
        text = all_tokens[at][0]
        depth += (text in ("(", "[", "{")) - (text in (")", "]", "}"))
        at += 1
        if depth == 0:
            return at


def is_for_tests(attribute):
    return attribute in ("cfg(test)", "test", "tokio::test") or attribute.startswith(
        ("cfg(all(test", "tokio::test(")
    )


def count(source):
    """The lines and tokens of code, the lines of tests, and the modules only for tests."""
    all_tokens = tokens(source)
    lines = {False: set(), True: set()}
    modules, code_tokens, at = [], 0, 0

    def add(start, end, test):
        nonlocal code_tokens
        for text, line in all_tokens[start:end]:
            for offset, part in enumerate(text.split("\n")):
                if part.strip():
                    lines[test].add(line + offset)
            code_tokens += 0 if test else 2 if text[0] == "'" and text[-1] != "'" else 1

    while at < len(all_tokens):
        start, test = at, False
        while all_tokens[at][0] == "#" and at + 1 < len(all_tokens) and all_tokens[at + 1][0] == "[":
            end = closing(all_tokens, at + 1)
            test |= is_for_tests("".join(text for text, _ in all_tokens[at + 2 : end - 1]))
            at = end
        if test:
            # The item ends with its block, or with a mark after it.
            first = at
            while True:
                text = all_tokens[at][0]
                at = closing(all_tokens, at) if text in ("(", "[", "{") else at + 1
                if text in ("{", ";", ","):
                    break
            words = [text for text, _ in all_tokens[first:at]]
            if words[-1] == ";" and "mod" in words:
                modules.append(words[words.index("mod") + 1])
        elif at == start:
            at += 1
        add(start, at, test)
    return lines[False], code_tokens, lines[True], modules


def size(_):
    counted, only_tests = {}, set()
    for file in sorted((REPO / "crates").rglob("*.rs")):
        if "target" in file.relative_to(REPO).parts:
            continue
        counted[file] = count(file.read_text())
        named = file.stem in ("lib", "main", "mod")
        base = file.parent if named else file.with_suffix("")
        for module in counted[file][3]:
            only_tests |= {base / module, base / f"{module}.rs"}
    crates = {}
    for file, (code, code_tokens, tests, _) in counted.items():
        crate, part = file.relative_to(REPO / "crates").parts[:2]
        sums = crates.setdefault(crate, [0, 0, 0])
        if crate in TEST_CRATES or part == "tests" or only_tests & {file, *file.parents}:
            sums[2] += len(code | tests)
        else:
            sums[0] += len(code)
            sums[1] += code_tokens
            sums[2] += len(tests - code)
    crates["all"] = [sum(column) for column in zip(*crates.values())]
    for crate, sums in crates.items():
        for name, value in zip(("code", "code tokens", "tests"), sums):
            report(f"{crate}: {name}", [value], "tokens" if "tokens" in name else "lines")


# Building and testing


def timed(command, cwd, env=None, ok=(0,)):
    """Runs a command to its end. Returns its seconds, its CPU seconds, and the MB of its
    largest process."""
    with tempfile.TemporaryFile() as output:
        start = time.monotonic()
        child = subprocess.Popen(command, cwd=cwd, env=env, stdout=output, stderr=output, stdin=subprocess.DEVNULL)
        _, status, usage = os.wait4(child.pid, 0)
        seconds = time.monotonic() - start
        child.returncode = os.waitstatus_to_exitcode(status)
        if child.returncode not in ok:
            output.seek(0)
            sys.stderr.write(output.read().decode(errors="replace")[-4000:])
            sys.exit(f"{command} ended with {child.returncode}")
    return seconds, usage.ru_utime + usage.ru_stime, usage.ru_maxrss / (1 << 20 if MAC else 1 << 10)


def report_timed(name, runs):
    for values, what, unit in zip(zip(*runs), ("time", "cpu", "largest rss"), ("s", "s", "MB")):
        report(f"{name}: {what}", values, unit)


def copy_of_head(directory):
    """A copy of the commit, in which a measurement can change files."""
    subprocess.run(["git", "clone", "-q", "--no-hardlinks", str(REPO), str(directory)], check=True)
    head = output_of(["git", "rev-parse", "HEAD"], REPO)
    subprocess.run(["git", "checkout", "-q", "--detach", head], cwd=directory, check=True)
    return directory


def output_of(command, cwd, env=None):
    return subprocess.run(command, cwd=cwd, env=env, capture_output=True, text=True, check=True).stdout.strip()


def build_env(directory):
    return {**os.environ, "CARGO_TARGET_DIR": str(directory / "target"), "CARGO_TERM_COLOR": "never"}


BUILD = ["cargo", "build", "--workspace", "--locked"]
BUILD_TESTS = ["cargo", "test", "--workspace", "--locked", "--no-run"]
TEST = ["cargo", "test", "--workspace", "--locked"]
CLIPPY = ["cargo", "clippy", "--workspace", "--all-targets", "--locked", "--", "-D", "warnings"]


def build(options):
    copy = copy_of_head(options.tmp / "build")
    env = build_env(copy)
    subprocess.run(["cargo", "fetch", "--locked"], cwd=copy, env=env, check=True, capture_output=True)
    names = {
        "clean cargo build": BUILD,
        "cargo test --no-run after it": BUILD_TESTS,
        "clean cargo clippy": CLIPPY,
        "cargo build after a change": BUILD,
        "cargo test --no-run after a change": BUILD_TESTS,
        "cargo clippy after a change": CLIPPY,
    }
    runs = {name: [] for name in names}
    changed = copy / "crates/nook-core/src/lib.rs"
    text = changed.read_text()
    for number in range(options.runs):
        for name, command in names.items():
            if name.startswith("clean"):
                shutil.rmtree(copy / "target", ignore_errors=True)
            if "change" not in name:
                runs[name].append(timed(command, copy, env))
        # Everything is built once more, so that only the change is left to do.
        for command in (BUILD, BUILD_TESTS, CLIPPY):
            timed(command, copy, env)
        # A public item, so that the crates that depend on nook-core see a change.
        item = f"\n/// Changed by scripts/measure.py.\npub const MEASURED: u32 = {number};\n\nmod "
        changed.write_text(text.replace("\nmod ", item, 1))
        for name, command in names.items():
            if "change" in name:
                runs[name].append(timed(command, copy, env))
    for name, values in runs.items():
        report_timed(name, values)


def test(options):
    copy = copy_of_head(options.tmp / "test")
    env = build_env(copy)
    timed(BUILD_TESTS, copy, env)
    report_timed("cargo test", [timed(TEST, copy, env) for _ in range(options.runs)])


def at_the_same_time(works):
    values = [None] * len(works)

    def run(at):
        values[at] = works[at]()

    threads = [threading.Thread(target=run, args=(at,)) for at in range(len(works))]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    if None in values:
        sys.exit("one of the works that ran at the same time failed")
    return values


def parallel(options):
    copies = [copy_of_head(options.tmp / f"parallel-{number}") for number in range(3)]
    for name, command in (("clean cargo test --no-run", BUILD_TESTS), ("cargo test", TEST)):
        works = [lambda copy=copy: timed(command, copy, build_env(copy)) for copy in copies]
        report_timed(f"3 at the same time, {name}", at_the_same_time(works))


def mutants(options):
    if not options.diff:
        sys.exit("mutants needs --diff")
    copy = copy_of_head(options.tmp / "mutants")
    runs, tried = [], []
    for number in range(options.runs):
        directory = options.tmp / f"mutants-{number}"
        directory.mkdir()
        env = {**build_env(copy), "NOOK_DIFF": str(options.diff.resolve()), "NOOK_CHECK_DIR": str(directory)}
        # It ends with 1 to 3 if it missed a mutant.
        runs.append(timed(["scripts/mutants.sh"], copy, env, ok=(0, 1, 2, 3)))
        logs = [(directory / f"{name}-pass.log").read_text() for name in ("first", "second")]
        found = [re.search(r"Found (\d+) mutants? to test", log) for log in logs]
        tried.append(max(int(match[1]) if match else 0 for match in found))
    report("mutants gate: mutants", tried, "mutants")
    report_timed("mutants gate", runs)


def ci(options):
    fields = "createdAt,updatedAt,conclusion,event"
    listed = output_of(["gh", "run", "list", "--workflow", "ci.yml", "--limit", "50", "--json", fields], REPO)
    runs = [run for run in json.loads(listed) if (run["event"], run["conclusion"]) == ("pull_request", "success")]

    def at(text):
        return time.mktime(time.strptime(text, "%Y-%m-%dT%H:%M:%SZ"))

    minutes = [(at(run["updatedAt"]) - at(run["createdAt"])) / 60 for run in runs[: max(options.runs, 5)]]
    report("CI of a pull request", minutes, "min")


# Running Nook

AGENTS = {
    # Changes a file, and leaves two files whose times tell when it began and ended.
    "quick": 'echo "$$" > change; : > "$MEASURE/began"; : > "$MEASURE/ended"',
    # Writes 20 MB in a second, 10 times.
    "loud": 'echo "$$" > change; for i in 1 2 3 4 5 6 7 8 9 10; do '
    'yes "a line of output that an agent could have written, with some text" | head -c 20000000; sleep 1; done',
    "waits": "sleep 600",
}

# Answers what Nook asks to open a pull request, and refuses everything else.
GH = """#!/bin/sh
case "$4 $5 $6" in
"repos/yournook/app/pulls?"*) echo '[]' ;;
"repos/yournook/app/pulls --method POST")
    title=$(sed 's/.*"title":\\(.*\\)}$/\\1/')
    printf '{"number":1,"html_url":"https://github.com/yournook/app/pull/1","title":%s}' "$title" ;;
*) echo 'gh: Not Found (HTTP 404)' >&2; exit 1 ;;
esac
"""


class Nook:
    """A daemon with a home and a project of its own."""

    def __init__(self, options, name):
        self.nook = options.nook
        # A short path, because the home holds a Unix socket.
        self.home = Path(tempfile.mkdtemp(prefix=f"nkp-{name}-", dir="/tmp")).resolve()
        self.repo, self.marks = self.home / "app", self.home / "marks"
        programs, remote = self.home / "bin", self.home / "app.git"
        for directory in (self.repo, self.marks, programs):
            directory.mkdir()
        for file, text in (("gh", GH), ("ssh", f"#!/bin/sh\nexec \"${{2%% *}}\" '{remote}'\n")):
            (programs / file).write_text(text)
            (programs / file).chmod(0o755)
        path = f"{programs}:{os.environ['PATH']}"
        self.env = {
            "HOME": str(self.home),
            "PATH": path,
            "SHELL": "/bin/sh",
            "TERM": "xterm-256color",
            "COLORTERM": "truecolor",
            "LANG": "en_US.UTF-8",
        }
        # What a login shell gives to the agents and to `gh`.
        (self.home / ".profile").write_text(
            f"export PATH='{path}' MEASURE='{self.marks}' GIT_SSH_COMMAND='{programs}/ssh' GIT_SSH_VARIANT=simple\n"
        )
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "measure")
        self.git("config", "user.email", "measure@example.invalid")
        for number in range(200):
            file = self.repo / f"part{number % 10}" / f"{number}.txt"
            file.parent.mkdir(exist_ok=True)
            file.write_text("some text\n" * 50)
        agents = "".join(
            f"[[agent]]\nname = \"{agent}\"\ncommand = \"sh\"\nargs = ['-c', '''{script}''', '{{prompt}}']\n"
            for agent, script in AGENTS.items()
        )
        (self.repo / "nook.toml").write_text(
            f"max_parallel = 3\n[pull_request]\nauto = false\n{agents}[[gate]]\nname = \"ok\"\ncommand = \"true\"\n"
        )
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "first")
        subprocess.run(["git", "init", "-q", "--bare", "-b", "main", str(remote)], check=True)
        self.git("push", "-q", str(remote), "main")
        self.git("remote", "add", "origin", "git@github.com:yournook/app.git")
        self.git("update-ref", "refs/remotes/origin/main", "main")

    def __enter__(self):
        try:
            self.run("init")
            self.run("daemon", "start")
        except BaseException:
            self.__exit__()
            raise
        return self

    def __exit__(self, *_):
        subprocess.run([self.nook, "daemon", "stop"], cwd=self.repo, env=self.env, capture_output=True)
        shutil.rmtree(self.home, ignore_errors=True)

    def git(self, *args):
        subprocess.run(["git", *args], cwd=self.repo, env=self.env, check=True, capture_output=True)

    def run(self, *args):
        """Runs a command of Nook, and returns its seconds and what it printed."""
        start = time.monotonic()
        ended = subprocess.run([self.nook, *args], cwd=self.repo, env=self.env, capture_output=True, text=True)
        seconds = time.monotonic() - start
        if ended.returncode:
            sys.exit(f"nook {' '.join(args)} ended with {ended.returncode}: {ended.stderr}")
        return seconds, ended.stdout

    def tasks(self, number, agent="quick"):
        """Runs tasks to their end, 3 at a time."""

        def work(count):
            for _ in range(count):
                self.run("run", "--agent", agent, "--wait", "a prompt of a task")
            return count

        shares = [len(range(at, number, 3)) for at in range(min(3, number))]
        at_the_same_time([lambda share=share: work(share) for share in shares])

    def daemon(self):
        return int((self.home / ".nook/daemon.lock").read_text())


# Words of the board with and without tasks. An empty cell is not always drawn, so a text
# with spaces can come in parts.
WITH_TASKS, WITHOUT_TASKS = b"Needs", b"tasks."


class Board:
    """The terminal UI in a terminal of its own."""

    def __init__(self, nook):
        self.master, terminal = pty.openpty()
        fcntl.ioctl(terminal, termios.TIOCSWINSZ, struct.pack("HHHH", 45, 160, 0, 0))
        self.output = b""
        self.start = time.monotonic()
        self.process = subprocess.Popen(
            [nook.nook], cwd=nook.repo, env=nook.env, stdin=terminal, stdout=terminal, stderr=terminal, start_new_session=True
        )
        os.close(terminal)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        os.killpg(self.process.pid, signal.SIGTERM)
        # First, or it could wait for somebody to read the last thing that it draws.
        os.close(self.master)
        self.process.wait()

    def read(self, seconds):
        """Reads for `seconds` at most. Returns whether something was drawn."""
        if not select.select([self.master], [], [], seconds)[0]:
            return False
        part = os.read(self.master, 1 << 16)
        self.output += part
        if b"\x1b[c" in part:
            # A question that every terminal answers, and that Nook waits for.
            os.write(self.master, b"\x1b[?62c")
        return True

    def wait_for(self, text, since):
        """The seconds from `since` until `text` was drawn."""
        while text not in self.output:
            if time.monotonic() - since > 20:
                sys.exit(f"the terminal UI did not draw {text}")
            self.read(0.1)
        return time.monotonic() - since

    def settle(self, quiet=0.3, most=3.0):
        """Reads until nothing was drawn for a while."""
        end = time.monotonic() + most
        while time.monotonic() < end and self.read(quiet):
            pass
        self.output = b""

    def idle(self, seconds):
        end = time.monotonic() + seconds
        while (left := end - time.monotonic()) > 0:
            self.read(left)
        self.output = b""

    def key(self, key):
        """The seconds from a key until the first drawing after it."""
        self.settle()
        since = time.monotonic()
        os.write(self.master, key)
        if not self.read(5):
            sys.exit("the terminal UI did not answer a key")
        return time.monotonic() - since


def commands(options):
    with Nook(options, "commands") as nook:
        nook.tasks(50)
        measured = {
            "nook --version": ["--version"],
            "nook daemon start, when it runs": ["daemon", "start"],
            "nook status, 50 tasks": ["status"],
            "nook status 1": ["status", "1"],
            "nook status 1 --json": ["status", "1", "--json"],
            "nook task log 1": ["task", "log", "1"],
            "nook task log 1 agent": ["task", "log", "1", "agent"],
            "nook task diff 1": ["task", "diff", "1"],
        }
        for name, args in measured.items():
            nook.run(*args)
            report(name, [nook.run(*args)[0] * 1000 for _ in range(options.runs * 4)], "ms")
        starts = []
        for _ in range(options.runs):
            nook.run("daemon", "stop")
            starts.append(nook.run("daemon", "start")[0] * 1000)
        report("nook daemon start, when it does not run", starts, "ms")
        first, shown, keys = [], [], []
        for number in range(options.runs):
            with Board(nook) as board:
                first.append(board.wait_for(WITH_TASKS, board.start) * 1000)
                board.settle()
                keys += [board.key(key) * 1000 for key in (b"j", b"k", b"j", b"k")]
                board.settle()
                title = f"measured{number}"
                since = time.monotonic()
                nook.run("run", "--agent", "waits", "--branch", title, title)
                shown.append(board.wait_for(title.encode(), since) * 1000)
                nook.run("task", "stop", str(51 + number))
        report("terminal UI: first drawing of the board, 50 tasks", first, "ms")
        report("terminal UI: a key until it is drawn", keys, "ms")
        report("nook run until the task is on the board", shown, "ms")


def tasks(options):
    with Nook(options, "tasks") as nook:
        nook.tasks(1)
        start, verdict, pull = [], [], []
        for number in range(options.runs * 4):
            since = time.time()
            nook.run("run", "--agent", "quick", "--wait", "a prompt of a task")
            end = time.time()
            start.append(((nook.marks / "began").stat().st_mtime - since) * 1000)
            verdict.append((end - (nook.marks / "ended").stat().st_mtime) * 1000)
            pull.append(nook.run("task", "pr", str(number + 2))[0] * 1000)
        report("nook run until its agent starts", start, "ms")
        report("end of the agent until the verdict, with 1 gate `true`", verdict, "ms")
        report("nook task pr of a passed task", pull, "ms")


def used(pid):
    """The resident MB and the CPU seconds of a process."""
    rss, spent = output_of(["ps", "-o", "rss=,time=", "-p", str(pid)], "/").split()
    seconds = 0.0
    for part in spent.replace("-", ":").split(":"):
        seconds = seconds * 60 + float(part)
    return int(rss) / 1024, seconds


def footprint(pid):
    printed = subprocess.run(["footprint", str(pid)], capture_output=True, text=True).stdout
    found = re.search(r"Footprint: ([\d.]+) (KB|MB|GB)", printed)
    return float(found[1]) * {"KB": 1 / 1024, "MB": 1, "GB": 1024}[found[2]] if found else 0.0


def report_memory(name, pid):
    report(f"{name}: rss", [used(pid)[0]], "MB")
    if MAC:
        report(f"{name}: footprint", [footprint(pid)], "MB")


def memory(options):
    idle = 20
    with Nook(options, "memory") as nook:
        for number in (0, 50):
            nook.tasks(number)
            with Board(nook) as board:
                board.wait_for(WITH_TASKS if number else WITHOUT_TASKS, board.start)
                board.idle(2)
                both = {"daemon": nook.daemon(), "terminal UI": board.process.pid}
                before = {who: used(pid)[1] for who, pid in both.items()}
                board.idle(idle)
                for who, pid in both.items():
                    name = f"{who}, idle with {number} tasks"
                    report_memory(name, pid)
                    report(f"{name}: cpu in {idle} s", [used(pid)[1] - before[who]], "s")

        with Board(nook) as board:
            board.wait_for(WITH_TASKS, board.start)
            both = {"daemon": nook.daemon(), "terminal UI": board.process.pid}
            before = {who: used(pid) for who, pid in both.items()}
            peak = {who: 0.0 for who in both}
            work = threading.Thread(target=nook.tasks, args=(3, "loud"))
            work.start()
            while work.is_alive():
                board.idle(0.2)
                for who, pid in both.items():
                    peak[who] = max(peak[who], used(pid)[0])
            for who, pid in both.items():
                name = f"{who}, 3 agents that write 200 MB each"
                report(f"{name}: peak rss", [peak[who]], "MB")
                report(f"{name}: cpu", [used(pid)[1] - before[who][1]], "s")
            added = (peak["daemon"] - before["daemon"][0]) / 3
            report("daemon, added by each of these agents: rss", [added], "MB")

    with Nook(options, "long") as nook:
        for number in (100, 200, 300):
            nook.tasks(100)
            time.sleep(2)
            report_memory(f"daemon, after {number} tasks", nook.daemon())
        report("daemon, after 300 tasks: cpu", [used(nook.daemon())[1]], "s")


def machine():
    if MAC:
        chip = output_of(["sysctl", "-n", "machdep.cpu.brand_string"], "/")
        total = int(output_of(["sysctl", "-n", "hw.memsize"], "/")) >> 30
    else:
        chip = platform.processor() or platform.machine()
        total = (os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES")) >> 30
    return f"{chip}, {os.cpu_count()} cores, {total} GB, {platform.platform()}"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("groups", nargs="*", metavar="GROUP", help=", ".join(GROUPS))
    parser.add_argument("--runs", type=int, default=5, help="how often each thing is measured [default: 5]")
    parser.add_argument("--diff", type=Path, help="the diff for `mutants`")
    parser.add_argument("--nook", type=Path, help="a release build of this commit, instead of building one")
    parser.add_argument("--json", type=Path, help="also write every number to this file")
    options = parser.parse_args()
    if unknown := set(options.groups) - set(GROUPS):
        parser.error(f"there is no group {', '.join(sorted(unknown))}, only {', '.join(GROUPS)}")
    groups = options.groups or DEFAULT

    about = {
        "commit": output_of(["git", "rev-parse", "HEAD"], REPO),
        "machine": machine(),
        "rustc": output_of(["rustc", "--version"], REPO),
        "load before": round(os.getloadavg()[0], 1),
    }
    for name, value in about.items():
        print(f"{name}: {value}")
    with tempfile.TemporaryDirectory(prefix="nook-measure-") as tmp:
        options.tmp = Path(tmp).resolve()
        if {"commands", "tasks", "memory"} & set(groups):
            if not options.nook:
                copy = copy_of_head(options.tmp / "release")
                timed(["cargo", "build", "--release", "--locked", "-p", "nook-cli"], copy, build_env(copy))
                options.nook = copy / "target/release/nook"
            options.nook = str(options.nook.resolve())
            report("nook, the program", [os.path.getsize(options.nook) / 1e6], "MB")
        for group in groups:
            print(f"{group}:", flush=True)
            globals()[group](options)
            if options.json:
                options.json.write_text(json.dumps({**about, "results": results}, indent=1) + "\n")
            for left in options.tmp.iterdir():
                if left.name != "release":
                    shutil.rmtree(left, ignore_errors=True)


if __name__ == "__main__":
    main()
