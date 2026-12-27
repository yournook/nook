use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::agent::write_executable;
use crate::git::{git, without_maintenance};
use crate::process::output;
use crate::repo::TestRepo;
use crate::shared::{copy, once};
use crate::shell::wait_while_exists;

/// What stands in for `gh`. It knows the requests that nook sends, and refuses a pull
/// request as GitHub does. The title is the last field of the request.
///
/// What it says about a pull request is put together when it is asked: the commits and
/// whether they conflict come from the repository, and the rest from files that hold what
/// a test has set. Checks belong to the commit that they were set for.
const GH: &str = r#"#!/bin/sh
set -eu
dir='{dir}'
echo "$*" >> "$dir/requests"
if [ -e "$dir/logged-out" ]; then
    echo 'To get started with GitHub CLI, please run:  gh auth login' >&2
    exit 4
fi
refuse() {
    echo "gh: Validation Failed (HTTP 422)" >&2
    echo "$1" >&2
    exit 1
}
# The file $1 gets its name once all of $2 is in it, because a test or another gh may read
# it at any moment. What is added to a file ends with a newline, see FakeGitHub::lines.
write_whole() {
    printf '%s' "$2" > "$dir/partial.$$"
    mv -f -- "$dir/partial.$$" "$1"
}
is_open() {
    [ -e "$1" ] && [ "$(cat "${1%.json}.head")" = "$2" ] && [ ! -e "${1%.json}.state" ]
}
# What follows starts no process for what the shell can do itself, because every test that follows a
# pull request asks often.
#
# Sets `part` to the line in the file $pull.$1, or to $2 if there is no such file.
part() {
    part=$2
    # `read` fails for a line without a newline, but has it then.
    if [ -e "$pull.$1" ]; then IFS= read -r part < "$pull.$1" || :; fi
}
in_app() { git --git-dir="$dir/app.git" "$@"; }
# Sets `commit` to that of the branch $1. Only git can read it once it is packed.
commit_of() {
    if [ -e "$dir/app.git/refs/heads/$1" ]; then
        read -r commit < "$dir/app.git/refs/heads/$1"
    else
        commit=$(in_app rev-parse "refs/heads/$1")
    fi
}
# Whether $1 and $2 have no conflict. Git decides that once for the same two commits, unless it
# fails, which is more than 1.
merges() {
    known="$dir/merge-$1-$2"
    [ ! -e "$known.clean" ] || return 0
    [ ! -e "$known.conflict" ] || return 1
    code=0
    in_app merge-tree --write-tree "$1" "$2" > /dev/null || code=$?
    case $code in
    0) : > "$known.clean" ;;
    1) : > "$known.conflict" ;;
    esac
    return "$code"
}
status() {
    part head ''
    commit_of "$part"
    part merged-head "$commit"
    head=$part
    if [ -e "$dir/undecided" ]; then
        mergeable=UNKNOWN merge_state=UNKNOWN
    elif merges "$head" "$base"; then
        mergeable=MERGEABLE merge_state=CLEAN
    else
        mergeable=CONFLICTING merge_state=DIRTY
    fi
    part state OPEN
    printf '"state":"%s","mergeable":"%s","headRefOid":"%s",' "$part" "$mergeable" "$head"
    part draft false
    printf '"isDraft":%s,"mergeStateStatus":"%s","reviewDecision":null,' "$part" "$merge_state"
    part base main
    printf '"baseRefName":"%s","baseRef":{"target":{"oid":"%s"}},' "$part" "$base"
    part opinions "$none"
    printf '"latestOpinionatedReviews":%s,' "$part"
    part reviews "$none"
    printf '"reviews":%s,' "$part"
    part threads "$none"
    printf '"reviewThreads":%s,' "$part"
    part comments "$none"
    printf '"comments":%s,' "$part"
    part "checks-$head" null
    printf '"commits":{"nodes":[{"commit":{"oid":"%s","statusCheckRollup":%s}}]}' "$head" "$part"
}
# Adds an error at the path $3 if GitHub cannot read something in the pull request or the issue
# $2, as $1 says. What was sent of it looks whole.
hole() {
    if [ -e "$dir/broken-$1" ] && [ "$(cat "$dir/broken-$1")" = "$2" ]; then
        errors="$errors${errors:+,}{\"type\":\"INTERNAL\",\"message\":\"A part is missing\",\"path\":$3}"
    fi
}
pulls() {
    none='{"pageInfo":{"hasNextPage":false,"hasPreviousPage":false},"nodes":[]}'
    separator=''
    commit_of main
    base=$commit
    for pull in "$dir"/pulls/*.json; do
        pull=${pull%.json}
        number=${pull##*/}
        case "$request" in
        *"p$number: pullRequest(number: $number)"*)
            printf '%s"p%s":{%s}' "$separator" "$number" "$(status)"
            separator=','
            hole pull "$number" "[\"repository\",\"p$number\",\"reviews\"]"
            ;;
        esac
    done
}
# A cursor is the number of the page after it.
issues() {
    label=$(printf '%s' "$request" | sed 's/.*labels: \[\\"\([^"\\]*\)\\"\].*/\1/')
    case "$request" in
    *'after: null'*) page=1 ;;
    *) page=$(printf '%s' "$request" | sed 's/.*after: \\"\([0-9]*\)\\".*/\1/') ;;
    esac
    list="$dir/labeled/$label/$page.json"
    if [ "$repository" = yournook/app ] && [ -e "$list" ]; then
        list=$(cat "$list")
    else
        list='{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[]}'
    fi
    printf '"issues":{"issues":%s}' "$list"
    if [ -e "$dir/broken-page" ] && [ "$(cat "$dir/broken-page")" = "$page" ]; then
        errors='{"type":"FORBIDDEN","path":["issues","issues","nodes",0,"blockedBy"]}'
    fi
}
named() {
    for number in $(printf '%s' "$request" | grep -o 'i[0-9]*: issue(' | tr -dc '0-9\n'); do
        echo "$number" >> "$dir/named"
        issue="$dir/labeled/$number.json"
        if [ -e "$dir/broken-issue" ] && [ "$(cat "$dir/broken-issue")" = "$number" ]; then
            printf ',"i%s":null' "$number"
            broken=$(printf '{"type":"FORBIDDEN","path":["named","i%s"]}' "$number")
            errors="$errors${errors:+,}$broken"
        elif [ -e "$issue" ]; then
            printf ',"i%s":%s' "$number" "$(cat "$issue")"
        else
            printf ',"i%s":null' "$number"
            missing=$(printf '{"type":"NOT_FOUND","path":["named","i%s"]}' "$number")
            errors="$errors${errors:+,}$missing"
        fi
    done
}
# The labels of closed pull requests, what was said on them, and the issues that their tasks are
# from.
closed() {
    for number in $(printf '%s' "$request" | grep -o 'pull[0-9]*: pullRequest(' | tr -dc '0-9\n'); do
        pull="$dir/pulls/$number"
        part state OPEN
        printf ',"pull%s":{"state":"%s",' "$number" "$part"
        part labels '{"nodes":[]}'
        printf '"labels":%s,' "$part"
        part labeled '{"nodes":[]}'
        printf '"timelineItems":%s}' "$part"
        hole pull "$number" "[\"closed\",\"pull$number\",\"labels\"]"
        part said null
        printf ',"said%s":%s' "$number" "$part"
        hole said "$number" "[\"closed\",\"said$number\",\"timelineItems\",\"nodes\",1]"
    done
    for number in $(printf '%s' "$request" | grep -o 'task[0-9]*: issue(' | tr -dc '0-9\n' | sort -u); do
        issue="$dir/labeled/$number.json"
        why=NOT_FOUND
        if [ -e "$dir/forbidden-issues" ]; then why=FORBIDDEN; fi
        if [ -e "$issue" ] && [ $why = NOT_FOUND ]; then
            printf ',"task%s":%s' "$number" "$(cat "$issue")"
            hole task "$number" "[\"closed\",\"task$number\",\"timelineItems\",\"nodes\",0]"
        else
            printf ',"task%s":null' "$number"
            missing=$(printf '{"type":"%s","path":["closed","task%s"]}' "$why" "$number")
            errors="$errors${errors:+,}$missing"
        fi
    done
    if [ -e "$dir/broken-closed" ]; then
        broken='{"type":"FORBIDDEN","path":["closed"]}'
        errors="$errors${errors:+,}$broken"
    fi
}
# The comments of an issue that has a page of its own, two at once. A cursor is the ID that
# they come after.
commented() {
    number=$(printf '%s' "$request" | sed 's/.*issue(number: \([0-9]*\)).*/\1/')
    name=$(cat "$dir/renamed" 2> /dev/null || printf yournook/app)
    printf '"report":{"nameWithOwner":"%s",' "$name"
    issue="$dir/issues/issue-$number.json"
    if [ ! -e "$issue" ]; then
        printf '"issue":null}'
        errors='{"type":"NOT_FOUND","path":["report","issue"]}'
        return
    fi
    case "$request" in
    *'after: null'*) after=0 ;;
    *) after=$(printf '%s' "$request" | sed 's/.*after: \\"\([0-9]*\)\\".*/\1/') ;;
    esac
    page=$(sed 's/.*"html_url":"\([^"]*\)".*/\1/' "$issue")
    now=${page##*/}
    place=${page#https://github.com/}
    place=${place%/issues/*}
    [ "$place" != yournook/app ] || place=$name
    printf '"issue":{"number":%s,"repository":{"nameWithOwner":"%s"},"comments":{"nodes":[' \
        "$now" "$place"
    given=0 more=false
    for comment in "$dir/commented/$number"/*.body; do
        [ -e "$comment" ] || continue
        id=${comment##*/}
        id=${id%.body}
        [ "$id" -gt "$after" ] || continue
        if [ "$given" = 2 ]; then
            more=true
            break
        fi
        [ "$given" = 0 ] || printf ','
        given=$((given + 1)) last=$id ours=true
        [ ! -e "${comment%.body}.foreign" ] || ours=false
        changes=$ours
        [ ! -e "$dir/changes-all" ] || changes=true
        printf '{"url":"%s#issuecomment-%s","viewerDidAuthor":%s,"viewerCanUpdate":%s,"body":%s}' \
            "$page" "$id" "$ours" "$changes" "$(cat "$comment")"
    done
    printf '],"pageInfo":{"hasNextPage":%s,"endCursor":"%s"}}}}' "$more" "${last:-}"
}
# Ends as for something that is not there, or that the login must not see.
missing() {
    echo 'gh: Not Found (HTTP 404)' >&2
    exit 1
}
# Goes on only if there is an issue $1.
needs_issue() {
    if [ -e "$dir/issues/deleted-$1" ]; then
        echo 'gh: This issue was deleted (HTTP 410)' >&2
        exit 1
    fi
    [ -e "$dir/issues/issue-$1.json" ] || missing
}
# The label $1 as the repository has it. GitHub ignores the case.
label_named() {
    grep -ixF -- "$1" "$dir/repository-label" 2> /dev/null || printf '%s' "$1"
}
lose_answer() {
    if [ -e "$dir/loses-answers" ]; then
        echo 'gh: connection reset by peer' >&2
        exit 1
    fi
}
# Comes after an answer was written. Who asked has it only once this gh has ended.
hold_answer() {
    if [ -e "$dir/holds-answer" ] && mv "$dir/holds-answer" "$dir/holding.$$" 2> /dev/null; then
        held="$dir/held-$(cat "$dir/holding.$$")"
        mv "$dir/holding.$$" "$held"
        {wait_while_it_is_held}
    fi
}
# Ends with what the file $1 says, if there is one.
unless_refused() {
    if [ -e "$dir/$1" ]; then
        echo "gh: $(cat "$dir/$1") (HTTP 403)" >&2
        exit 1
    fi
}
[ "$1 $2 $3" = 'api --hostname github.com' ]
if [ -e "$dir/renamed" ]; then
    name=$(cat "$dir/renamed")
    case "$4 $*" in
    "repos/$name/"*)
        path="repos/yournook/app/${4#"repos/$name/"}"
        shift 4
        set -- api --hostname github.com "$path" "$@"
        ;;
    # `gh` follows GitHub to the new name only if it has nothing to send again.
    'repos/yournook/app/'*'--input -')
        echo 'gh: Temporary Redirect (HTTP 307)' >&2
        exit 1
        ;;
    esac
