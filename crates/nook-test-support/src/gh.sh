#!/bin/sh
# Stands in for `gh`, see `FakeGitHub` in github.rs, which fills in what is in braces, and so
# does scripts/e2e.sh.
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
# A mutation that GitHub decided against, for the reason $1.
refuse_mutation() {
    printf '{"data":{"enqueuePullRequest":null},"errors":[%s]}' \
        '{"type":"UNPROCESSABLE","path":["enqueuePullRequest"],"message":"No"}'
    echo "gh: $1" >&2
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
# Sets `into` to the commit of the branch that the pull request goes into. Without the rule, it is
# that of `main`, into which everything is merged here whatever name a test gave.
base_of_pull() {
    part base main
    [ -e "$dir/needs-up-to-date" ] || part=main
    commit_of "$part"
    into=$commit
}
# Whether the branch at $1 lacks commits of the base branch at $2, and a rule asks for them.
is_behind() {
    [ -e "$dir/needs-up-to-date" ] && ! in_app merge-base --is-ancestor "$2" "$1"
}
status() {
    part head ''
    commit_of "$part"
    part merged-head "$commit"
    head=$part
    base_of_pull
    if [ -e "$dir/undecided" ]; then
        mergeable=UNKNOWN merge_state=UNKNOWN
    elif merges "$head" "$into"; then
        mergeable=MERGEABLE merge_state=CLEAN
        ! is_behind "$head" "$into" || merge_state=BEHIND
    else
        mergeable=CONFLICTING merge_state=DIRTY
    fi
    part state OPEN
    printf '"state":"%s","mergeable":"%s","headRefOid":"%s",' "$part" "$mergeable" "$head"
    part draft false
    printf '"isDraft":%s,"mergeStateStatus":"%s","reviewDecision":null,' "$part" "$merge_state"
    part base main
    printf '"baseRefName":"%s","baseRef":{"target":{"oid":"%s"}},' "$part" "$into"
    enabled=false entry=null removed=''
    [ ! -e "$dir/merge-queue" ] || enabled=true
    # The files have the commit that was queued, and why it was taken out.
    part queued ''
    [ -z "$part" ] || entry="{\"id\":\"queued-$part\"}"
    part taken-out ''
    [ -z "$part" ] || removed="{\"id\":\"taken-out-$part\",\"reason\":\"$part\"}"
    printf '"isMergeQueueEnabled":%s,"mergeQueueEntry":%s,"timelineItems":{"nodes":[%s]},' \
        "$enabled" "$entry" "$removed"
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
# The runs that GitHub Actions and others have for the last commit of the pull request $1, and the
# default branch, if the part $2 of the request asks for them.
suites() {
    case "$2" in
    *"pullRequest(number: $1) { ...fields suites: "*) ;;
    *) return 0 ;;
    esac
    echo "$1" >> "$dir/suites-asked"
    part suites "$none"
    printf ',"suites":{"nodes":[{"commit":{"oid":"%s","checkSuites":%s}}]}' "$head" "$part"
    printf ',"project":{"defaultBranchRef":{"name":"main","target":{"oid":"%s"}}}' "$base"
}
# Kills who asked, as a daemon that gets no chance to do anything more, if a test wants it at $1.
# At `question-3`, it is the third question from then on.
killed_at() {
    [ -e "$dir/kills-at" ] || return 0
    point=$(cat "$dir/kills-at")
    case "$1 $point" in
    "$point $point" | "question question-1")
        rm -f -- "$dir/kills-at"
        kill -KILL "$PPID"
        exit 1
        ;;
    "question question-"*) write_whole "$dir/kills-at" "question-$((${point#question-} - 1))" ;;
    esac
}
# Adds an error at the path $3 if GitHub cannot read something in the pull request or the issue
# $2, as $1 says. What was sent of it looks whole.
hole() {
    if [ -e "$dir/broken-$1" ] && [ "$(cat "$dir/broken-$1")" = "$2" ]; then
        errors="$errors${errors:+,}{\"type\":\"INTERNAL\",\"message\":\"A part is missing\",\"path\":$3}"
    fi
}
# Those that the part $2 of the request asks for, under the name $1.
pulls() {
    none='{"pageInfo":{"hasNextPage":false,"hasPreviousPage":false},"nodes":[]}'
    separator=''
    commit_of main
    base=$commit
    for pull in "$dir"/pulls/*.json; do
        pull=${pull%.json}
        number=${pull##*/}
        case "$2" in
        *"p$number: pullRequest(number: $number)"*)
            printf '%s"p%s":{%s}' "$separator" "$number" "$(
                status
                suites "$number" "$2"
            )"
            separator=','
            hole pull "$number" "[\"$1\",\"p$number\",\"reviews\"]"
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
    *'...fields '*) killed_at question ;;
    esac
    case "$request" in
    *'tip: ref('*)
        asked=${request##*refs/heads/}
        asked=${asked%%[\\\"]*}
        printf '%s\n' "$asked" >> "$dir/tip-questions"
        if [ -e "$dir/fails-tips" ]; then
            cat "$dir/fails-tips" >&2
            exit 1
        fi
        if [ -e "$dir/tip-once" ]; then
            commit=$(cat "$dir/tip-once")
            rm "$dir/tip-once"
        elif [ -e "$dir/tip" ]; then
            commit=$(cat "$dir/tip")
        else
            commit_of "$asked"
        fi
        printf '{"data":{"repository":{"tip":{"target":{"oid":"%s"}}}}}' "$commit"
        hold_answer
        exit
        ;;
    *requiresStrictStatusChecks*)
        asked=${request##*refs/heads/}
        printf '%s\n' "${asked%%[\\\"]*}" >> "$dir/rule-questions"
        if [ -e "$dir/fails-rules" ]; then
            cat "$dir/fails-rules" >&2
            exit 1
        fi
        printf '{"data":{"repository":%s}}' "$(cat "$dir/rules")"
        hold_answer
        exit
        ;;
    *mergeCommitAllowed*)
        killed_at methods
        printf '{"data":{"repository":%s}}' "$(cat "$dir/merge-methods")"
        hold_answer
        exit
        ;;
    esac
    case "$request" in
    *'{ id isInMergeQueue }'*)
        pull=${request##*pullRequest(number: }
        pull=${pull%%)*}
        queued=false
        [ ! -e "$dir/pulls/$pull.queued" ] || queued=true
        printf '{"data":{"repository":{"pullRequest":{"id":"PR_%s","isInMergeQueue":%s}}}}' \
            "$pull" "$queued"
        exit
        ;;
    *viewerMergeHeadlineText*)
        killed_at methods
        pull=${request##*pullRequest(number: }
        IFS= read -r texts < "$dir/merge-texts"
        printf '{"data":{"repository":{"pullRequest":{"id":"PR_%s",%s' "${pull%%)*}" "$texts"
        exit
        ;;
    *enqueuePullRequest*)
        killed_at before-merge
        pull=${request##*'"pullRequestId":"PR_'}
        pull="$dir/pulls/${pull%%\"*}"
        if [ -e "$dir/merge-loses" ]; then
            cat "$dir/merge-loses" >&2
            exit 1
        fi
        [ ! -e "$dir/refuses-merges" ] || refuse_mutation "$(cat "$dir/refuses-merges")"
        head=$(in_app rev-parse "refs/heads/$(cat "$pull.head")")
        case "$request" in
        *"\"expectedHeadOid\":\"$head\""*) ;;
        *)
            refuse_mutation 'Head branch was modified'
            ;;
        esac
        rm -f -- "$pull.taken-out"
        write_whole "$pull.queued" "$head"
        echo "$head" >> "$dir/queuings"
        killed_at after-merge
        lose_answer
        printf '{"data":{"enqueuePullRequest":{"clientMutationId":null}}}'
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
        pulls repository "${request%%closed: repository(*}"
        printf '}'
        before=','
        ;;
    *'report: repository('*) commented ;;
    esac
    case "$request" in
    *'closed: repository('*)
        printf '%s"closed":{' "$before"
        pulls closed "${request#*closed: repository(}"
        printf '}'
        before=','
        ;;
    esac
    case "$request" in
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
'repos/yournook/app/pulls?state=all&head=yournook%3A'*)
    branch="${4##*%3A}"
    listed=''
    for pull in "$dir"/pulls/*.json; do
        pull=${pull%.json}
        part head ''
        [ -e "$pull.json" ] && [ "$part" = "$branch" ] || continue
        part state OPEN
        case $part in
        OPEN) state=open merged_at=null ;;
        MERGED) state=closed merged_at='"2026-12-28T10:00:00Z"' ;;
        *) state=closed merged_at=null ;;
        esac
        part merged-head ''
        # The branch can be gone once the pull request is not open anymore.
        commit=$part
        [ -n "$commit" ] || commit=$(in_app rev-parse --quiet --verify "refs/heads/$branch") || :
        answer=$(cat "$pull.json")
        part base main
        rest=$(printf '"state":"%s","merged_at":%s,"head":{"sha":"%s"},"base":{"ref":"%s"}' \
            "$state" "$merged_at" "$commit" "$part")
        # The newest is first.
        listed="${answer%\}},$rest}${listed:+,}$listed"
    done
    printf '[%s]' "$listed"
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
    killed_at before-merge
    echo "$pull" >> "$dir/merge-tries"
    for loses in "$dir/merge-loses" "$pull.loses"; do
        [ -e "$loses" ] || continue
        cat "$loses" >&2
        exit 1
    done
    if [ "$(cat "$pull.state" 2> /dev/null)" = MERGED ]; then
        echo 'gh: Pull Request is not mergeable (HTTP 405)' >&2
        exit 1
    fi
    if [ -e "$dir/merge-queue" ]; then
        echo 'gh: Changes must be made through the merge queue (HTTP 405)' >&2
        exit 1
    fi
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
    base_of_pull
    if is_behind "$head" "$into"; then
        echo 'gh: Head branch is out of date (HTTP 405)' >&2
        exit 1
    fi
    tree=$(in_app merge-tree --write-tree main "$head")
    set -- -p main -m 'Merged by nook'
    case "$request" in *'"merge_method":"merge"'*) set -- "$@" -p "$head" ;; esac
    commit=$(in_app -c user.name=GitHub -c user.email=github@example.com commit-tree "$tree" "$@")
    in_app update-ref refs/heads/main "$commit"
    printf '%s\n' "$request" >> "$dir/merges"
    write_whole "$pull.merged-head" "$head"
    write_whole "$pull.state" MERGED
    killed_at after-merge
    lose_answer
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
