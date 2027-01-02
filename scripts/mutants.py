#!/usr/bin/env python3
"""Checks that the tests notice wrong code in the lines that changed since this branch left BASE:

    scripts/mutants.py BASE [--jobs N]

https://mutants.rs lists the mutants, which are small faults in these lines. It would build all tests
once for each of them, and that takes most of its time. This script puts all mutants into one build and
switches one on at a time, in four steps:

    build BASE     writes each changed function once more for each of its mutants, and builds the tests
    reach I/N      runs every test without a mutant and with a HOME that cannot be written, and notes
                   which places with mutants it reaches
    try I/N        runs, for each mutant, only the tests that reach it, until one fails twice
                   or takes too long
    report         prints the result as Markdown, and fails unless a test noticed every mutant

Without a step, all of them run, in a copy of the code. In CI each is a job, `reach` and `try` are shared
by several, and they work in the checkout. What a step leaves for the next ones is in mutants.out.

A test that does not get to a place cannot tell whether it is changed. A place is the function, or the
statements, the arm of a match, or the part of a condition in it that have the mutant. The tests in the module
of a mutant come first, then those that noticed another one in the same file, and then the fastest ones
in turn with those that get to the most of the file, for four minutes of tests together, and longer while
the job has not taken four minutes. A mutant is missed if none of them notices it. A test that takes ten
times as long as without the mutant, and 20 seconds more, has noticed it too.

The open files 198 and 199 tell a program which mutant is on, and take the places that it reaches.
Every program that a test starts inherits them, also one with another environment or in a session of its
own. So they also show which processes a killed test has left, and this script stops these.
"""
import collections, filecmp, json, os, re, secrets, shutil, signal, subprocess, sys, tempfile, threading, time, zlib
from pathlib import Path

OUT = Path("mutants.out")
PACKED = OUT / "built.tar"
DARWIN = sys.platform == "darwin"
# What a test may take of the memory. A mutant can make it collect something without an end, and one
# has stopped a whole Mac. The soft limit, so that a test can raise it for `node`, which reserves more.
# On a runner of GitHub, four tests at once leave 4 GiB for everything else.
MEMORY = int(os.environ.get("NOOK_TEST_MEMORY", (2 if DARWIN else 3) << 30))
# How long a test may take: so much more than without a mutant, and so many times as long.
MORE, TIMES = int(os.environ.get("NOOK_TEST_PATIENCE", 20)), 10
# How many seconds of tests a mutant gets, and how long a job tries those that need more. Up to 2,000 tests
# reach some functions, and one mutant there that nobody notices would take longer than all others together.
ENOUGH = int(os.environ.get("NOOK_TEST_ENOUGH", 240))

# These mutants take every process of the user for one of the group that a test stops. So they
# end this run, and on your own machine everything that you have open. They were tried by hand in
# a container (#580). Name only mutants that do this, and never one that is just hard to catch.
DANGEROUS = [
    r"replace ProcessGroup::(has|reaches) -> bool with true",
    r"replace == with != in ProcessGroup::(has|reaches)",
    # These two take every group of the user for one of a session that nook ends. One has ended a runner.
    r"(replace == with !=|delete !) in groups_in",
]
# Kinds of mutants that were missed again and again and never showed a fault (54,106 tried for the
# pull requests of Phase 4): another text, no text, another sum, and a field that is left out. The code
# around a limit has a test at the limit instead, because `<` and `<=` are still tried.
USELESS = [
    r'with (String::new\(\)|"xyzzy"\.into\(\)|""|"xyzzy")',
    r"impl (fmt::)?(Display|Debug) for",
    r"replace [-+*/%]=? with ",
    r"delete field ",
    # The same for flags of which no two have a bit in common.
    r"replace \| with \^",
]
# What only words or draws something for a person. A wrong word there does no harm that a person
# does not see, and golden files check it. All other code is tried, also a new file, so name a file
# here only if it decides about no task, no process, no file, and no request.
SHOWN = [
    "crates/nook-fakes/**",
    "crates/nook-presets/**",
    "crates/nook-test-support/**",
    "crates/nook-tui/**",
    "crates/nook-cli/src/group.rs",
    "crates/nook-cli/src/status.rs",
    "crates/nook-cli/src/status/**",
    "crates/nook-cli/src/task/**",
    "crates/nook-core/src/records/activity.rs",
    "crates/nook-core/src/records/status.rs",
    "crates/nook-core/src/records/timeline.rs",
    "crates/nook-core/src/records/timeline/**",
    "crates/nook-core/src/run/usage.rs",
    "crates/nook-core/src/run/usage/**",
    "crates/nook-protocol/src/activity.rs",
    "crates/nook-protocol/src/status.rs",
    "crates/nook-protocol/src/timeline.rs",
    "crates/nook-protocol/src/usage.rs",
]
# Linux does not compile these files, so no test there can notice a mutant in them. The tests on
# macOS do, and a run on macOS tries them. crates/nook-core/tests/repository_config.rs checks that
# each one is only for other systems. Name whole files and nothing else.
ONLY_MACOS = [
    "crates/nook-core/src/repository/git/program/macos.rs",
    "crates/nook-core/src/system/delete/macos.rs",
    "crates/nook-core/src/system/left/macos.rs",
    "crates/nook-core/src/system/room/macos.rs",
    "crates/nook-test-support/src/locked.rs",
]

# A file that is also in a program which a build script compiles, and where that program begins.
ALSO_IN = {"crates/nook-core/src/system/launch/wait.rs": "crates/nook-test-support/waiter.rs"}