fi
case "$4" in
graphql)
    [ "$5 $6" = '--input -' ]
    request=$(cat)
    if [ -e "$dir/hangs" ]; then
        touch "$dir/hanging"
        {wait_while_it_hangs}
    fi
    if [ -e "$dir/fails" ]; then
        cat "$dir/fails" >&2
        exit 1
    fi
    case "$request" in
    *mergeCommitAllowed*)
        printf '{"data":{"repository":%s}}' "$(cat "$dir/merge-methods")"
        exit
        ;;
    esac
    for name in issue fields; do
        case "$request" in
        *"fragment $name on "*"fragment $name on "*) refuse "Fragment $name is there twice" ;;
        *"...$name "*"fragment $name on "*) ;;
        *"...$name "*) refuse "Fragment $name is missing" ;;
        esac
    done
    repository=$(printf '%s' "$request" | sed 's/.*"name":"\([^"]*\)","owner":"\([^"]*\)".*/\2\/\1/
        y/ABCDEFGHIJKLMNOPQRSTUVWXYZ/abcdefghijklmnopqrstuvwxyz/')
    errors=''
    before=''
    printf '{"data":{'
    case "$request" in
    *'issues: repository('*)
        issues
        before=','
        ;;
    esac
    case "$repository $request" in
    'yournook/hidden '*'named: repository('*)
        # As for one that the user must not see.
        printf '%s"named":null' "$before"
        errors='{"type":"NOT_FOUND","path":["named"]}'
        before=','
        ;;
    *'named: repository('*)
        printf '%s"named":{"nameWithOwner":"%s"' "$before" "$repository"
        named
        printf '}'
        before=','
        ;;
    esac
    case "$request" in
    *'head: repository('*'refs/heads/main'*)
        commit_of main
        printf '%s"head":{"ref":{"target":{"oid":"%s"}}}' "$before" "$commit"
        before=','
        ;;
    *'head: repository('*)
        printf '%s"head":{"ref":null}' "$before"
        before=','
        ;;
    esac
    case "$request" in
    *'repository: repository('*)
        printf '%s"repository":{' "$before"
        pulls
        printf '}'
        before=','
        ;;
    *'report: repository('*) commented ;;
    esac
    case "$request" in
    *'closed: repository('*)
        printf '%s"closed":{"nameWithOwner":"%s"' "$before" "$repository"
        closed
        printf '}'
        ;;
    esac
    if [ -z "$errors" ]; then
        printf '}}'
        hold_answer
        exit
    fi
    printf '},"errors":[%s]}' "$errors"
    echo 'gh: No access' >&2
    exit 1
    ;;
'repos/yournook/app/actions/jobs/'*'/logs')
    job=${4%/logs}
    log="$dir/logs/${job##*/}"
    if [ -e "$dir/old-gh" ] && [ -n "${5-}" ]; then
        printf 'unknown flag: %s\n\nUsage:  gh api <endpoint> [flags]\n' "$5" >&2
        exit 1
    fi
    if [ ! -e "$log" ]; then
        echo 'gh: Not Found (HTTP 404)' >&2
        exit 1
    fi
    if [ ! -e "$dir/old-gh" ] && [ "${5-}" != --allow-escape-sequences ] &&
        grep -q "$(printf '\033')" "$log"; then
        echo 'the response contains terminal escape sequences;' \
            'pass --allow-escape-sequences to output it anyway' >&2
        exit 1
    fi
    cat "$log"
    hold_answer
    ;;
