//! What `take_apart` finds in command lines.

use nook_shell::{Part, Word, take_apart};
use proptest::prelude::*;
use proptest::sample::select;

/// A command line, and the parts that it has: each command as its words in brackets, with
/// a `?` in front of a word that is not known, and other parts as `Reason(text)`.
macro_rules! cases {
    ($($line:literal => $parts:literal,)*) => { &[$(($line, $parts)),*] };
}

/// Every form that `take_apart` knows. A new way to write a command is a new line here.
const CASES: &[(&str, &str)] = cases! {
    // Lists and pipes.
    "" => "",
    "git push" => "[git][push]",
    "  git \t push  " => "[git][push]",
    "cd app && git push" => "[cd][app] [git][push]",
    "a; b || c | d & e |& f" => "[a] [b] [c] [d] [e] [f]",
    "a;b||c|d&e&&f" => "[a] [b] [c] [d] [e] [f]",
    "a\nb\n\n  c" => "[a] [b] [c]",
    "git \\\n  push \\\n\t--force" => "[git][push][--force]",
    "gi\\\nt pu\"\\\nsh\"" => "[git][push]",

    // Quotes, escapes, and comments.
    "echo \"git push\"" => "[echo][git push]",
    "echo 'a && b; $(c) `d` \\' e" => "[echo][a && b; $(c) `d` \\][e]",
    "'git' \"pu\"sh g\\it \\$x a\\ b ''" => "[git][push][git][$x][a b][]",
    "echo \"\\$a \\`b\\` \\\"c\\\" \\\\ \\n it's (d)\"" => "[echo][$a `b` \"c\" \\ \\n it's (d)]",
    "git push # && rm x" => "[git][push]",
    "# git push\nls#x a#b" => "[ls#x][a#b]",
    "a;#b\n#c" => "[a]",
    "echo é 'ü' \"ö\" \\ä日" => "[echo][é][ü][ö][ä日]",
    "echo a$ \"$\" $'a b' \"$'c'\"" => "[echo][a$][$][?$'a b'][$'c']",
    "echo a\\" => "[echo][a\\]",

    // Words that are not known before.
    "git $X \"${Y:-a b}\" -$1 $? $$ \"$@\" $*" => "[git][?$X][?\"${Y:-a b}\"][?-$1][?$?][?$$][?\"$@\"][?$*]",
    "echo $'\\x41' $'it\\'s' $\"a\"" => "[echo][?$'\\x41'][?$'it\\'s'][?$\"a\"]",
    "rm *.rs a? [ab] ~/x '*' \"?\" \\* HEAD~1" => "[rm][?*.rs][?a?][?[ab]][?~/x][*][?][*][HEAD~1]",
    "git {push,x} a{1..3} {} stash@{1} {a} }{ '{a,b}'" => "[git][?{push,x}][?a{1..3}][{}][stash@{1}][{a}][}{][{a,b}]",
    "[ -n a ] && b" => "[[][-n][a][]] [b]",
    "$X push" => "ProgramName($X push)",
    "\"$X\" push; b" => "ProgramName(\"$X\" push) [b]",
    "$(which git) push" => "[which][git] ProgramName($(which git) push)",
    "./bin/* a" => "ProgramName(./bin/* a)",

    // Variables and redirections.
    "X=1 Y+='a b' z[0]=2 git push" => "[git][push]",
    "_a_1=1 b; =1 c" => "[b] [=1][c]",
    "X=1" => "",
    "X=$(git push)" => "[git][push]",
    "x=(a \"$(b)\" # c\n d) e; f" => "[b] [e] [f]",
    "export x=(a); b" => "[export][?x=(a)] [b]",
    "1X=1 a" => "[1X=1][a]",
    "a-b=1 a" => "[a-b=1][a]",
    "git push >a 2>&1 <b >>c 2>>d &>e &>>f >|g <>h 3<&- >&2 x" => "[git][push][x]",
    ">a git push" => "[git][push]",
    "echo {}>b 1a>c" => "[echo][{}][1a]",
    "echo 2 > a" => "[echo][2]",
    "a > $(b) <<< \"$(c)\"" => "[b] [c] [a]",
    "a <(b) > >(c x)" => "[b] [c][x] [a][?<(b)]",

    // Substitutions.
    "echo $(git push) x" => "[git][push] [echo][?$(git push)][x]",
    "echo \"a $(git push \"b)\") c\"" => "[git][push][b)] [echo][?\"a $(git push \"b)\") c\"]",
    "echo $(a $(b; c) | d)" => "[b] [c] [a][?$(b; c)] [d] [echo][?$(a $(b; c) | d)]",
    "echo $( (a); b )" => "[a] [b] [echo][?$( (a); b )]",
    "echo `git push`" => "[git][push] [echo][?`git push`]",
    "echo \"`a \\\"b c\\\"`\" `d \\`e\\` \\$f \\\\g \\h`" => "[a][b c] [e] [d][?`e`][?$f][g][h] [echo][?\"`a \\\"b c\\\"`\"][?`d \\`e\\` \\$f \\\\g \\h`]",
    "echo `a \\\"b`" => "[a][\"b] [echo][?`a \\\"b`]",
    "echo ${x:-$(git push)} ${y:-'}'} ${z:-\"}\"} a" => "[git][push] [echo][?${x:-$(git push)}][?${y:-'}'}][?${z:-\"}\"}][a]",
    "echo \"${x:-it's}\" $(a)" => "[a] [echo][?\"${x:-it's}\"][?$(a)]",
    "echo \"${x:-\"$(a)\"}'\" b" => "[a] [echo][?\"${x:-\"$(a)\"}'\"][b]",
    "echo $(( (1 + 2) * $(a) )) b" => "[a] [echo][?$(( (1 + 2) * $(a) ))][b]",
    "echo $(case x in a) b;; (c) d; esac) e" => "[b] [d] [echo][?$(case x in a) b;; (c) d; esac)][e]",
    "echo $(a # )\n)" => "[a] [echo][?$(a # )\n)]",

    // Subshells, groups, loops, and conditions.
    "(cd app; git push) > x" => "[cd][app] [git][push]",
    "((a); (b))" => "Syntax(((a); (b))) [b]",
    "( (a); (b)); c" => "[a] [b] [c]",
    "{ git push; } 2>&1 | a" => "[git][push] [a]",
    "echo { a; }" => "[echo][{][a] Syntax(echo { a; })",
    "if a; then b; elif c; then d; else e; fi; f" => "[a] [b] [c] [d] [e] [f]",
    "if ! git diff; then git push; fi" => "[git][diff] [git][push]",
    "while a; do b; done < x; until c; do d; done" => "[a] [b] [c] [d]",
    "for x in a $(b) c; do git push $x; done" => "[b] [git][push][?$x]",
    "for x do git push; done; for x; do a; done" => "[git][push] [a]",
    "for x\nin a do\ndo b; done; for x\ndo c; done" => "[b] [c]",
    "for ((i = 0; i < 3; i++)); do a; done; for ((;;)) do b; done" => "[a] [b]",
    "select x in a b; do c; done" => "[c]",
    "case $x in a|\"b c\") git push;; (d) e ;& f) g ;;& *) h; esac; i" => "[git][push] [e] [g] [h] [i]",
    "case $(a) # b\nin\n # c\n b)\n c\n ;;\nesac\nd" => "[a] [c] [d]",
    "case x in esac; a" => "[a]",
    "case x in (esac) a;; esac; b" => "[a] [b]",
    "f() { git push; }; f" => "[git][push] [f]",
    "f ( ) (a); function g { b; }; function h ( ) { c; }" => "[a] [b] [c]",
    "((i++)); ((i < $(a))) && b" => "[a] [b]",
    "[[ -n $(a) && ( b < c || d =~ ^(e|f)$ ) ]] && git push" => "[a] [git][push]",
    "! git push; coproc a" => "[git][push] [a]",
    "echo if then { ! case [[ time" => "[echo][if][then][{][!][case][[[][time]",
    "'if' a; \\time b" => "[if][a] [time][b] [b]",

    // Here-documents.
    "cat <<EOF\ngit push\nEOF\nls" => "[cat] [ls]",
    "cat <<EOF && a\n$(git push) `b` \"$(c)\" it's $'\nEOF\nls" => "[cat] [a] [git][push] [b] [c] [ls]",
    "cat <<'EOF'\n$(git push)\nEOF\nls" => "[cat] [ls]",
    "cat <<E\\OF; b\n$(git push)\nEOF" => "[cat] [b]",
    "cat <<-EOF\n\tgit push\n\t\tEOF\nls" => "[cat] [ls]",
    "cat <<EOF\n\tEOF\nEOF\nls" => "[cat] [ls]",
    "cat <<A <<B\n$(a)\nA\n$(b)\nB\nc" => "[cat] [a] [b] [c]",
    "cat <<EOF\nls" => "[cat]",
    "git commit -m \"$(cat <<'EOF'\nit's `a`)\nEOF\n)\" && git push" => "[cat] [git][commit][-m][?\"$(cat <<'EOF'\nit's `a`)\nEOF\n)\"] [git][push]",

    // Shells.
    "sh -c \"git push\"" => "[sh][-c][git push] [git][push]",
    "/bin/bash -lc 'cd a && git push' b c" => "[/bin/bash][-lc][cd a && git push][b][c] [cd][a] [git][push]",
    "bash -euo pipefail --norc -c 'a'" => "[bash][-euo][pipefail][--norc][-c][a] [a]",
    "sh -c \"sh -c 'git push'\"" => "[sh][-c][sh -c 'git push'] [sh][-c][git push] [git][push]",
    "sh -c \"git $X\"" => "[sh][-c][?\"git $X\"] Script(sh -c \"git $X\")",
    "sh -c" => "[sh][-c] StandardInput(sh -c)",
    "bash a.sh b" => "[bash][a.sh][b] ScriptFile(bash a.sh b)",
    "bash <(a)" => "[a] [bash][?<(a)] ScriptFile(bash <(a))",
    "a | sh" => "[a] [sh] StandardInput(sh)",
    "sh <<'EOF'\ngit push\nEOF" => "[sh] [git][push]",
    "sudo -n bash -s a <<EOF && b\ngit \\$X\nEOF\nc" => "[sudo][-n][bash][-s][a] [bash][-s][a] [b] [git][?$X] [c]",
    "sh <<EOF\ngit push $X\nEOF" => "[sh] StandardInput(sh)",
    "sh <<A <<B\na\nA\nb\nB" => "[sh] [b]",
    "sh <<A; sh <<B\na\nA\nb\nB" => "[sh] [sh] [a] [b]",
    "sh <<A 2>&1\na\nA" => "[sh] [a]",
    "sh 2>&1 <<A\na\nA" => "[sh] [a]",
    "sh 3<<A\na\nA" => "[sh] StandardInput(sh)",
    "sh <<A < b\na\nA" => "[sh] StandardInput(sh)",
    "a <<A | sh\nb\nA" => "[a] [sh] StandardInput(sh)",
    "a <<A; sh\nb\nA" => "[a] [sh] StandardInput(sh)",
    "sh <<A" => "[sh]",
    "xargs -I% sh <<A\na\nA" => "[xargs][-I%][sh] [sh] StandardInput(sh)",
    "find . -exec sh \\; <<A\na\nA" => "[find][.][-exec][sh][;] [sh] StandardInput(sh)",
    "bash -s -- a < b" => "[bash][-s][--][a] StandardInput(bash -s -- a)",
    "bash --version" => "[bash][--version]",
    "bash --new a" => "[bash][--new][a] Option(bash --new a)",
    "eval \"git push\"" => "[eval][git push] Script(eval git push)",
    "trap 'a' EXIT; alias a=b" => "[trap][a][EXIT] Script(trap a EXIT) [alias][a=b] Script(alias a=b)",
    "source a; . b" => "[source][a] ScriptFile(source a) [.][b] ScriptFile(. b)",

    // Programs that run another command.
    "env X=1 a.b=2 git push" => "[env][X=1][a.b=2][git][push] [git][push]",
    "env - -i -uX --unset Y -- Z=$A git push" => "[env][-][-i][-uX][--unset][Y][--][?Z=$A][git][push] [git][push]",
    "env" => "[env]",
    "env -S 'git push'" => "[env][-S][git push] Option(env -S git push)",
    "env \"$X=\" a" => "[env][?\"$X=\"][a] ProgramName(\"$X=\" a)",
    "sudo git push" => "[sudo][git][push] [git][push]",
    "sudo -nu root --prompt= X=1 git push -u a" => "[sudo][-nu][root][--prompt=][X=1][git][push][-u][a] [git][push][-u][a]",
    "sudo --preserve-env=A,B --user=$X -g$Y git push" => "[sudo][--preserve-env=A,B][?--user=$X][?-g$Y][git][push] [git][push]",
    "sudo -l git push" => "[sudo][-l][git][push]",
    "sudo -i" => "[sudo][-i] Option(sudo -i)",
    "sudo -n-b a" => "[sudo][-n-b][a] Option(sudo -n-b a)",
    "sudo -u" => "[sudo][-u] Option(sudo -u)",
    "sudo $X git push" => "[sudo][?$X][git][push] ProgramName($X git push)",
    "a | xargs -0 -n1 git add" => "[a] [xargs][-0][-n1][git][add] [git][add][?{}]",
    "xargs -I% git push % a%b c" => "[xargs][-I%][git][push][%][a%b][c] [git][push][?%][?a%b][c]",
    "xargs -J @ a @ b" => "[xargs][-J][@][a][@][b] Option(xargs -J @ a @ b)",
    "xargs -I $X a b" => "[xargs][-I][?$X][a][b] ProgramName(a b)",
    "xargs -I {} {} push" => "[xargs][-I][{}][{}][push] ProgramName({} push)",
    "xargs sh -c" => "[xargs][sh][-c] [sh][-c][?{}] Script(sh -c {})",
    "xargs" => "[xargs] [echo][?{}]",
    "nohup git push &" => "[nohup][git][push] [git][push]",
    "time git push" => "[git][push]",
    "time -p git push" => "[git][push]",
    "time -v git push" => "[time][-v][git][push] [git][push]",
    "\\time git push" => "[time][git][push] [git][push]",
    "/usr/bin/time -o a git push" => "[/usr/bin/time][-o][a][git][push] [git][push]",
    "time { a; }; time -p (b); time for x in c; do d; done" => "[a] [b] [d]",
    "exec -a x git push; exec > a" => "[exec][-a][x][git][push] [git][push] [exec]",
    "command git push; command -v git" => "[command][git][push] [git][push] [command][-v][git]",
    "builtin eval a" => "[builtin][eval][a] [eval][a] Script(eval a)",
    "nice -n 5 git push" => "[nice][-n][5][git][push] [git][push]",
    "timeout -k 5 1m git push; timeout" => "[timeout][-k][5][1m][git][push] [git][push] [timeout]",
    "sudo env X=1 nohup sh -c 'git push'" => "[sudo][env][X=1][nohup][sh][-c][git push] [env][X=1][nohup][sh][-c][git push] [nohup][sh][-c][git push] [sh][-c][git push] [git][push]",
    "find . -name '*.rs' -exec git add {} \\; -print" => "[find][.][-name][*.rs][-exec][git][add][{}][;][-print] [git][add][?{}]",
    "find . -exec a b + {} + -execdir c ';' -ok d \\; -okdir e \\;" => "[find][.][-exec][a][b][+][{}][+][-execdir][c][;][-ok][d][;][-okdir][e][;] [a][b][+][?{}] [c] [d] [e]",
    "find . -exec sh -c 'git push' {} \\;" => "[find][.][-exec][sh][-c][git push][{}][;] [sh][-c][git push][?{}] [git][push]",
    "find . -name a" => "[find][.][-name][a]",

    // Programs that run code in their arguments, or on another machine.
    "python -c 'a b'" => "[python][-c][a b] Script(python -c a b)",
    "/usr/bin/python3 -W ignore -Bc a --help" => "[/usr/bin/python3][-W][ignore][-Bc][a][--help] Script(/usr/bin/python3 -W ignore -Bc a --help)",
    "python3 a.py -c b; python3 -m pytest -c b; python3" => "[python3][a.py][-c][b] [python3][-m][pytest][-c][b] [python3]",
    "python3 <<'A'\na $b\nA" => "[python3] Code([a $b\n])",
    "env X=1 python3 -u - --b c <<A\na\nA" => "[env][X=1][python3][-u][-][--b][c] [python3][-u][-][--b][c] Code([a\n])",
    "python3 - <<A\n$a\nA" => "[python3][-] Code([?$a\n])",
    "python3 a.py <<A\na\nA" => "[python3][a.py]",
    "python3 -c a <<A\nb\nA" => "[python3][-c][a] Script(python3 -c a)",
    "python3 - < a" => "[python3][-]",
    "python3 --new a" =>"[python3][--new][a] Option(python3 --new a)",
    "node -e a; node --eval=a; node -pe a; node --print a; node -r b -p a" => "[node][-e][a] Script(node -e a) [node][--eval=a] Script(node --eval=a) [node][-pe][a] Script(node -pe a) [node][--print][a] Script(node --print a) [node][-r][b][-p][a] Script(node -r b -p a)",
    "node --test --max-old-space-size=9 a.js -e b" => "[node][--test][--max-old-space-size=9][a.js][-e][b]",
    "ruby -I lib -ne a; ruby a.rb -e b" => "[ruby][-I][lib][-ne][a] Script(ruby -I lib -ne a) [ruby][a.rb][-e][b]",
    "perl -MJSON -i -pe a; perl -E a; perl a.pl -e b" => "[perl][-MJSON][-i][-pe][a] Script(perl -MJSON -i -pe a) [perl][-E][a] Script(perl -E a) [perl][a.pl][-e][b]",
    "ssh -p 22 host a b; ssh host 'a; b'" => "[ssh][-p][22][host][a][b] Script(ssh -p 22 host a b) [ssh][host][a; b] Script(ssh host a; b)",
    "ssh host; ssh -N -L 1:a:2 host; ssh -V a b" => "[ssh][host] [ssh][-N][-L][1:a:2][host] [ssh][-V][a][b]",

    // What is not complete. The commands in it are found all the same.
    "git push; echo 'a" => "[git][push] Syntax(git push; echo 'a) [echo][a]",
    "git push \"a" => "Syntax(git push \"a) [git][push][a]",
    "git push $'a" => "Syntax(git push $'a) [git][push][?$'a]",
    "git push `a" => "Syntax(git push `a) [a] [git][push][?`a]",
    "git push $(a" => "[a] Syntax(git push $(a) [git][push][?$(a]",
    "git push ${a" => "Syntax(git push ${a) [git][push][?${a]",
    "echo $((1); git push" => "Syntax(echo $((1); git push) [echo][?$((1)] [git][push]",
    "echo ${ git push; }" => "Syntax(echo ${ git push; }) [echo][?${ git push; }]",
    "git push\n)" => "[git][push] Syntax(git push\n))",
    "(git push" => "[git][push] Syntax((git push)",
    "if a; then git push" => "[a] [git][push] Syntax(if a; then git push)",
    "a; fi; git push; }" => "[a] Syntax(a; fi; git push; }) [git][push]",
    "echo $(if a) b" => "[a] Syntax(echo $(if a) b) [b] [echo][?$(if a) b]",
    "echo (git push)" => "Syntax(echo (git push)) [echo] [git][push]",
    "a ;; git push" => "[a] Syntax(a ;; git push) [git][push]",
    "case a b; git push" => "Syntax(case a b; git push) [b] [git][push]",
    "case a in b; git push" => "Syntax(case a in b; git push) [git][push]",
    "[[ a; git push" => "Syntax([[ a; git push)",
    "x=(a; git push" => "Syntax(x=(a; git push) [git][push]",
    "git push >" => "Syntax(git push >) [git][push]",
};