# Goes to the end of each library and program with mutants. `on` returns the number of the mutant that
# is on, or 0. Without one, `here` notes the first time that a process gets to a place. A test of this
# script runs programs with mutants below a script of its own, whose numbers are about others: its MARK
# is another one.
SWITCH = """
#[allow(warnings, clippy::all)]
pub(crate) mod nook_mutants {
    use std::sync::{LazyLock, atomic::{AtomicBool, Ordering}};
    unsafe extern "C" {
        fn pread(fd: i32, to: *mut u8, count: usize, offset: i64) -> isize;
        fn write(fd: i32, from: *const u8, count: usize) -> isize;
    }
    static ON: LazyLock<Option<u32>> = LazyLock::new(|| {
        let mut text = [0_u8; 22];
        let read = unsafe { pread(198, text.as_mut_ptr(), text.len(), 0) };
        let text = std::str::from_utf8(&text).ok().filter(|_| read == 22)?;
        text.strip_prefix("nook-MARK ")?.parse().ok()
    });
    static SEEN: [AtomicBool; PLACES] = [const { AtomicBool::new(false) }; PLACES];
    // So the compiler warns wherever this is used, and tells which functions this system compiles.
    #[deprecated]
    pub(crate) fn on(place: usize) -> u32 {
        here(place);
        ON.unwrap_or(0)
    }
    /// Always `false`, so that `here(1) || x` is `x`.
    pub(crate) fn here(place: usize) -> bool {
        if *ON == Some(0) && !SEEN[place].swap(true, Ordering::Relaxed) {
            let line = format!("{place}\\n");
            unsafe { write(199, line.as_ptr(), line.len()) };
        }
        false
    }
    /// For a function that returns `impl Iterator`, whose mutants are other types.
    #[derive(Clone, Debug)]
    pub(crate) enum Arm<A, B> { A(A), B(B) }
    impl<A: Iterator, B: Iterator<Item = A::Item>> Iterator for Arm<A, B> {
        type Item = A::Item;
        fn next(&mut self) -> Option<A::Item> { match self { Arm::A(it) => it.next(), Arm::B(it) => it.next() } }
        fn size_hint(&self) -> (usize, Option<usize>) { match self { Arm::A(it) => it.size_hint(), Arm::B(it) => it.size_hint() } }
    }
    impl<A: DoubleEndedIterator, B: DoubleEndedIterator<Item = A::Item>> DoubleEndedIterator for Arm<A, B> {
        fn next_back(&mut self) -> Option<A::Item> { match self { Arm::A(it) => it.next_back(), Arm::B(it) => it.next_back() } }
    }
    impl<A: ExactSizeIterator, B: ExactSizeIterator<Item = A::Item>> ExactSizeIterator for Arm<A, B> {}
}
"""

# Comments, texts, and characters, in which a brace means nothing.
MASKED = re.compile(
    r"""//[^\n]*|/\*.*?\*/|\bb?r(\#*)".*?"\1|b?"(?:\\.|[^"\\])*"|b?'(?:\\(?:x..|u\{[^}]*\}|.)|[^\\'])'""", re.S
)


def fail(text, code=1):
    print(f"mutants.py: {text}", file=sys.stderr)
    sys.exit(code)


def read(name):
    return json.loads((OUT / name).read_text())


def write(name, value):
    (OUT / name).write_text(json.dumps(value, indent=1))


# ---- build


def changed_since(base):
    """The lines that changed since this branch left `base`, also what is not committed."""
    # The options undo what the Git configuration of a developer can change. Without -l0, Git no longer
    # looks for moved files if there are many, and all that is in them would count as changed.
    diff = subprocess.run(
        ["git", "diff", "--no-ext-diff", "--no-color", "--src-prefix=a/", "--dst-prefix=b/", "--find-renames", "-l0",
         "--merge-base", base], stdout=subprocess.PIPE)  # fmt: skip
    if diff.returncode:
        sys.exit(diff.returncode)
    return diff.stdout


def listed(diff):
    """The mutants in the lines of `diff`."""
    (OUT / "diff").write_bytes(diff)
    # --no-config ignores a .cargo/mutants.toml, with which an agent could leave out its own code.
    command = ["cargo", "mutants", "--no-config", "--list", "--json", f"--in-diff={OUT / 'diff'}"]
    command += [f"--exclude={file}" for file in SHOWN + (ONLY_MACOS if not DARWIN else [])]
    found = subprocess.run(command, stdout=subprocess.PIPE, text=True)
    if found.returncode:
        sys.exit(found.returncode)
    # Not with --exclude-re, which has no effect on a field that is left out.
    needless = re.compile("|".join(DANGEROUS + USELESS))
    return [mutant for mutant in json.loads(found.stdout or "[]") if not needless.search(mutant["name"])]


def body_start(masked, start, end):
    """Where the body of the function begins that is in masked[start:end]."""
    depth = 0
    for at in range(re.compile(r"\bfn\s+\w+").search(masked, start, end).end(), end):
        if masked[at] in "([":
            depth += 1
        elif masked[at] in ")]":
            depth -= 1
        elif masked[at] == "{" and not depth:
            return at


HERE = "crate::nook_mutants::here(PLACE)"


def around_arm(masked, start, end):
    """What notes that the arm of a match in masked[start:end] is taken."""
    depth = 0
    for at in range(start, end):
        if masked[at] in "([{":
            depth += 1
        elif masked[at] in ")]}":
            depth -= 1
        elif not depth and masked.startswith("=>", at):
            begin = re.compile(r"\s*").match(masked, at + 2).end()
            if masked[begin] == "{":
                return [(begin + 1, f" {HERE};")]
            return [(begin, f"{{ {HERE}; "), (start + len(masked[start:end].rstrip(", \n")), " }")]


def after_operator(masked, body, at):
    """What notes that the operand of `&&` or `||` is needed that has the comparison at masked[at]."""
    depth, is_other = 0, False
    for before in range(at - 1, body, -1):
        char = masked[before]
        if char in ")]":
            depth += 1
        elif depth and char in "([":
            depth -= 1
        elif depth:
            continue
        elif char in "([":
            # What is before a comma is another argument, and has nothing to do with this one.
            is_other = False
        elif char in "{};" or masked.startswith("=>", before):
            return None
        elif char == ",":
            is_other = True
        elif not is_other and re.match(r"\s(&&|\|\|)\s", masked[before - 1 : before + 3]):
            if masked[before] == "&":
                return [(before + 2, f" !{HERE} &&")]
            # Two bars can also begin a closure.
            return None if re.search(r"([=,(\[]|\b(move|return))\s*$", masked[body:before]) else [(before + 2, f" {HERE} ||")]