'repos/yournook/app/actions/runs/'*'/rerun-failed-jobs')
    [ "$5 $6" = '--method POST' ]
    run=${4%/rerun-failed-jobs}
    run=${run##*/}
    unless_refused "refuses-rerun-$run"
    echo "$run" >> "$dir/reruns"
    lose_answer
    echo '{}'
    ;;
'repos/yournook/app/actions/'*)
    [ "$#" = 4 ]
    if [ -e "$dir/hangs-jobs" ]; then
        touch "$dir/hanging-jobs"
        {wait_while_jobs_hang}
    fi
    file="$dir/actions/$(printf '%s' "${4#repos/yournook/app/actions/}" | tr '/?&' '...')"
    [ -e "$file" ] || missing
    cat "$file"
    ;;
'repos/yournook/app/pulls?state=open&head=yournook%3A'*)
    branch="${4##*%3A}"
    for pull in "$dir"/pulls/*.json; do
        if is_open "$pull" "$branch"; then
            printf '[%s]' "$(cat "$pull")"
            exit
        fi
    done
    echo '[]'
    ;;
'repos/yournook/app/issues?state=open&per_page=100&page='*)
    page="${4##*=}"
    if [ -e "$dir/issues/$page.json" ]; then cat "$dir/issues/$page.json"; else echo '[]'; fi
    ;;
'repos/yournook/app/issues/'*'/comments')
    [ "$5 $6 $7 $8" = '--method POST --input -' ]
    request=$(cat)
    if [ -e "$dir/refuses-comments" ]; then
        echo "gh: $(cat "$dir/refuses-comments") (HTTP 403)" >&2
        exit 1
    fi
    pull=${4%/comments}
    number=${pull##*/}
    [ ! -e "$dir/issues/deleted-$number" ] || needs_issue "$number"
    if [ -e "$dir/issues/issue-$number.json" ]; then
        mkdir -p "$dir/commented/$number"
        # Larger than what fits into 32 bits, as on GitHub.
        id=$(($(cat "$dir/last-comment" 2> /dev/null || echo 5000000000) + 1))
        write_whole "$dir/last-comment" "$id"
        body=${request#'{"body":'}
        write_whole "$dir/commented/$number/$id.body" "${body%\}}"
        lose_answer
        printf '{"id":%s}' "$id"
        exit
    fi
    pull="$dir/pulls/$number"
    if [ ! -e "$pull.json" ] || [ -e "$pull.state" ]; then
        echo 'gh: Not Found (HTTP 404)' >&2
        exit 1
    fi
    printf '%s\n' "$request" >> "$pull.written"
    printf '%s' "$request"
    ;;
'repos/yournook/app/issues/comments/'*)
    [ "$5 $6 $7 $8" = '--method PATCH --input -' ]
    request=$(cat)
    unless_refused refuses-comments
    if [ -e "$dir/breaks-changes" ]; then
        echo 'gh: Bad Gateway (HTTP 502)' >&2
        exit 1
    fi
    for comment in "$dir"/commented/*/"${4##*/}.body"; do
        [ -e "$comment" ] || missing
        number=${comment%/*}
        needs_issue "${number##*/}"
        if [ -e "${comment%.body}.foreign" ] && [ ! -e "$dir/changes-all" ]; then
            echo 'gh: Must have admin rights to Repository. (HTTP 403)' >&2
            exit 1
        fi
        body=${request#'{"body":'}
        write_whole "$comment" "${body%\}}"
    done
    lose_answer
    echo '{}'
    ;;
'repos/yournook/app/issues/'*'/labels')
    [ "$5 $6 $7 $8" = '--method POST --input -' ]
    request=$(cat)
    unless_refused refuses-labels
    number=${4%/labels}
    number=${number##*/}
    needs_issue "$number"
    [ ! -e "$dir/loses-labels" ] || missing
    label=$(printf '%s' "$request" | sed 's/^{"labels":\["\(.*\)"\]}$/\1/')
    mkdir -p "$dir/issue-labels/$number"
    touch "$dir/issue-labels/$number/$(label_named "$label")"
    lose_answer
    echo '[]'
    ;;
'repos/yournook/app/issues/'*'/labels?per_page=100')
    number=${4%/labels*}
    number=${number##*/}
    needs_issue "$number"
    separator=''
    printf '['
    for label in "$dir/issue-labels/$number"/*; do
        [ -e "$label" ] || continue
        printf '%s{"name":"%s"}' "$separator" "${label##*/}"
        separator=','
    done
    printf ']'
    ;;
'repos/yournook/app/issues/'*'/labels/'*)
    [ "$5 $6" = '--method DELETE' ]
    unless_refused refuses-labels
    number=${4%/labels/*}
    needs_issue "${number##*/}"
    label=$(printf '%s' "${4##*/labels/}" | sed 's/%20/ /g; s/%3A/:/g')
    label="$dir/issue-labels/${number##*/}/$(label_named "$label")"
    [ -e "$label" ] || missing
    rm -- "$label"
    lose_answer
    echo '[]'
    ;;
'repos/yournook/app/issues/'*)
    needs_issue "${4##*/}"
    cat "$dir/issues/issue-${4##*/}.json"
    hold_answer
    ;;
'repos/yournook/app/issues')
    [ "$5 $6 $7 $8" = '--method POST --input -' ]
    request=$(cat)
    if [ -e "$dir/no-issues" ]; then
        echo 'gh: Issues are disabled for this repo (HTTP 410)' >&2
        exit 1
    fi
    number=$(($(ls "$dir/opened" | grep -c 'json$' || true) + 61))
    write_whole "$dir/opened/$number.json" "$request"
    printf '{"number":%s,"html_url":"https://github.com/yournook/app/issues/%s"}' \
        "$number" "$number"
    ;;
'repos/yournook/app/pulls')
    [ "$5 $6 $7 $8" = '--method POST --input -' ]
    request=$(cat)
    if [ -e "$dir/refuses" ]; then refuse "$(cat "$dir/refuses")"; fi
    branch=$(printf '%s' "$request" | sed 's/.*"head":"\([^"]*\)","title".*/\1/')
    title=$(printf '%s' "$request" | sed 's/.*"title":\(.*\)}$/\1/')
    git --git-dir="$dir/app.git" show-ref --quiet --verify "refs/heads/$branch" ||
        refuse 'PullRequest.head is invalid'
    for pull in "$dir"/pulls/*.json; do
        if is_open "$pull" "$branch"; then
            refuse "A pull request already exists for yournook:$branch."
        fi
    done
    number=$(($(ls "$dir/pulls" | grep -c 'json$' || true) + 1))
    write_whole "$dir/pulls/$number.head" "$branch"
    write_whole "$dir/pulls/$number.request" "$request"
    answer=$(printf '{"number":%s,"html_url":"https://github.com/yournook/app/pull/%s","title":%s}' \
        "$number" "$number" "$title")
    # The last one, because the pull request is there for every other gh from now on.
    write_whole "$dir/pulls/$number.json" "$answer"
    printf '%s' "$answer"
    ;;
'repos/yournook/app/pulls/'*'/merge')
    [ "$5 $6 $7 $8" = '--method PUT --input -' ]
    request=$(cat)
    pull=${4%/merge}
    pull="$dir/pulls/${pull##*/}"
    if [ -e "$dir/refuses-merges" ]; then
        echo "gh: $(cat "$dir/refuses-merges") (HTTP 405)" >&2
        exit 1
    fi
    if [ -e "$dir/push-before-merge" ]; then
        in_app update-ref "refs/heads/$(cat "$pull.head")" "$(cat "$dir/push-before-merge")"
    fi
    head=$(in_app rev-parse "refs/heads/$(cat "$pull.head")")
    case "$request" in
    *"\"sha\":\"$head\""*) ;;
    *)
        echo 'gh: Head branch was modified. Review and try the merge again. (HTTP 409)' >&2
        exit 1
        ;;
    esac
    tree=$(in_app merge-tree --write-tree main "$head")
    set -- -p main -m 'Merged by nook'
    case "$request" in *'"merge_method":"merge"'*) set -- "$@" -p "$head" ;; esac
    commit=$(in_app -c user.name=GitHub -c user.email=github@example.com commit-tree "$tree" "$@")
    in_app update-ref refs/heads/main "$commit"
    printf '%s\n' "$request" >> "$dir/merges"
    write_whole "$pull.merged-head" "$head"
    write_whole "$pull.state" MERGED
    printf '{"sha":"%s","merged":true}' "$commit"
    ;;
'repos/yournook/app/pulls/'*)
    [ "$5 $6 $7 $8" = '--method PATCH --input -' ]
    [ "$(cat)" = '{"state":"closed"}' ]
    if [ -e "$dir/refuses-closes" ]; then
        echo "gh: $(cat "$dir/refuses-closes") (HTTP 403)" >&2
        exit 1
    fi
    pull="$dir/pulls/${4##*/}"
    write_whole "$pull.state" CLOSED
    sed 's/}$/,"state":"closed"}/' "$pull.json"
    ;;
*)
    echo 'gh: Not Found (HTTP 404)' >&2
    exit 1
    ;;
esac
"#;

/// What stands in for `ssh`, with the host and the command as arguments.
const SSH: &str = "#!/bin/sh\nexec \"${2%% *}\" '{dir}/app.git'\n";

/// What a login shell reads last, so that the fakes come first in `PATH`.
const PROFILE: &str = "PATH='{dir}/bin':$PATH\nGIT_SSH_COMMAND='{dir}/bin/ssh'\n\
                       GIT_SSH_VARIANT=simple\nexport PATH GIT_SSH_COMMAND GIT_SSH_VARIANT\n";

/// Waits while a test holds pushes, and notes that one has arrived.
const PRE_RECEIVE: &str = "#!/bin/sh\ntouch '{dir}/push-arrived'\n{wait_while_pushes_are_held}\n";

/// Notes every ref that a push changed.
const POST_RECEIVE: &str = "#!/bin/sh\ncat >> '{dir}/pushes'\n";

/// How a pull request is merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merge {
    /// With a merge commit.
    Commit,
    /// As one new commit.
    Squash,
    /// With every commit made again.
    Rebase,
}