/// The parts as `CASES` has them.
fn shown(line: &str) -> String {
    let word = |word: &Word| match word {
        Word::Known(text) => format!("[{text}]"),
        Word::Unknown(written) => format!("[?{written}]"),
    };
    let parts: Vec<String> = take_apart(line)
        .iter()
        .map(|part| match part {
            Part::Command(words) => words.iter().map(word).collect(),
            Part::Unknown { reason, text } => format!("{reason:?}({text})"),
            Part::Code(code) => format!("Code({})", word(code)),
        })
        .collect();
    parts.join(" ")
}

#[test]
fn every_command_line_has_the_expected_parts() {
    let wrong: Vec<String> = CASES
        .iter()
        .map(|(line, expected)| (line, expected, shown(line)))
        .filter(|(_, expected, found)| *expected != found)
        .map(|(line, expected, found)| {
            format!("{line}\n  expected: {expected}\n  found:    {found}\n")
        })
        .collect();
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

fn is_unknown(part: &Part) -> bool {
    matches!(part, Part::Unknown { .. })
}

fn is_push(part: &Part) -> bool {
    let push = ["git", "push"].map(|word| Word::Known(word.to_owned()));
    *part == Part::Command(push.to_vec())
}

fn in_single_quotes(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Lines longer than any that a person or an agent writes.
const LONG: usize = 50_000;

/// What means something to the shell or to `take_apart`.
const FRAGMENTS: &[&str] = &[
    " ",
    "\n",
    "\t",
    "\\",
    "'",
    "\"",
    "`",
    "$",
    "$(",
    "$((",
    "${",
    "}",
    "(",
    ")",
    "((",
    "))",
    "{ ",
    "; }",
    ";",
    ";;",
    "&",
    "&&",
    "|",
    "<",
    ">",
    "<(",
    "<<E\n",
    "\nE\n",
    "<<-E",
    "#",
    "=",
    "x=(",
    "a",
    "é",
    "[",
    "]",
    "[[ ",
    " ]]",
    "*",
    "~",
    "{a,b}",
    "if ",
    "then ",
    "fi\n",
    "for ",
    "in ",
    "do ",
    "done;",
    "while ",
    "case ",
    "case a in ",
    "esac ",
    "function ",
    "f() ",
    "time ",
    "sudo ",
    "env ",
    "xargs ",
    "sh -c ",
    "eval ",
    "find ",
    "-exec ",
    "-I ",
    "- ",
    "-- ",
    "{} ",
    "+ ",
    "\\;",
    "$'",
];

/// Nothing here measures the time, because that depends on the machine. The test takes
/// seconds, and would take minutes if the time grew with the square of the length.
#[test]
fn a_long_line_is_taken_apart() {
    for first in FRAGMENTS {
        for second in ["", " ", "a ", "; ", ") ", "\n"] {
            let fragment = format!("{first}{second}");
            let line = fragment.repeat(LONG / 10 / fragment.len());
            let _ = take_apart(&line);
        }
        let _ = take_apart(&first.repeat(LONG / first.len()));
    }
}

#[test]
fn what_is_nested_too_deeply_is_said_to_be_unknown() {
    for (open, close) in [
        ("$(", ")"),
        ("\"$(", ")\""),
        ("${x:-", "}"),
        ("x=(", ")"),
        ("sudo ", ""),
        ("find -exec ", ""),
        ("sh <<'E'\n", ""),
    ] {
        let line = |depth| format!("{}git push{}", open.repeat(depth), close.repeat(depth));
        let deep = take_apart(&line(10_000));
        let count = |text: &str| shown(&line(10_000)).matches(text).count();
        assert!(deep.iter().any(is_unknown), "{open}");
        assert_eq!(count("TooDeep("), 1, "{open}");
        assert_eq!(count("Syntax("), 0, "{open}");
    }
    // Blocks need no stack, so they can be nested as deeply as they like.
    let blocks = format!("{}git push{}", "( ".repeat(10_000), ")".repeat(10_000));
    assert_eq!(shown(&blocks), "[git][push]");
    assert_eq!(
        shown(&format!("{}git push", "$(".repeat(8)))
            .matches("TooDeep")
            .count(),
        0
    );
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    /// The test ends, so `take_apart` returned, and without a panic.
    #[test]
    fn any_text_is_taken_apart(text in any::<String>()) {
        let _ = take_apart(&text);
    }

    #[test]
    fn any_syntax_is_taken_apart(fragments in prop::collection::vec(select(FRAGMENTS), 0..60)) {
        let _ = take_apart(&fragments.concat());
    }

    #[test]
    fn quoted_words_stay_as_they_are(
        commands in prop::collection::vec(prop::collection::vec("[^\0]{0,8}", 0..4), 1..5),
        separator in select(vec!["; ", " && ", " || ", " | ", " & ", "\n"]),
    ) {
        let lines: Vec<String> = commands
            .iter()
            .map(|words| words.iter().fold("run".to_owned(), |line, word| {
                format!("{line} {}", in_single_quotes(word))
            }))
            .collect();
        let expected: Vec<Part> = commands
            .iter()
            .map(|words| {
                let words = words.iter().cloned().map(Word::Known);
                Part::Command([Word::Known("run".to_owned())].into_iter().chain(words).collect())
            })
            .collect();
        prop_assert_eq!(take_apart(&lines.join(separator)), expected);
    }

    /// However a command is wrapped, it is found, and nothing is said to be unknown.
    #[test]
    fn a_command_is_found_in_what_is_around_it(around in prop::collection::vec(0..12, 0..6)) {
        let line = around.iter().fold("git push".to_owned(), |line, form| match form {
            0 => format!("a; {line}; b"),
            1 => format!("( {line} )"),
            2 => format!("{{ {line}; }}"),
            // With a space, because `$((` starts arithmetic.
            3 => format!("echo \"a $( {line}) b\""),
            4 => format!("if a; then {line}; fi"),
            5 => format!("for x in a b; do {line}; done"),
            6 => format!("case a in b) {line};; esac"),
            7 => format!("sh -c {}", in_single_quotes(&line)),
            8 => format!("sudo -n bash -c {}", in_single_quotes(&line)),
            9 => format!("find . -exec sh -c {} \\;", in_single_quotes(&line)),
            // The end is longer than that of a here-document inside of it.
            10 => {
                let end = "E".repeat(line.len());
                format!("{{ cat <<{end}\n$( {line})\n{end}\n}}")
            }
            _ => format!("f() {{ {line}; }}"),
        });
        let parts = take_apart(&line);
        prop_assert!(parts.iter().any(is_push), "{line}\n{parts:?}");
        prop_assert!(!parts.iter().any(is_unknown), "{line}\n{parts:?}");
    }
}