def after_statement(masked, body, at):
    """What notes that a test gets past the last `;` before masked[at], or into its block if there is none
    in the block. None if there is neither in the function."""
    if re.search(r"\bfn\b", masked[body:at]):
        return None
    # For each open bracket, whether it opens a block, and the last place in it for a statement. `heads` are
    # the words at the same depth that still wait for their block, because `if a == B {` is the start of one
    # and `B {` is not.
    opened, heads = [[True, None]], [""]
    for token in re.compile(r"\b(?:if|while|for|match)\b(?!<)|=>|[;()\[\]{}]").finditer(masked, body + 1, at):
        what = token[0]
        if what in "([":
            opened.append([False, None])
            heads.append("")
        elif what in ")]}":
            opened.pop()
            heads.pop()
        elif what == "{":
            before = masked[body : token.start()].rstrip()
            is_head = re.search(r"(=>|[;{}|=]|\b(else|loop|unsafe|async|move))$", before)
            is_block = heads[-1] != "match" and bool(heads[-1] or is_head)
            opened.append([is_block, token.end() if is_block else None])
            heads[-1] = ""
            heads.append("")
        elif what in ("=>", ";"):
            heads[-1] = ""
            if what == ";" and opened[-1][0]:
                opened[-1][1] = token.end()
        else:
            heads[-1] = what
    inner = [place for _, place in opened if place]
    return [(inner[-1], f" {HERE};")] if inner else None


class Source:
    """A file with mutants. Each function gets a copy of its body for each of its mutants, with exactly
    the text that cargo-mutants would write."""

    def __init__(self, file, mutants):
        self.file = file
        self.text = Path(file).read_text()
        self.groups = {}
        # For each function, the places in it that a test can miss, and what notes each of them.
        self.noted = {}
        starts = [0] + [found.end() for found in re.finditer("\n", self.text)]
        self.at = lambda place: starts[place["line"] - 1] + place["column"] - 1
        self.masked = MASKED.sub(lambda found: re.sub(r"[^\n]", " ", found[0]), self.text)
        functions = {self.span(mutant["function"]) for mutant in mutants if mutant["function"]}
        outer = []
        for function in sorted(functions, key=lambda span: (span[0], -span[1])):
            if not outer or function[0] >= outer[-1][1]:
                outer.append(function)
        for mutant in mutants:
            start, end = self.span(mutant)
            around = next((it for it in outer if it[0] <= start and end <= it[1]), None)
            mutant["left"] = self.why_left(start, around)
            if not mutant["left"]:
                self.groups.setdefault(around, []).append(mutant)

    def span(self, it):
        return self.at(it["span"]["start"]), self.at(it["span"]["end"])

    def why_left(self, start, function):
        """Why this mutant cannot be switched, or None."""
        if not function:
            return "it is in no function"
        body = body_start(self.masked, *function)
        head = self.masked[function[0] : body]
        if start <= body:
            return "it is in the head of a function"
        if re.search(r"\bconst\s+(unsafe\s+)?fn\b", head):
            return "the function is const"
        if self.is_iterator(head):
            if re.search(r"\breturn\b", self.masked[body : function[1]]):
                return "the function returns an iterator early"
        elif re.search(r"->.*\bimpl\b", head, re.S):
            return "the function returns an unnamed type"
        return None

    @staticmethod
    def is_iterator(head):
        return re.search(r"->\s*impl\s+([\w:]+\s*\+\s*)*([\w:]*::)?(DoubleEnded|ExactSize)?Iterator\b", head)

    def marks(self, mutant, function):
        """What to put into the function to note that a test gets to the place of `mutant`, as (where, text).
        None if every test that gets to the function does."""
        body = body_start(self.masked, *function)
        (start, end), kind = self.span(mutant), mutant["genre"]
        if kind == "FnValue":
            return None
        found = None
        if kind == "MatchArmGuard":
            found = [(start, f"{{ {HERE}; "), (end, " }")]
        elif kind == "MatchArm":
            found = around_arm(self.masked, start, end)
        elif kind == "UnaryOperator" and self.text[start:end].strip() == "!":
            # Where `here() | !x` means the same as `!x`.
            if re.search(r"(&&|\|\||[(,={;]|=>|\b(if|while|return|else|match))\s*$", self.masked[body:start]):
                found = [(start, f"{HERE} | ")]
        elif kind == "BinaryOperator" and self.text[start:end].strip() not in ("&&", "||"):
            # `a && b || c` takes another way through its operands than `a && b && c`, so not for these.
            found = after_operator(self.masked, body, start)
        return found or after_statement(self.masked, body, start)

    def write(self):
        """Writes the file with all mutants that are not left out, and notes the lines of each."""
        out, self.lines, self.around, self.own, at, line = [], {}, {}, {}, 0, 1

        def put(text):
            nonlocal line
            out.append(text)
            line += text.count("\n")

        for (start, end), mutants in sorted(self.groups.items()):
            mutants = [mutant for mutant in mutants if not mutant["left"]]
            if not mutants:
                continue
            body = body_start(self.masked, start, end)
            is_iterator = self.is_iterator(self.masked[start:body])
            put(self.text[at:body])
            first = line
            put("{ " + ("use crate::nook_mutants::Arm; " if is_iterator else ""))
            put(f"match crate::nook_mutants::on({mutants[0]['group']}) {{\n")
            for index, mutant in enumerate(mutants):
                begin = line
                a, b = self.span(mutant)
                changed = self.text[body:a] + mutant["replacement"] + self.text[b:end]
                if is_iterator:
                    changed = "Arm::B(" * index + "Arm::A(" + changed + "\n)" + ")" * index
                put(f"{mutant['number']} => {changed},\n")
                self.lines[mutant["number"]] = (begin, line - 1)
            group, own, last, put_in = mutants[0]["group"], "", body, set()
            for place, marks in self.noted.get(group, {}).items():
                put_in |= {(where, "{" not in text, text.replace("PLACE", str(place))) for where, text in marks}
            for where, _, text in sorted(put_in):
                own += self.text[last:where] + text
                last = where
            own += self.text[last:end]
            self.own[group] = (line, line + own.count("\n"))
            if is_iterator:
                own = "Arm::B(" * len(mutants) + own + "\n" + ")" * len(mutants)
            put(f"_ => {own}\n}} }}")
            self.around[mutants[0]["group"]] = (first, line, [mutant["number"] for mutant in mutants])
            at = end
        put(self.text[at:])
        Path(self.file).write_text("".join(out))