/// An issue for [`FakeGitHub::set_labeled_issues`].
#[derive(Debug, Clone, Copy)]
pub struct LabeledIssue {
    /// Its number.
    pub number: u64,
    /// `owner/name` of its repository, which is another one if it was moved.
    pub repository: &'static str,
    /// Its title.
    pub title: &'static str,
    /// Its text.
    pub body: &'static str,
    /// What its author `mika` is to the repository.
    pub role: &'static str,
    /// Its labels.
    pub labels: &'static [&'static str],
    /// The repositories and the numbers of the issues that block it.
    pub blocked_by: &'static [(&'static str, u64)],
    /// Whether it is open.
    pub is_open: bool,
    /// Why it was closed, in the words of GitHub, if it is not open.
    pub closed_as: &'static str,
    /// The same as the event of the closing has it, which can differ if somebody changed it
    /// afterwards. `None` is that GitHub does not say it.
    pub event_as: Option<&'static str>,
    /// Who closed it, if it is not open: `User` or `Bot`, and the login. `None` is somebody
    /// whose account was deleted.
    pub closed_by: Option<(&'static str, &'static str)>,
    /// Whether the list has it, if it is open.
    pub is_listed: bool,
    /// The second of its last change.
    pub changed: u8,
}

impl LabeledIssue {
    /// The open issue `number` of `yournook/app` with the label `nook`.
    #[must_use]
    pub const fn new(number: u64) -> Self {
        Self {
            number,
            repository: "yournook/app",
            title: "Fix it",
            body: "",
            role: "MEMBER",
            labels: &["nook"],
            blocked_by: &[],
            is_open: true,
            closed_as: "COMPLETED",
            event_as: Some("COMPLETED"),
            closed_by: Some(("User", "noor")),
            is_listed: true,
            changed: 0,
        }
    }

    fn json(&self) -> Value {
        let whole =
            |nodes: Vec<Value>| json!({ "pageInfo": { "hasNextPage": false }, "nodes": nodes });
        let labels = self.labels.iter().map(|name| json!({ "name": name }));
        let blockers = self.blocked_by.iter().map(|(repository, number)| {
            json!({ "number": number, "repository": { "nameWithOwner": repository } })
        });
        let closed = json!({ "stateReason": self.event_as, "actor": self.closed_by.map(actor) });
        let closed = if self.is_open { vec![] } else { vec![closed] };
        json!({
            "timelineItems": { "nodes": closed },
            "number": self.number,
            "url": format!("https://github.com/{}/issues/{}", self.repository, self.number),
            "title": self.title,
            "state": if self.is_open { "OPEN" } else { "CLOSED" },
            "stateReason": if self.is_open { None } else { Some(self.closed_as) },
            "authorAssociation": self.role,
            "updatedAt": format!("2026-01-01T00:00:{:02}Z", self.changed),
            "author": { "login": "mika" },
            "repository": { "nameWithOwner": self.repository },
            "labels": whole(labels.collect()),
            "blockedBy": whole(blockers.collect()),
            "body": self.body,
        })
    }
}

/// A comment on a pull request for [`FakeGitHub::say`].
#[derive(Debug, Clone, Copy)]
pub struct SaidLater<'a> {
    /// Its ID, which it keeps when it is changed.
    pub id: &'a str,
    /// Who wrote it: `User` or `Bot`, and the login. `None` is somebody whose account was deleted.
    pub by: Option<(&'a str, &'a str)>,
    /// What they are to the repository.
    pub role: &'a str,
    /// Its text.
    pub body: &'a str,
    /// Who changed it last, if somebody did. GitHub does not say who if that is empty.
    pub edited_by: Option<&'a str>,
}

impl<'a> SaidLater<'a> {
    /// The first comment, which the member `noor` wrote and nobody changed.
    #[must_use]
    pub const fn new(body: &'a str) -> Self {
        Self {
            id: "IC_1",
            by: Some(("User", "noor")),
            role: "MEMBER",
            body,
            edited_by: None,
        }
    }

    fn json(&self, number: u64) -> Value {
        let page = format!("https://github.com/yournook/app/pull/{number}");
        let editor = self.edited_by.filter(|login| !login.is_empty());
        json!({
            "__typename": "IssueComment",
            "id": self.id,
            "url": format!("{page}#issuecomment-{}", self.id),
            "body": self.body,
            "authorAssociation": self.role,
            "author": self.by.map(actor),
            "lastEditedAt": self.edited_by.map(|_| "2026-01-01T00:00:00Z"),
            "editor": editor.map(|login| json!({ "login": login })),
        })
    }
}

/// A job of GitHub Actions for [`FakeGitHub::set_run`]. It starts at the minute `attempt` and
/// runs for 90 seconds.
#[derive(Debug, Clone, Copy)]
pub struct FakeJob {
    /// Its number.
    pub id: u64,
    /// The attempt of the run that it belongs to, from 1.
    pub attempt: u8,
    /// Its name.
    pub name: &'static str,
    /// How it ended, in the words of GitHub.
    pub conclusion: &'static str,
    /// How each of its steps ended. They are called `step 1` and so on.
    pub steps: &'static [&'static str],
}

impl FakeJob {
    /// One whose machine was stopped during its second step.
    #[must_use]
    pub const fn cut_off(id: u64, attempt: u8, name: &'static str) -> Self {
        Self {
            id,
            attempt,
            name,
            conclusion: "failure",
            steps: &["success", "cancelled"],
        }
    }

    /// One whose second step failed.
    #[must_use]
    pub const fn failed(id: u64, attempt: u8, name: &'static str) -> Self {
        Self {
            steps: &["success", "failure"],
            ..Self::cut_off(id, attempt, name)
        }
    }

    /// One that never got a machine.
    #[must_use]
    pub const fn without_machine(id: u64, attempt: u8, name: &'static str) -> Self {
        Self {
            conclusion: "cancelled",
            steps: &[],
            ..Self::cut_off(id, attempt, name)
        }
    }

    fn json(&self, run: u64) -> Value {
        let steps = (1..).zip(self.steps).map(|(number, conclusion)| {
            json!({ "name": format!("step {number}"), "conclusion": conclusion })
        });
        json!({
            "id": self.id,
            "run_id": run,
            "run_attempt": self.attempt,
            "name": self.name,
            "conclusion": self.conclusion,
            "started_at": format!("2026-01-01T00:{:02}:00Z", self.attempt),
            "completed_at": format!("2026-01-01T00:{:02}:30Z", self.attempt + 1),
            "steps": steps.collect::<Vec<Value>>(),
        })
    }
}

/// A repository `yournook/app` on a GitHub that is a directory, with a `gh` and an
/// `ssh` that reach it. Nothing leaves the machine.
///
/// A daemon finds both if its `SHELL` is `/bin/sh` and its `HOME` is the one given to
/// [`FakeGitHub::new`].
#[derive(Debug)]
pub struct FakeGitHub {
    dir: PathBuf,
}

impl FakeGitHub {
    /// The URL of the repository, for a remote.
    pub const URL: &str = "git@github.com:yournook/app.git";

    /// Creates the repository, which is empty, and the programs in `home`, and
    /// writes its `.profile`.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    #[must_use]
    pub fn new(home: &Path) -> Self {
        let dir = home.join("github");
        for part in ["bin", "pulls", "issues", "opened", "logs", "actions"] {
            fs::create_dir_all(dir.join(part)).expect("the directory should be created");
        }
        let empty = once("init-bare", |new| {
            git(new, &["init", "-q", "--bare", "-b", "main"]);
            without_maintenance(new);
        });
        copy(&empty, &dir.join("app.git"));
        let path = dir.to_str().expect("the path should be UTF-8");
        let profile = PROFILE.replace("{dir}", path);
        fs::write(home.join(".profile"), profile).expect("the profile should be written");
        let github = Self::at(home);
        github.allow_merges([true; 3], "MERGE");
        github
    }

    /// The one that is in `home` already, which is a [copy](crate::TempHome::copy_of). Its
    /// programs are written anew, because each belongs to the test that wrote it, and does not
    /// wait for anything once that is gone.
    ///
    /// # Panics
    ///
    /// Panics if the programs cannot be written.
    #[must_use]
    pub fn at(home: &Path) -> Self {
        let dir = home.join("github");
        let hooks = dir.join("app.git/hooks");
        fs::create_dir_all(&hooks).expect("the directory should be created");
        let path = dir.to_str().expect("the path should be UTF-8");
        for (file, text) in [
            (dir.join("bin/gh"), GH),
            (dir.join("bin/ssh"), SSH),
            (hooks.join("pre-receive"), PRE_RECEIVE),
            (hooks.join("post-receive"), POST_RECEIVE),
        ] {
            let hangs = wait_while_exists("\"$dir/hangs\"");
            let jobs_hang = wait_while_exists("\"$dir/hangs-jobs\"");
            let holds = wait_while_exists("'{dir}/holds-pushes'");
            let is_held = wait_while_exists("\"$held\"");
            let text = text
                .replace("{wait_while_it_hangs}", &hangs)
                .replace("{wait_while_it_is_held}", &is_held)
                .replace("{wait_while_jobs_hang}", &jobs_hang)
                .replace("{wait_while_pushes_are_held}", &holds)
                .replace("{dir}", path);
            write_executable(&file, &text);
        }
        Self { dir }
    }

