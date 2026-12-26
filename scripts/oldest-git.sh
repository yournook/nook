#!/bin/bash
# Replaces the Git of an Ubuntu runner of GitHub, which is newer, by the one of the
# distribution, for the tests with the oldest Git that Nook supports:
#
#   bash scripts/oldest-git.sh 2.43
#
# It fails if the distribution has another version, so the tests never run with a newer one
# unnoticed.
set -euo pipefail

wanted=$1
sudo apt-get update
# The runner also takes packages from an archive with newer versions. A version of a package
# is like 1:2.43.0-1ubuntu7.3, and the newest one comes first.
version=$(apt-cache madison git | awk -v wanted="1:$wanted." '
    index($3, wanted) == 1 && !found { print $3; found = 1 }')
if [ -z "$version" ]; then
    echo "this system has no package of Git $wanted:" >&2
    apt-cache madison git >&2
    exit 1
fi
sudo apt-get install -y --allow-downgrades "git=$version" "git-man=$version"

# Another `git` can be first in the PATH.
hash -r
installed=$(git version)
case $installed in
    "git version $wanted."*) echo "$installed" ;;
    *)
        echo "$(command -v git) is $installed and not $wanted" >&2
        exit 1
        ;;
esac