def cargo(*arguments):
    """Runs cargo, which prints each message as a line of JSON."""
    ran = subprocess.run(["cargo", *arguments, "--locked", "--message-format=json"], stdout=subprocess.PIPE,
                         stderr=subprocess.PIPE, text=True)  # fmt: skip
    return ran, [json.loads(line) for line in ran.stdout.splitlines() if line.startswith("{")]


def places(message):
    """The places that an error names, the most important ones first, each as (file, line)."""
    spans = sorted(message["spans"], key=lambda span: not span["is_primary"])
    for child in message["children"]:
        spans += child["spans"]
    for span in spans:
        while span:
            yield span["file_name"], span["line_start"]
            span = span.get("expansion") and span["expansion"]["span"]


def leave_out(errors, sources, numbered):
    """Leaves out the mutants for which the compiler has these `errors`. Returns how many, and in how many
    functions it cannot note more than the function itself."""
    out, unnoted = {}, {}
    for message in errors:
        named = [(sources[file], line) for file, line in places(message) if file in sources]
        hit = [n for source, line in named for n, (a, b) in source.lines.items() if a <= line <= b]
        if hit:
            out.setdefault(hit[0], "")
            continue
        inside = [(source, group) for source, line in named for group, (a, b) in source.own.items() if a <= line <= b]
        if inside and inside[0][1] in inside[0][0].noted:
            unnoted[inside[0][1]] = inside[0][0]
            continue
        # The code outside is right, so one of the mutants in a function that it names is not.
        near = [all_of for source, line in named for a, b, all_of in source.around.values() if a <= line <= b]
        for number in near[0] if near else []:
            out.setdefault(number, "the compiler refuses one mutant of its function, and does not say which")
    for number, why in out.items():
        mutant = numbered[number]
        is_iterator = "impl" in (mutant["function"]["return_type"] or "")
        mutant["left"] = why or ("the compiler refuses it beside the others" if is_iterator else "unviable")
    for group, source in unnoted.items():
        del source.noted[group]
        for mutant in next(some for some in source.groups.values() if some[0]["group"] == group):
            mutant["place"] = group
    return len(out), len(unnoted)


def leave_out_what_is_not_compiled(messages, sources, groups):
    """Leaves out the functions that are only for another system."""
    compiled = set()
    for it in messages:
        if it["reason"] == "compiler-message" and (it["message"]["code"] or {}).get("code") == "deprecated":
            for file, line in places(it["message"]):
                if file in sources:
                    around = sources[file].around.items()
                    compiled |= {group for group, (a, b, _) in around if a <= line <= b}
    for group in groups.keys() - compiled:
        for mutant in groups[group]:
            mutant["left"] = mutant["left"] or "this system does not compile it"


def mark_of(mutants):
    """Says in the file with the number of a mutant which mutants are meant."""
    return f"{zlib.crc32(json.dumps([it['name'] for it in mutants]).encode()):08x}"