    /// Makes this the `origin` of `repo`, which is on `main`, as if `main` had been pushed
    /// before. It is no push that [`pushes`](Self::pushes) has.
    ///
    /// It writes what `git remote add` and `git push` write, and starts no process.
    ///
    /// # Panics
    ///
    /// Panics if a file cannot be written.
    pub fn be_origin_of(&self, repo: &TestRepo) {
        let local = repo.path().join(".git");
        let config = local.join("config");
        let mut text = fs::read_to_string(&config).expect("the config should be read");
        text += "[remote \"origin\"]\n\turl = ";
        text += Self::URL;
        text += "\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n";
        fs::write(config, text).expect("the config should be written");
        let remote = self.repository();
        copy(&local.join("objects"), &remote.join("objects"));
        let main = repo.head() + "\n";
        let tracking = local.join("refs/remotes/origin");
        fs::create_dir_all(&tracking).expect("the directory should be created");
        for file in [remote.join("refs/heads/main"), tracking.join("main")] {
            fs::write(file, &main).expect("the ref should be written");
        }
    }

    /// The directory of the repository.
    #[must_use]
    pub fn repository(&self) -> PathBuf {
        self.dir.join("app.git")
    }

    /// The commit of `branch`, if the repository has it.
    #[must_use]
    pub fn branch(&self, branch: &str) -> Option<String> {
        let name = format!("refs/heads/{branch}");
        let args = ["for-each-ref", "--format=%(objectname)", &name];
        let found = git(&self.repository(), &args);
        (!found.is_empty()).then_some(found)
    }

    /// The refs that pushes changed, each as the old commit, the new one, and the name.
    #[must_use]
    pub fn pushes(&self) -> Vec<String> {
        self.lines("pushes")
    }

    /// The arguments of every `gh` so far.
    #[must_use]
    pub fn requests(&self) -> Vec<String> {
        self.lines("requests")
    }

    /// The JSON that each pull request was opened with, in order.
    ///
    /// # Panics
    ///
    /// Panics if a request cannot be read.
    #[must_use]
    pub fn pull_requests(&self) -> Vec<String> {
        let mut all = Vec::new();
        loop {
            let file = self.dir.join(format!("pulls/{}.request", all.len() + 1));
            if !file.exists() {
                return all;
            }
            all.push(fs::read_to_string(file).expect("the request should be read"));
        }
    }

    /// The JSON that each issue was opened with, in order. The first one is #61.
    ///
    /// # Panics
    ///
    /// Panics if a request cannot be read.
    #[must_use]
    pub fn opened_issues(&self) -> Vec<Value> {
        let mut all = Vec::new();
        loop {
            let file = self.dir.join(format!("opened/{}.json", all.len() + 61));
            if !file.exists() {
                return all;
            }
            let text = fs::read_to_string(file).expect("the request should be read");
            all.push(serde_json::from_str(&text).expect("the request should be JSON"));
        }
    }

    /// Makes GitHub refuse every new issue as it does where issues are turned off, until
    /// it is called with `false`.
    pub fn refuse_issues(&self, refuses: bool) {
        self.set("no-issues", refuses.then_some(""));
    }