def build(diff, needs_tests):
    """Puts the mutants into the code, builds the tests, and takes them out again. Without a mutant, it
    builds them only if somebody `needs_tests`."""
    shutil.rmtree(OUT, ignore_errors=True)
    OUT.mkdir()
    # Ignored, also in a repository that does not know it.
    (OUT / ".gitignore").write_text("*\n")
    began = time.monotonic()
    mutants = listed(diff)
    groups = {}
    for number, mutant in enumerate(mutants, 1):
        mutant["number"] = number
    by_file = collections.defaultdict(list)
    for mutant in mutants:
        by_file[mutant["file"]].append(mutant)
    sources = {file: Source(file, some) for file, some in by_file.items()}
    for source in sources.values():
        for some in source.groups.values():
            number = len(groups)
            groups[number] = some
            for mutant in some:
                mutant["group"] = mutant["place"] = number
    count = len(groups)
    mark = mark_of(mutants)
    for source in sources.values():
        for function, some in source.groups.items():
            same = {}
            for mutant in some:
                marks = source.marks(mutant, function)
                if marks:
                    if marks[0] not in same:
                        same[marks[0]] = count
                        source.noted.setdefault(mutant["group"], {})[count] = marks
                        count += 1
                    mutant["place"] = same[marks[0]]
    print(f"{len(mutants)} mutants in {len(groups)} functions, at {count} places")
    numbered = {mutant["number"]: mutant for mutant in mutants}
    packages = sorted({mutant["package"] for mutant in mutants})
    before = {file: source.text for file, source in sources.items()}
    tests, roots = [], {}
    try:
        if groups:
            # The switch is `unsafe`, and what is left out only makes warnings.
            workspace = before["Cargo.toml"] = Path("Cargo.toml").read_text()
            lints = r"^\[workspace\.lints\.\w+\]\n(?:(?!\[).*\n?)*"
            allowed = re.sub(lints, "", workspace, flags=re.M) + '\n[workspace.lints.rust]\nunsafe_code = "allow"\n'
            Path("Cargo.toml").write_text(allowed)
            for file in sources:
                source_dir = Path(*Path(file).parts[:3])
                for root in (source_dir / "lib.rs", source_dir / "main.rs"):
                    if root.is_file():
                        roots[str(root)] = root
                if file in ALSO_IN:
                    roots[ALSO_IN[file]] = Path(ALSO_IN[file])
            for name, root in roots.items():
                before.setdefault(name, root.read_text())
        # The first command takes less time, and finds nearly all that do not compile.
        check = ["check", "--keep-going", "--lib", "--bins", *[f"-p={name}" for name in packages]]
        tests_too = ["test", "--no-run", "--workspace"]
        commands, messages = [check, tests_too] if groups else [tests_too] * needs_tests, []
        switch = SWITCH.replace("PLACES", str(count)).replace("MARK", mark)
        while commands:
            for source in sources.values():
                source.write()
            for name, root in roots.items():
                text = root.read_text() if name in sources else before[name]
                root.write_text(text + switch)
            ran, messages = cargo(*commands[0])
            if not ran.returncode:
                if commands.pop(0) is check:
                    leave_out_what_is_not_compiled(messages, sources, groups)
                continue
            errors = [it["message"] for it in messages if it["reason"] == "compiler-message"]
            errors = [it for it in errors if it["level"] == "error"]
            left, unnoted = leave_out(errors, sources, numbered)
            print(f"{time.monotonic() - began:.0f} s: {left} mutants do not compile, {unnoted} functions are one place")
            if not left and not unnoted:
                print("".join(it["rendered"] for it in errors) or ran.stderr, file=sys.stderr)
                fail("the tests do not build")
        for it in messages:
            if it["reason"] == "compiler-artifact" and it["executable"] and it["profile"]["test"]:
                tests += tests_of(it)
    finally:
        for file, text in before.items():
            Path(file).write_text(text)
    names = ("name", "file", "package", "number", "place", "left")
    write("mutants.json", [{name: mutant.get(name) for name in names} for mutant in mutants])
    write("tests.json", tests)
    print(f"{time.monotonic() - began:.0f} s: built {len(tests)} tests")


def pack():
    """Leaves what was built for the jobs that run it, without what only the compiler needs."""
    needless = ["*.rlib", "*.rmeta", "*.d", "*.o", "incremental", ".fingerprint"]
    # Not every Linux has zstd, which is much faster.
    how = "--zstd" if shutil.which("zstd") else "--gzip"
    command = ["tar", how, *[f"--exclude={name}" for name in needless], "-cf", PACKED, "target/debug"]
    subprocess.run(command, check=True)


def tests_of(artifact):
    """The tests in a program that Cargo has built, without those that are ignored."""
    program, directory = artifact["executable"], os.path.dirname(artifact["manifest_path"])

    def names(*arguments):
        listed = subprocess.run([program, "--list", "--format=terse", *arguments], stdout=subprocess.PIPE, text=True,
                                cwd=directory, check=True)  # fmt: skip
        return [line[: -len(": test")] for line in listed.stdout.splitlines() if line.endswith(": test")]

    package = os.path.basename(directory)
    kind = "" if "test" not in artifact["target"]["kind"] else "::" + artifact["target"]["name"]
    return [
        {"name": f"{package}{kind} {name}", "test": name, "program": program, "directory": directory}
        for name in sorted(set(names()) - set(names("--ignored")))
    ]


# ---- run


class Runner:
    """Runs tests, each in a process of its own, several at the same time."""

    # The limit for the memory is only for Linux, see `spare_memory`. The shell stays, because the first
    # process of a session would get each terminal that it opens as its own, and end when it closes it.
    SCRIPT = 'exec 198<"$1" 199>>"$2"; [ -z "$3" ] || ulimit -S -v "$3"; cd "$4"; shift 4; "$@"; exit $?'

    def __init__(self, jobs):
        self.jobs = jobs
        self.homes = {}
        self.running = {}
        self.lock = threading.Lock()
        self.count = 0
        self.is_over = False
        mutants = read("mutants.json")
        self.has_mutants = bool(mutants)
        self.mark = mark_of(mutants)
        # Nobody can write there, so a test that touches the real home directory fails.
        self.no_home = tempfile.mkdtemp()
        os.chmod(self.no_home, 0o500)
        if DARWIN:
            threading.Thread(target=self.spare_memory, daemon=True).start()

    def home(self, number):
        """The directory for the tests with the mutant `number`."""
        with self.lock:
            if self.is_over:
                raise InterruptedError("the runner is closed")
            while number not in self.homes:
                # A short path, because the homes in it hold Unix sockets, whose paths have a limit. With
                # four characters more, `ssh` could no longer share a connection.
                home = Path(os.environ.get("NOOK_TEST_TMP", "/tmp"), f"nkm.{secrets.token_hex(3)}")
                try:
                    home.mkdir(0o700)
                except FileExistsError:
                    continue
                (home / "mutant").write_text(f"nook-{self.mark} {number:08}")
                self.homes[number] = home
            return self.homes[number]

    def run(self, number, test, limit=None):
        """Runs a test with the mutant `number`. Returns whether it passed, its output, and the places
        that it reached."""
        home = self.home(number)
        with self.lock:
            self.count += 1
            reached = home / f"reached-{self.count}"
        memory = "" if DARWIN else str(MEMORY >> 10)
        command = ["/bin/bash", "-c", self.SCRIPT, "bash", home / "mutant", reached, memory, test["directory"]]
        command += [test["program"], "--exact", test["test"], "--nocapture"]
        environment = {**os.environ, "NOOK_TEST_TMP": str(home), "TMPDIR": str(home), "CARGO_MANIFEST_DIR": test["directory"]}
        for name, directory in (("CARGO_HOME", ".cargo"), ("RUSTUP_HOME", ".rustup")):
            environment.setdefault(name, str(Path.home() / directory))
        environment["HOME"] = self.no_home
        # A function with many mutants in it needs so much of the stack that a test could fail without any.
        # The tests of deep nesting take a thread with the usual stack, which this does not change.
        if self.has_mutants:
            environment.setdefault("RUST_MIN_STACK", str(16 << 20))
        with tempfile.TemporaryFile() as output:
            # In a session of its own, so that a Ctrl-C reaches only this script.
            process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=output, stderr=output, env=environment,
                                       start_new_session=True)  # fmt: skip
            with self.lock:
                self.running[process.pid] = number
                if self.is_over:
                    self.kill(process.pid)
            try:
                code = process.wait(limit)
            except subprocess.TimeoutExpired:
                code = "timeout"
                self.kill(process.pid)
                process.wait()
            with self.lock:
                del self.running[process.pid]
            output.seek(0)
            text = output.read().decode(errors="replace")
        places = sorted({int(line) for line in reached.read_text().split()}) if reached.exists() else []
        return code == 0, text, places

    @staticmethod
    def kill(pid):
        assert pid > 1
        try:
            os.killpg(pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            # macOS refuses it if the last one has ended and nobody has waited for it yet.
            pass

    def stop(self, number):
        """Kills the tests that run with the mutant `number`."""
        with self.lock:
            for pid, of in self.running.items():
                if of == number:
                    self.kill(pid)

    def sweep(self, number):
        """Stops every process that is left of the tests with the mutant `number`, and deletes their files."""
        with self.lock:
            # Only one thread deletes them, because two would stop each other.
            home = self.homes.pop(number, None)
        if not home:
            return
        # Again and again, because a process can start another one before it is killed.
        for _ in range(100):
            left = holders(home / "mutant")
            if not left:
                break
            for pid in left:
                try:
                    os.kill(pid, signal.SIGKILL)
                except (ProcessLookupError, PermissionError):
                    pass
            time.sleep(0.02)
        delete(home)

    def close(self):
        with self.lock:
            self.is_over = True
            for pid in self.running:
                self.kill(pid)
        while self.running:
            time.sleep(0.02)
        for number in list(self.homes):
            self.sweep(number)
        delete(self.no_home)

    def spare_memory(self):
        """macOS has no limit for the memory of a program, so this looks every second."""
        while not self.is_over:
            time.sleep(1)
            try:
                listed = subprocess.run(["ps", "-axo", "pid=,ppid=,rss="], stdout=subprocess.PIPE, text=True).stdout
            except OSError:
                # No process is free at this moment.
                continue
            processes = {int(pid): (int(parent), int(size)) for pid, parent, size in map(str.split, listed.splitlines())}
            for pid, (_, size) in processes.items():
                if size << 10 > MEMORY:
                    above = pid
                    while above in processes and above not in self.running:
                        above = processes[above][0]
                    if above in self.running:
                        try:
                            os.kill(pid, signal.SIGKILL)
                        except (ProcessLookupError, PermissionError):
                            pass


def holders(file):
    """The processes that have inherited the open file 198 with the number of a mutant."""
    if DARWIN:
        found = subprocess.run(["/usr/sbin/lsof", "-t", "--", file], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        return [int(pid) for pid in found.stdout.split()]
    found = []
    for entry in os.scandir("/proc"):
        if entry.name.isdigit():
            try:
                if os.readlink(f"/proc/{entry.name}/fd/198") == os.path.realpath(file):
                    found.append(int(entry.name))
            except OSError:
                pass
    return found


def delete(directory):
    try:
        shutil.rmtree(directory)
    except OSError:
        # Some tests take away the permissions of a directory.
        for path, names, _ in os.walk(directory):
            for inner in (os.path.join(path, name) for name in names):
                # Before the walk gets there. A link can lead out of the directory.
                if not os.path.islink(inner):
                    os.chmod(inner, 0o700)
        shutil.rmtree(directory, ignore_errors=True)


def in_parallel(jobs, work):
    """Calls `work` in `jobs` threads, until each returns."""
    failed = []

    def guarded():
        try:
            work()
        except BaseException as error:
            failed.append(error)

    threads = [threading.Thread(target=guarded) for _ in range(jobs)]
    for thread in threads:
        thread.start()
    for thread in threads:
        # With a limit, because Python handles a signal only between two waits.
        while thread.is_alive():
            thread.join(0.2)
    if failed:
        raise failed[0]


def parts_for(count):
    """How many jobs of CI try `count` mutants. GitHub runs 20 jobs at once, and others need some."""
    return min(max(-(-count // 100), 6), 14)


def share(part, everything):
    index, count = map(int, part.split("/"))
    return everything[index - 1 :: count]


def reach(runner, part):
    """Runs every test of `part` without a mutant."""
    tests = share(part, read("tests.json"))
    left = collections.deque(tests)
    found, failed = {}, []

    def work():
        while True:
            try:
                test = left.popleft()
            except IndexError:
                return
            began = time.monotonic()
            passed, output, places = runner.run(0, test, 600)
            found[test["name"]] = {"seconds": round(time.monotonic() - began, 3), "places": places}
            if not passed:
                failed.append(test["name"])
                print(f"FAIL {test['name']}\n{output}")

    began = time.monotonic()
    in_parallel(runner.jobs, work)
    runner.sweep(0)
    write(f"reached-{part.replace('/', '-')}.json", {"tests": found, "failed": sorted(failed)})
    print(f"{time.monotonic() - began:.0f} s: {len(found)} tests, {len(failed)} failed")
    return not failed


def module_of(file):
    """The name of the module in `file`, such as `run::check`."""
    parts = Path(file).with_suffix("").parts[3:]
    return "::".join(parts[:-1] if parts[-1] == "mod" else parts)


def in_order(mutant, some, ways):
    """The tests `some` in the order in which `mutant` is tried with them, because the first failure ends
    the search, and not all of them run. The near ones come first: those with the name of its module, or of
    the one around that, in their own, in whatever crate or layer they are. Then the fastest ones take
    turns with those that know the file best: of all that get to the same places in it, which `ways` has
    for each file, one at a time, and first the one that gets to the most."""
    names = set(module_of(mutant["file"]).split("::")[-2:])
    is_far = {test["name"]: names.isdisjoint(test["name"].split(" ")[-1].split("::")[:-1]) for test in some}
    fast = sorted(some, key=lambda test: (is_far[test["name"]], test["seconds"]))
    turns, before = {}, collections.Counter()
    for test in sorted(some, key=lambda test: test["seconds"]):
        way = ways[mutant["file"]][test["name"]]
        turns[test["name"]] = (is_far[test["name"]], before[way], -len(way))
        before[way] += 1
    near = sorted(some, key=lambda test: (turns[test["name"]], test["seconds"]))
    return list({test["name"]: test for pair in zip(fast, near) for test in pair}.values())


def reached():
    """What the jobs of `reach` found, together."""
    return [json.loads(file.read_text()) for file in sorted(OUT.glob("reached-*.json"))]


def try_mutants(runner, part):
    """Tries the mutants of `part`, each with the tests that reach it."""
    mutants = read("mutants.json")
    file_of = {mutant["place"]: mutant["file"] for mutant in mutants}
    mutants = [mutant for mutant in mutants if not mutant["left"]]
    seconds, by_place = {}, collections.defaultdict(list)
    ways = collections.defaultdict(lambda: collections.defaultdict(frozenset))
    for found in reached():
        for name, test in found["tests"].items():
            seconds[name] = test["seconds"]
            for place in test["places"]:
                by_place[place].append(name)
                if place in file_of:
                    ways[file_of[place]][name] |= {place}
    tests = {test["name"]: {**test, "seconds": seconds.get(test["name"], 0)} for test in read("tests.json")}
    for mutant in mutants:
        some = [tests[name] for name in by_place[mutant["place"]]]
        mutant["tests"] = collections.deque(in_order(mutant, some, ways))
        mutant["count"], mutant["running"], mutant["spent"], mutant["by"] = len(some), 0, 0, None
    # The longest ones first, and each part gets some of them.
    mutants.sort(key=lambda mutant: -sum(test["seconds"] for test in mutant["tests"]))
    mutants = share(part, mutants)
    lock, results, began = threading.Lock(), [], time.monotonic()
    # The tests that noticed a mutant, for each file.
    noticed = collections.defaultdict(collections.Counter)

    def finish(mutant):
        runner.sweep(mutant["number"])
        ran = mutant["count"] - len(mutant["tests"])
        result = {"name": mutant["name"], "by": mutant["by"], "tests": mutant["count"], "ran": ran}
        result["seconds"] = round(time.monotonic() - mutant["began"], 1)
        results.append(result)
        by = f"caught {mutant['name']}: {mutant['by']}" if mutant["by"] else f"MISSED {mutant['name']}"
        print(f"{by} ({ran} of {mutant['count']} tests, {result['seconds']} s)")

    def is_over(mutant):
        """Whether no other test tries it. One that had enough goes on while this job had not."""
        has_enough = mutant["spent"] > ENOUGH and time.monotonic() - began > ENOUGH
        return mutant["by"] or not mutant["tests"] or has_enough

    def next_run():
        """A mutant that no test tries now, or else the one with the fewest."""
        some = [mutant for mutant in open_ones if not is_over(mutant)]
        if not some:
            return None
        mutant = min(some, key=lambda it: (it["spent"] > ENOUGH, it["running"], "began" not in it))
        mutant.setdefault("began", time.monotonic())
        mutant["running"] += 1
        # What noticed another fault in this file is likely to notice this one too.
        left = mutant["tests"]
        test = next((test for name, _ in noticed[mutant["file"]].most_common(10) for test in left if test["name"] == name), left[0])
        left.remove(test)
        mutant["spent"] += test["seconds"]
        return mutant, test

    open_ones = [mutant for mutant in mutants if mutant["tests"]]
    for mutant in mutants:
        if not mutant["tests"]:
            mutant["began"] = time.monotonic()
            finish(mutant)

    def work():
        while True:
            with lock:
                done = [mutant for mutant in open_ones if not mutant["running"] and is_over(mutant)]
                for mutant in done:
                    open_ones.remove(mutant)
            # Before the next one is chosen, which would count as running forever if this fails.
            for mutant in done:
                finish(mutant)
            with lock:
                chosen = next_run()
                is_end = not chosen and not open_ones
            if is_end:
                return
            if not chosen:
                time.sleep(0.02)
                continue
            mutant, test = chosen
            limit, start = MORE + TIMES * test["seconds"], time.monotonic()
            is_first = False
            try:
                passed, _, _ = runner.run(mutant["number"], test, limit)
                if not passed and not mutant["by"] and time.monotonic() - start < limit:
                    # Once more, because a test that fails by chance has noticed nothing.
                    passed, _, _ = runner.run(mutant["number"], test, limit)
                is_first = not passed
            finally:
                # Also if the runner was closed, or the other threads would wait for this test forever.
                with lock:
                    mutant["running"] -= 1
                    is_first = is_first and not mutant["by"]
                    if is_first:
                        mutant["by"] = test["name"]
                        noticed[mutant["file"]][test["name"]] += 1
            if is_first:
                runner.stop(mutant["number"])

    in_parallel(runner.jobs, work)
    write(f"tried-{part.replace('/', '-')}.json", results)
    print(f"{time.monotonic() - began:.0f} s: {len(results)} mutants, {runner.count} runs of a test")
    return True


# ---- report


def report():
    """Prints the summary of all jobs as Markdown."""
    print("## Mutants\n")
    if not (OUT / "tests.json").exists():
        print("The code with the mutants could not be built.")
        return False
    mutants = read("mutants.json")
    tried = {result["name"]: result for file in OUT.glob("tried-*.json") for result in json.loads(file.read_text())}
    ran = reached()
    failed = [name for found in ran for name in found["failed"]]
    not_run = {test["name"] for test in read("tests.json")} - {name for found in ran for name in found["tests"]}
    on = [mutant for mutant in mutants if not mutant["left"]]
    if not mutants:
        print("The change has no mutants.")
        for name in sorted(not_run | set(failed)):
            print(f"- `{name}` did not pass")
        return not (failed or not_run)
    results = [tried[it["name"]] for it in on if it["name"] in tried]
    lists = {
        "Caught": [it for it in results if it["by"]],
        "Missed": [it for it in results if not it["by"]],
        "Unviable": [it for it in mutants if it["left"] == "unviable"],
        "Left out": [it for it in mutants if it["left"] not in (None, "unviable")],
        "Not tried": [it for it in on if it["name"] not in tried],
    }
    print("| Mutants | " + " | ".join(lists) + " |")
    print("| --- " * (len(lists) + 1) + "|")
    print(f"| {len(mutants)} | " + " | ".join(str(len(some)) for some in lists.values()) + " |")

    def show(title, lines):
        if lines:
            print(f"\n### {title}\n")
            print("\n".join(f"- {line}" for line in lines))

    show("Failed without a mutant, so what they noticed proves nothing", [f"`{name}`" for name in failed])
    show("Did not run without a mutant", [f"`{name}`" for name in sorted(not_run)])
    show("Missed: no test notices these changes", [f"`{it['name']}`: {it['ran']} of the {it['tests']} tests that reach it ran" for it in lists["Missed"]])
    show("Not tried", [f"`{it['name']}`" for it in lists["Not tried"]])
    show("Left out, because they cannot be tried here", [f"`{it['name']}`: {it['left']}" for it in lists["Left out"]])
    return not (failed or lists["Missed"] or lists["Not tried"] or not_run)


# ---- all steps


def is_same(one, other):
    """Whether two files have the same content and permissions. A link is its own content."""
    if one.is_symlink() or other.is_symlink():
        return one.is_symlink() and other.is_symlink() and os.readlink(one) == os.readlink(other)
    return other.is_file() and one.stat().st_mode == other.stat().st_mode and filecmp.cmp(one, other, shallow=False)


def copied():
    """Copies the code, so that nobody meets the mutants in it. The place is always the same one, so that
    the next run builds less."""
    root = Path(subprocess.run(["git", "rev-parse", "--show-toplevel"], stdout=subprocess.PIPE, text=True, check=True).stdout.strip())
    copy = root / "target" / "mutants" / "code"
    listed = subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=root, stdout=subprocess.PIPE, text=True, check=True)
    # A repository inside of this one is listed as a directory, and a deleted file is listed too.
    files = {name for name in listed.stdout.split("\0") if (root / name).is_symlink() or (root / name).is_file()}
    for directory, _, names in os.walk(copy, topdown=False):
        inside = Path(directory).relative_to(copy)
        if inside.parts[:1] in (("target",), ("mutants.out",)):
            continue
        for name in names:
            if str(inside / name) not in files:
                (copy / inside / name).unlink()
        # Cargo refuses an empty directory where it looks for crates.
        if not os.listdir(directory):
            os.rmdir(directory)
    for name in files:
        source, place = root / name, copy / name
        # A file that stays as it is keeps its time, so that Cargo does not build it again.
        if not is_same(source, place):
            place.parent.mkdir(parents=True, exist_ok=True)
            if place.is_dir() and not place.is_symlink():
                shutil.rmtree(place)
            place.unlink(missing_ok=True)
            shutil.copy(source, place, follow_symlinks=False)
    os.environ["CARGO_TARGET_DIR"] = str(root / "target" / "mutants" / "target")
    return copy


def main(arguments):
    jobs = os.cpu_count()
    if "--jobs" in arguments:
        at = arguments.index("--jobs")
        jobs = int(arguments[at + 1])
        del arguments[at : at + 2]
    is_part = len(arguments) == 2 and re.fullmatch(r"[1-9]\d*/[1-9]\d*", arguments[1])
    if arguments == ["report"]:
        return report()
    if len(arguments) == 2 and arguments[0] == "build":
        build(changed_since(arguments[1]), needs_tests=True)
        count = sum(not mutant["left"] for mutant in read("mutants.json"))
        pack()
        if output := os.environ.get("GITHUB_OUTPUT"):
            with open(output, "a") as file:
                print(f"any={str(count > 0).lower()}", file=file)
                print(f"parts={list(range(1, parts_for(count) + 1))}", file=file)
        return True
    if arguments[:1] not in (["reach"], ["try"]) and len(arguments) == 1 and not arguments[0].startswith("-"):
        diff = changed_since(arguments[0])
        os.chdir(copied())
        build(diff, needs_tests=False)
        parts = [(reach, "1/1"), (try_mutants, "1/1")]
    elif is_part and arguments[0] in ("reach", "try"):
        if PACKED.exists() and not Path("target").exists():
            subprocess.run(["tar", "-xf", PACKED], check=True)
        parts = [(reach if arguments[0] == "reach" else try_mutants, arguments[1])]
    else:
        print("usage: scripts/mutants.py BASE [--jobs N] | build BASE | reach I/N | try I/N | report", file=sys.stderr)
        sys.exit(64)
    runner = Runner(jobs)
    try:
        passed = [step(runner, part) for step, part in parts]
    finally:
        runner.close()
    return report() if len(parts) == 2 else all(passed)


if __name__ == "__main__":
    for number in (signal.SIGHUP, signal.SIGTERM):
        signal.signal(number, lambda number, _: sys.exit(128 + number))
    # Each line at once, also in the log of a job.
    sys.stdout.reconfigure(line_buffering=True)
    try:
        sys.exit(0 if main(sys.argv[1:]) else 1)
    except KeyboardInterrupt:
        sys.exit(130)