    /// Replaces the open issues, each as its number, title, text, and labels, from the
    /// newest on. As on GitHub, there are 100 on a page. #9999 is a pull request.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    pub fn set_issues(&self, issues: &[(u64, &str, &str, &[&str])]) {
        let entry = |&(number, title, body, labels): &(u64, &str, &str, &[&str])| {
            let labels: Vec<Value> = labels.iter().map(|name| json!({ "name": name })).collect();
            json!({
                "number": number,
                "html_url": format!("https://github.com/yournook/app/issues/{number}"),
                "title": title,
                "body": if body.is_empty() { Value::Null } else { body.into() },
                "labels": labels,
                "state": "open",
            })
        };
        // GitHub lists a pull request as an issue too.
        let pull_request = json!({
            "number": 9999,
            "html_url": "https://github.com/yournook/app/pull/9999",
            "title": "A pull request is no issue",
            "body": null,
            "labels": [],
            "state": "open",
            "pull_request": {},
        });
        let entries: Vec<Value> = [pull_request]
            .into_iter()
            .chain(issues.iter().map(entry))
            .collect();
        let pages = self.dir.join("issues");
        fs::remove_dir_all(&pages).expect("the old pages should be removed");
        fs::create_dir(&pages).expect("the directory should be created");
        for (page, entries) in (1..).zip(entries.chunks(100)) {
            let file = pages.join(format!("{page}.json"));
            let text = Value::from(entries).to_string();
            self.write_whole(&file, &text);
        }
        for entry in &entries {
            let file = pages.join(format!("issue-{}.json", entry["number"]));
            self.write_whole(&file, &entry.to_string());
        }
    }

    /// Replaces the issues that GitHub lists by their labels, in this order, and shows by
    /// their numbers. As on GitHub, there are 100 on a page. A repository other than
    /// `yournook/app` lists none.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    pub fn set_labeled_issues(&self, issues: &[LabeledIssue]) {
        let dir = self.dir.join("labeled");
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("the old issues should be removed");
        }
        fs::create_dir(&dir).expect("the directory should be created");
        for issue in issues {
            let file = dir.join(format!("{}.json", issue.number));
            self.write_whole(&file, &issue.json().to_string());
        }
        let labels: BTreeSet<&str> = { issues.iter() }
            .flat_map(|issue| issue.labels)
            .copied()
            .collect();
        for label in labels {
            let listed: Vec<Value> = { issues.iter() }
                .filter(|issue| issue.is_open && issue.is_listed && issue.labels.contains(&label))
                .map(LabeledIssue::json)
                .collect();
            let pages = dir.join(label);
            fs::create_dir(&pages).expect("the directory should be created");
            let count = listed.len().div_ceil(100);
            for (page, nodes) in (1..).zip(listed.chunks(100)) {
                let next = (page < count).then(|| (page + 1).to_string());
                let info = json!({ "hasNextPage": next.is_some(), "endCursor": next });
                let text = json!({ "pageInfo": info, "nodes": nodes }).to_string();
                self.write_whole(&pages.join(format!("{page}.json")), &text);
            }
        }
    }

    /// Lets GitHub not read a part of this page of the issues with a label, until it is
    /// `None`. It still sends the rest, and answers everything else in the request.
    pub fn break_issue_page(&self, page: Option<u64>) {
        self.set("broken-page", page.map(|page| page.to_string()).as_deref());
    }

    /// Lets GitHub not read the labeled issue `number` for those who ask for it by its
    /// number, until it is `None`. It does not say that there is no such issue.
    pub fn break_issue(&self, number: Option<u64>) {
        self.set(
            "broken-issue",
            number.map(|number| number.to_string()).as_deref(),
        );
    }

    /// The numbers of the issues that were asked for one by one, with their texts.
    ///
    /// # Panics
    ///
    /// Panics if one is not a number.
    #[must_use]
    pub fn named_issues(&self) -> Vec<u64> {
        let number = |line: String| line.parse().expect("it should be a number");
        self.lines("named").into_iter().map(number).collect()
    }

    /// Closes issue `number`, for those who ask for it by its number.
    pub fn close_issue(&self, number: u64) {
        self.change_issue(number, &[("state", json!("closed"))]);
    }

    /// Deletes issue `number`, for those who ask for it by its number. GitHub remembers that
    /// there was one, except for GraphQL.
    ///
    /// # Panics
    ///
    /// Panics if there is no such issue.
    pub fn delete_issue(&self, number: u64) {
        self.set(&format!("issues/deleted-{number}"), Some(""));
        let file = self.dir.join(format!("issues/issue-{number}.json"));
        fs::remove_file(file).expect("the issue should be there");
    }

    /// Calls the repository `name` from now on, as `owner/name`. GitHub still finds it by its
    /// old name, but `gh` cannot send anything there.
    pub fn rename(&self, name: &str) {
        self.set("renamed", Some(name));
    }

    /// Logs `gh` in as somebody who did not write the comments on issues that there are, and
    /// who must not change those of others, unless [`Self::allow_foreign_changes`] says so.
    ///
    /// # Panics
    ///
    /// Panics if the comments cannot be read.
    pub fn switch_login(&self) {
        let issues = fs::read_dir(self.dir.join("commented"))
            .into_iter()
            .flatten();
        for issue in issues {
            let issue = issue.expect("the directory should be read").path();
            for comment in fs::read_dir(issue).expect("the directory should be read") {
                let comment = comment.expect("the directory should be read").path();
                self.write_whole(&comment.with_extension("foreign"), "");
            }
        }
    }

    /// Lets the login change the comments of others on issues, as one who may write to the
    /// repository can.
    pub fn allow_foreign_changes(&self) {
        self.set("changes-all", Some(""));
    }

    /// Lets every change of a comment on an issue fail as if GitHub had a fault, until it is
    /// called with `false`. New comments still work.
    pub fn break_comment_changes(&self, breaks: bool) {
        self.set("breaks-changes", breaks.then_some(""));
    }

    /// Lets the repository have a label with this `name`. An issue gets it for each name that
    /// differs only in its case.
    pub fn have_label(&self, name: &str) {
        self.set("repository-label", Some(name));
    }

    /// The comments on issue `number` by their IDs, those of the login and of others.
    ///
    /// # Panics
    ///
    /// Panics if a comment cannot be read.
    #[must_use]
    pub fn issue_comments(&self, number: u64) -> BTreeMap<u64, String> {
        let dir = self.dir.join(format!("commented/{number}"));
        let files = fs::read_dir(dir).into_iter().flatten();
        let paths = files.map(|file| file.expect("the directory should be read").path());
        paths
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "body")
            })
            .map(|path| {
                let id = path.file_stem().and_then(|id| id.to_str()?.parse().ok());
                let text = fs::read_to_string(&path).expect("the comment should be read");
                let body = serde_json::from_str(&text).expect("the comment should be a text");
                (id.expect("the name should be a number"), body)
            })
            .collect()
    }

    /// Lets somebody else write the comment `id` on issue `number`.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    pub fn add_foreign_comment(&self, number: u64, id: u64, body: &str) {
        let dir = self.dir.join(format!("commented/{number}"));
        fs::create_dir_all(&dir).expect("the directory should be created");
        self.write_whole(&dir.join(format!("{id}.foreign")), "");
        self.write_whole(&dir.join(format!("{id}.body")), &json!(body).to_string());
    }

    /// Lets somebody delete the comment `id` on issue `number`.
    ///
    /// # Panics
    ///
    /// Panics if there is no such comment.
    pub fn delete_comment(&self, number: u64, id: u64) {
        let file = self.dir.join(format!("commented/{number}/{id}.body"));
        fs::remove_file(file).expect("the comment should be there");
    }

    /// The labels that `gh` set on issue `number` and did not remove, sorted.
    ///
    /// # Panics
    ///
    /// Panics if one cannot be read.
    #[must_use]
    pub fn issue_labels(&self, number: u64) -> Vec<String> {
        let dir = self.dir.join(format!("issue-labels/{number}"));
        let files = fs::read_dir(dir).into_iter().flatten();
        let name = files.map(|file| file.expect("the directory should be read").file_name());
        let mut labels: Vec<_> = name
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        labels.sort();
        labels
    }

    /// Refuses to set or remove a label through `gh` and says `why`, until it is `None`.
    pub fn refuse_labels(&self, why: Option<&str>) {
        self.set("refuses-labels", why);
    }

    /// Answers every new label as if the issue were not there, until it is called with `false`.
    pub fn lose_labels(&self, loses: bool) {
        self.set("loses-labels", loses.then_some(""));
    }

    /// Lets the answer to every comment on an issue that is new or changed, to every label
    /// that is set or removed, and to every run of failed jobs get lost after GitHub has done
    /// it, until it is called with `false`.
    pub fn lose_answers(&self, loses: bool) {
        self.set("loses-answers", loses.then_some(""));
    }

    /// Moves issue `number` to another repository, where it has the page `url` and the
    /// number `now`. `gh` follows GitHub there and shows that one.
    pub fn move_issue(&self, number: u64, url: &str, now: u64) {
        self.change_issue(number, &[("html_url", json!(url)), ("number", json!(now))]);
    }

    fn change_issue(&self, number: u64, changes: &[(&str, Value)]) {
        let file = self.dir.join(format!("issues/issue-{number}.json"));
        let text = fs::read_to_string(&file).expect("the issue should be there");
        let mut issue: Value = serde_json::from_str(&text).expect("the issue should be JSON");
        for (field, value) in changes {
            issue[*field] = value.clone();
        }
        self.write_whole(&file, &issue.to_string());
    }

    /// Opens a pull request for `branch`, which GitHub has, and returns its number.
    ///
    /// # Panics
    ///
    /// Panics if it is refused.
    #[must_use]
    pub fn open(&self, branch: &str) -> u64 {
        let request =
            json!({ "base": "main", "body": "", "draft": false, "head": branch, "title": "t" });
        let request_file = self.dir.join("request");
        fs::write(&request_file, request.to_string()).expect("the request should be written");
        let mut gh = Command::new(self.dir.join("bin/gh"));
        gh.args([
            "api",
            "--hostname",
            "github.com",
            "repos/yournook/app/pulls",
        ])
        .args(["--method", "POST", "--input", "-"])
        .stdin(File::open(&request_file).expect("the request should be there"));
        let output = output(&mut gh).expect("gh should run");
        let answer: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("refused: {}", String::from_utf8_lossy(&output.stderr)));
        answer["number"].as_u64().expect("it has a number")
    }

    /// Replaces the checks of the last commit of pull request `number`, each as its name
    /// and its conclusion, or `None` while it runs. The job of the check at `index` has the
    /// number `100 * number + index`.
    ///
    /// # Panics
    ///
    /// Panics if the pull request does not exist.
    pub fn set_checks(&self, number: u64, checks: &[(&str, Option<&str>)]) {
        let checks: Vec<_> = { (100 * number..).zip(checks) }
            .map(|(job, &(name, conclusion))| (job, name, conclusion))
            .collect();
        self.set_checks_of_jobs(number, &checks);
    }

    /// Like [`Self::set_checks`], but each check has the number of its job first. One with the
    /// number 0 is of another app than GitHub Actions.
    ///
    /// # Panics
    ///
    /// Panics if the pull request does not exist.
    pub fn set_checks_of_jobs(&self, number: u64, checks: &[(u64, &str, Option<&str>)]) {
        let check = |(job, name, conclusion): &(u64, &str, Option<&str>)| {
            let app = if *job == 0 { "other" } else { "github-actions" };
            let run = json!({ "event": "push", "workflow": { "name": "CI" } });
            let run = (*job != 0).then_some(run);
            json!({
                "__typename": "CheckRun",
                "name": name,
                "status": if conclusion.is_some() { "COMPLETED" } else { "IN_PROGRESS" },
                "conclusion": conclusion,
                "databaseId": job,
                "detailsUrl": format!("https://github.com/yournook/app/actions/runs/1/job/{job}"),
                "checkSuite": { "app": { "slug": app }, "workflowRun": run },
            })
        };
        let nodes: Vec<Value> = checks.iter().map(check).collect();
        let rollup = json!({ "state": "PENDING", "contexts": list(&nodes) });
        let head = self.branch(&self.head(number));
        let head = head.expect("the branch of the pull request should exist");
        self.set_part(number, &format!("checks-{head}"), &rollup);
    }

    /// Lets GitHub say that the pull request `number` is to be merged into the branch `base`,
    /// which goes into the answer as it is, so without quotes and backslashes. What it merges
    /// into is still `main`.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn set_base(&self, number: u64, base: &str) {
        self.write_whole(&self.part(number, "base"), base);
    }

    /// Lets the last commit of the pull request `number` have these commit statuses, each with
    /// its context, its state, and the address of its page, and no other check.
    ///
    /// # Panics
    ///
    /// Panics if the pull request does not exist.
    pub fn set_statuses(&self, number: u64, statuses: &[(&str, &str, &str)]) {
        let status = |(context, state, url): &(&str, &str, &str)| {
            json!({
                "__typename": "StatusContext", "context": context, "state": state,
                "targetUrl": url,
            })
        };
        let nodes: Vec<Value> = statuses.iter().map(status).collect();
        let rollup = json!({ "state": "PENDING", "contexts": list(&nodes) });
        let head = self.branch(&self.head(number));
        let head = head.expect("the branch of the pull request should exist");
        self.set_part(number, &format!("checks-{head}"), &rollup);
    }

    /// Lets the run `run` on GitHub Actions have these `jobs`, those of every attempt. As on
    /// GitHub, there are 100 on a page. It has ended if `is_over`.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    pub fn set_run(&self, run: u64, is_over: bool, jobs: &[FakeJob]) {
        let status = if is_over { "completed" } else { "in_progress" };
        let actions = self.dir.join("actions");
        let run_file = actions.join(format!("runs.{run}"));
        self.write_whole(&run_file, &json!({ "status": status }).to_string());
        let jobs: Vec<Value> = jobs.iter().map(|job| job.json(run)).collect();
        for job in &jobs {
            self.write_whole(
                &actions.join(format!("jobs.{}", job["id"])),
                &job.to_string(),
            );
        }
        for (page, on_page) in (1..).zip(jobs.chunks(100)) {
            let name = format!("runs.{run}.jobs.filter=all.per_page=100.page={page}");
            let listed = json!({ "total_count": jobs.len(), "jobs": on_page });
            self.write_whole(&actions.join(name), &listed.to_string());
        }
    }

    /// Lets the answer about the job `id` be one that nobody can read.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn garble_job(&self, id: u64) {
        let file = self.dir.join("actions").join(format!("jobs.{id}"));
        self.write_whole(&file, "<html>");
    }

    /// Lets every question about the jobs and the runs wait, until it is called with `false`.
    pub fn hang_jobs(&self, hang: bool) {
        self.set("hangs-jobs", hang.then_some(""));
    }

    /// Whether a question about a job or a run has waited.
    #[must_use]
    pub fn a_job_hangs(&self) -> bool {
        self.dir.join("hanging-jobs").exists()
    }

    /// Refuses to run the jobs of `run` again and says `why`, until it is `None`.
    pub fn refuse_rerun(&self, run: u64, why: Option<&str>) {
        self.set(&format!("refuses-rerun-{run}"), why);
    }

    /// The runs whose failed jobs GitHub was made to run again, in order.
    #[must_use]
    pub fn reruns(&self) -> Vec<String> {
        self.lines("reruns")
    }

    /// Makes pull request `number` a draft, or one that is ready for review.
    pub fn set_draft(&self, number: u64, is_draft: bool) {
        self.set_part(number, "draft", &json!(is_draft));
    }

    /// Gives the job `job` the log `text`.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be written.
    pub fn set_job_log(&self, job: u64, text: &str) {
        self.write_whole(&self.dir.join(format!("logs/{job}")), text);
    }

    /// Whether `gh` is from now on one that prints the log of a job as it is and has no
    /// option for that. Otherwise it is as 2.107.0, which refuses to print escape sequences
    /// without the option.
    pub fn use_old_gh(&self, is_old: bool) {
        self.set("old-gh", is_old.then_some(""));
    }

    /// Replaces the opinions about pull request `number`, each as the ID of the review,
    /// the person, and `APPROVED` or `CHANGES_REQUESTED`.
    pub fn set_reviews(&self, number: u64, reviews: &[(&str, &str, &str)]) {
        let opinion = |(id, author, state): &(&str, &str, &str)| json!({ "id": id, "state": state, "author": { "login": author } });
        let nodes: Vec<Value> = reviews.iter().map(opinion).collect();
        self.set_part(number, "opinions", &list(&nodes));
    }

    /// Replaces the comments on lines of pull request `number`, each as its author, file,
    /// line, text, and whether it is resolved.
    pub fn set_line_comments(&self, number: u64, comments: &[(&str, &str, u64, &str, bool)]) {
        let thread = |(author, path, line, body, is_resolved): &(&str, &str, u64, &str, bool)| {
            let said = said(author, "MEMBER", body);
            json!({
                "isResolved": is_resolved,
                "path": path,
                "line": line,
                "comments": list(&[said]),
            })
        };
        let nodes: Vec<Value> = comments.iter().map(thread).collect();
        self.set_part(number, "threads", &list(&nodes));
    }

    /// Replaces the comments in the conversation of pull request `number`, each as its
    /// author, what they are to the repository, such as `OWNER` or `NONE`, and its text.
    pub fn set_comments(&self, number: u64, comments: &[(&str, &str, &str)]) {
        let comments = comments.iter();
        let nodes: Vec<Value> = comments
            .map(|(author, association, body)| said(author, association, body))
            .collect();
        self.set_part(number, "comments", &list(&nodes));
    }

    /// Whether GitHub has not decided from now on if a pull request has a conflict.
    pub fn leave_conflicts_undecided(&self, undecided: bool) {
        self.set("undecided", undecided.then_some(""));
    }

    /// Merges pull request `number` into `main`, as one of the buttons of GitHub does.
    ///
    /// # Panics
    ///
    /// Panics if there is a conflict.
    pub fn merge(&self, number: u64, how: Merge) {
        let repo = self.repository();
        let branch = self.head(number);
        let head = self.branch(&branch).expect("the branch should exist");
        let tree = git(&repo, &["merge-tree", "--write-tree", "main", &head]);
        let mut commit = vec![
            "-c",
            "user.name=GitHub",
            "-c",
            "user.email=github@example.com",
            "commit-tree",
            &tree,
            "-p",
            "main",
            "-m",
        ];
        match how {
            Merge::Commit => commit.extend(["Merge pull request", "-p", &head]),
            Merge::Squash => commit.push("Squashed"),
            Merge::Rebase => commit.push("Rebased"),
        }
        let merged = git(&repo, &commit);
        git(&repo, &["update-ref", "refs/heads/main", &merged]);
        self.write_whole(&self.part(number, "merged-head"), &head);
        self.write_whole(&self.part(number, "state"), "MERGED");
    }

    /// Lets `noor`, who has rights, close pull request `number` without a merge.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    pub fn close(&self, number: u64) {
        self.close_as(number, Some(("User", "noor")));
    }

    /// Lets somebody close pull request `number` without a merge: `User` or `Bot`, and the login.
    /// `None` is somebody whose account was deleted.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    pub fn close_as(&self, number: u64, by: Option<(&str, &str)>) {
        let closed = json!({ "__typename": "ClosedEvent", "actor": by.map(actor) });
        self.change_said(number, |said| {
            let nodes = said["timelineItems"]["nodes"].as_array_mut();
            nodes.expect("it is a list").push(closed);
        });
        self.write_whole(&self.part(number, "state"), "CLOSED");
    }

    /// Lets somebody write `comment` on pull request `number`, or change the one with the same ID.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    pub fn say(&self, number: u64, comment: &SaidLater<'_>) {
        let new = comment.json(number);
        self.change_said(number, |said| {
            let nodes = said["timelineItems"]["nodes"].as_array_mut();
            let nodes = nodes.expect("it is a list");
            match nodes.iter_mut().find(|node| node["id"] == new["id"]) {
                Some(known) => *known = new,
                None => nodes.push(new),
            }
        });
    }

    /// Deletes the comment `id` on pull request `number`.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    pub fn unsay(&self, number: u64, id: &str) {
        self.change_said(number, |said| {
            let nodes = said["timelineItems"]["nodes"].as_array_mut();
            let nodes = nodes.expect("it is a list");
            nodes.retain(|node| node["id"] != id);
        });
    }

    /// Says what `mika`, who opened pull request `number`, is to the repository. Otherwise they are
    /// a `MEMBER`.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    pub fn set_opener(&self, number: u64, association: &str) {
        self.change_said(number, |said| {
            said["authorAssociation"] = json!(association);
        });
    }

    /// Lets the answer about pull request `number` have only what was said after so many comments
    /// that who closed it is not in it.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    pub fn say_much(&self, number: u64) {
        self.change_said(number, |said| {
            let items = &mut said["timelineItems"];
            items["pageInfo"]["hasPreviousPage"] = json!(true);
            let nodes = items["nodes"].as_array_mut().expect("it is a list");
            nodes.retain(|node| node["__typename"] != "ClosedEvent");
        });
    }

    fn change_said(&self, number: u64, change: impl FnOnce(&mut Value)) {
        let known = fs::read_to_string(self.part(number, "said")).ok();
        let known = known.map(|text| serde_json::from_str(&text).expect("it should be JSON"));
        let mut said = known.unwrap_or_else(|| {
            json!({
                "authorAssociation": "MEMBER",
                "author": { "login": "mika" },
                "timelineItems": list(&[]),
            })
        });
        change(&mut said);
        self.set_part(number, "said", &said);
    }

    /// Lets GitHub not read a comment on the closed pull request `number`, until it is `None`. What
    /// it sends of them still looks whole.
    pub fn break_said(&self, number: Option<u64>) {
        let number = number.map(|number| number.to_string());
        self.set("broken-said", number.as_deref());
    }

    /// Opens pull request `number` again, which was closed.
    ///
    /// # Panics
    ///
    /// Panics if it is not closed.
    pub fn reopen(&self, number: u64) {
        fs::remove_file(self.part(number, "state")).expect("the pull request should be closed");
    }

    /// Replaces the labels of pull request `number`, each as its name and the login of who set
    /// it. GitHub does not say who set one if that is `None`.
    pub fn set_pull_request_labels(&self, number: u64, labels: &[(&str, Option<&str>)]) {
        let names: Vec<Value> = { labels.iter() }
            .map(|(name, _)| json!({ "name": name }))
            .collect();
        let set: Vec<Value> = { labels.iter() }
            .map(|(name, by)| {
                json!({ "label": { "name": name }, "actor": by.map(|by| actor(("User", by))) })
            })
            .collect();
        self.set_part(number, "labels", &json!({ "nodes": names }));
        self.set_part(number, "labeled", &json!({ "nodes": set }));
    }

    /// Lets GitHub not read the labels of closed pull requests and the issues of their tasks,
    /// until it is called with `false`. It still answers everything else in the request.
    pub fn break_closed(&self, breaks: bool) {
        self.set("broken-closed", breaks.then_some(""));
    }

    /// Lets GitHub not read something inside of pull request `number`, until it is `None`. What it
    /// sends of the pull request still looks whole.
    pub fn break_pull_request(&self, number: Option<u64>) {
        let number = number.map(|number| number.to_string());
        self.set("broken-pull", number.as_deref());
    }

    /// Does the same as [`Self::break_pull_request`] for the issue `number` of a task whose pull
    /// request was closed.
    pub fn break_issue_of_task(&self, number: Option<u64>) {
        let number = number.map(|number| number.to_string());
        self.set("broken-task", number.as_deref());
    }

    /// Lets GitHub refuse to show the issues of the tasks with a closed pull request, as for a
    /// login that must not read issues.
    pub fn forbid_issues(&self) {
        self.set("forbidden-issues", Some(""));
    }

    /// Sets whether the repository allows a merge commit, a squash, and a rebase, and which
    /// of them is the default: `MERGE`, `SQUASH`, or `REBASE`.
    pub fn allow_merges(&self, [merge, squash, rebase]: [bool; 3], default: &str) {
        let methods = json!({
            "mergeCommitAllowed": merge,
            "squashMergeAllowed": squash,
            "rebaseMergeAllowed": rebase,
            "viewerDefaultMergeMethod": default,
        });
        self.set("merge-methods", Some(&methods.to_string()));
    }

    /// The JSON of every merge that `gh` was asked for and GitHub did.
    ///
    /// # Panics
    ///
    /// Panics if a request is not JSON.
    #[must_use]
    pub fn merges(&self) -> Vec<Value> {
        let parse = |line: String| serde_json::from_str(&line).expect("it should be JSON");
        self.lines("merges").into_iter().map(parse).collect()
    }

    /// Refuses to merge a pull request through `gh` and says `why`, until it is `None`.
    pub fn refuse_merges(&self, why: Option<&str>) {
        self.set("refuses-merges", why);
    }

    /// Refuses to close a pull request through `gh` and says `why`, until it is `None`.
    pub fn refuse_closes(&self, why: Option<&str>) {
        self.set("refuses-closes", why);
    }

    /// Refuses to write or change a comment through `gh` and says `why`, until it is `None`.
    pub fn refuse_comments(&self, why: Option<&str>) {
        self.set("refuses-comments", why);
    }

    /// The comments that `gh` wrote on pull request `number` while it was open.
    ///
    /// # Panics
    ///
    /// Panics if a request is not JSON with a text.
    #[must_use]
    pub fn comments(&self, number: u64) -> Vec<String> {
        let body = |line: String| {
            let request: Value = serde_json::from_str(&line).expect("it should be JSON");
            let body = request["body"].as_str().expect("it should have a text");
            body.to_owned()
        };
        let lines = self.lines(&format!("pulls/{number}.written"));
        lines.into_iter().map(body).collect()
    }

    /// Lets another commit reach `branch` just before GitHub looks at a merge, and returns
    /// that commit.
    #[must_use]
    pub fn push_before_merge(&self, branch: &str) -> String {
        let repo = self.repository();
        let tree = format!("{branch}^{{tree}}");
        let author = ["-c", "user.name=Mika", "-c", "user.email=mika@example.com"];
        let commit = ["commit-tree", &tree, "-p", branch, "-m", "Unseen"];
        let commit = git(&repo, &[&author[..], &commit[..]].concat());
        self.set("push-before-merge", Some(&commit));
        commit
    }

    /// Lets every question about pull requests and labeled issues fail with `why`, until it
    /// is `None`.
    pub fn fail(&self, why: Option<&str>) {
        self.set("fails", why);
    }

    /// Lets every question about pull requests wait, until it is called with `false`.
    pub fn hang(&self, hang: bool) {
        self.set("hangs", hang.then_some(""));
    }

    /// Lets the next question about pull requests, for the log of a job, or for one issue be
    /// answered with what is true when it is asked, but only once [`hand_out`](Self::hand_out) is called with
    /// `name`. The answer waits as soon as [`held`](Self::held) is there. Questions that come
    /// later are answered meanwhile.
    pub fn hold_next_answer(&self, name: &str) {
        self.set("holds-answer", Some(name));
    }

    /// The file that is there while the answer `name` waits.
    #[must_use]
    pub fn held(&self, name: &str) -> PathBuf {
        self.dir.join(format!("held-{name}"))
    }

    /// Gives the answer `name` to who asked.
    ///
    /// # Panics
    ///
    /// Panics if it does not wait.
    pub fn hand_out(&self, name: &str) {
        fs::remove_file(self.held(name)).expect("the answer should wait");
    }

    /// The branch of pull request `number`.
    fn head(&self, number: u64) -> String {
        fs::read_to_string(self.part(number, "head")).expect("the pull request should exist")
    }

    fn part(&self, number: u64, name: &str) -> PathBuf {
        self.dir.join(format!("pulls/{number}.{name}"))
    }

    fn set_part(&self, number: u64, name: &str, value: &Value) {
        self.write_whole(&self.part(number, name), &value.to_string());
    }

    /// Whether `gh` has no login from now on.
    pub fn log_out(&self, out: bool) {
        self.set("logged-out", out.then_some(""));
    }

    /// Refuses to open a pull request and says `why`, until it is `None`.
    pub fn refuse(&self, why: Option<&str>) {
        self.set("refuses", why);
    }

    /// Lets every push wait on the side of GitHub, until it is called with `false`.
    pub fn hold_pushes(&self, hold: bool) {
        self.set("holds-pushes", hold.then_some(""));
    }

    /// Whether a push has reached GitHub, also one that waits.
    #[must_use]
    pub fn a_push_arrived(&self) -> bool {
        self.dir.join("push-arrived").exists()
    }

    fn set(&self, name: &str, text: Option<&str>) {
        let file = self.dir.join(name);
        match text {
            Some(text) => self.write_whole(&file, text),
            None if file.exists() => fs::remove_file(file).expect("the file should be removed"),
            None => {}
        }
    }

    /// Writes `file` under another name and renames it, because a daemon may run a `gh` that
    /// reads it at any moment.
    fn write_whole(&self, file: &Path, text: &str) {
        let partial = self.dir.join(format!("partial.{}", std::process::id()));
        fs::write(&partial, text).expect("the file should be written");
        fs::rename(partial, file).expect("the file should get its name");
    }

    /// The lines of a file that `gh` or a hook adds lines to. One that has no newline yet is
    /// still being written, so it is left out.
    fn lines(&self, name: &str) -> Vec<String> {
        let mut text = fs::read(self.dir.join(name)).unwrap_or_default();
        let end = text.iter().rposition(|byte| *byte == b'\n');
        text.truncate(end.unwrap_or_default());
        let text = String::from_utf8(text).expect("the lines should be UTF-8");
        text.lines().map(str::to_owned).collect()
    }
}

impl Drop for FakeGitHub {
    fn drop(&mut self) {
        // A push that waits would never end.
        let _ = fs::remove_file(self.dir.join("holds-pushes"));
        let _ = fs::remove_file(self.dir.join("hangs"));
        let _ = fs::remove_file(self.dir.join("hangs-jobs"));
        for file in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            if file.file_name().to_string_lossy().starts_with("held-") {
                let _ = fs::remove_file(file.path());
            }
        }
    }
}

/// Who did something, as `User` or `Bot` and the login.
fn actor((kind, login): (&str, &str)) -> Value {
    json!({ "__typename": kind, "login": login })
}

fn said(author: &str, association: &str, body: &str) -> Value {
    json!({ "body": body, "authorAssociation": association, "author": { "login": author } })
}

/// `nodes` as a list of GitHub that has nothing more.
fn list(nodes: &[Value]) -> Value {
    json!({ "pageInfo": { "hasNextPage": false, "hasPreviousPage": false }, "nodes": nodes })
}
