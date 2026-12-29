//! What Git says of a merge of two sides, and what of that can be relied on.
//!
//! Two tasks often start with different commits. Their files cannot be compared by name then, because
//! one of the commits can have renamed a file, and a merge from one of the starts alone also finds
//! what is in conflict with the other start. So the changes of each are first moved onto one common
//! start, and only the merge of these two counts: whatever the tasks started with is on both sides.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use super::{Side, attributes, commit_tree};
use crate::Error;
use crate::git::is_merged;
use crate::task_git::apart;

/// The names of the merges that Git does by itself. With any other one, a program of the settings
/// merges.
const BUILT_IN: [&str; 3] = ["text", "binary", "union"];

/// Has Git take the first side wherever two contents are in conflict.
const KEEP_FIRST: [&str; 2] = ["-X", "ours"];

/// How the advice begins that Git before 2.44 prints for people after all the rest, also with `-z`, if a
/// submodule is in conflict.
const ADVICE: &[u8] = b"Recursive merging with submodules currently only supports trivial cases.\n";

/// Merges for one look. It works in a directory that [`apart::create_dir`] made.
#[derive(Debug)]
pub(super) struct Merger<'a> {
    own: &'a Path,
    /// The commit of the base branch, whose attributes count.
    base: &'a str,
    /// The merge of a file for which the attributes say nothing.
    default: String,
    /// Whether Git reads each file anew before it merges, which can need a filter.
    renormalizes: bool,
    /// The common start of each two different ones.
    starts: HashMap<[String; 2], Start>,
    /// The changes that were moved to another start.
    moved: HashMap<(Side, String), Moved>,
}

/// What changes are compared with.
#[derive(Debug, Clone, Default)]
struct Start {
    commit: String,
    /// The paths at which it is made of commits that are in conflict. Nobody knows what somebody has
    /// solved there, and what is a change of its own.
    disputed: Vec<Vec<u8>>,
}

/// The changes of a side on top of another start.
#[derive(Debug, Clone, Default)]
struct Moved {
    commit: String,
    /// The paths at which it may not have all that the side has changed. An empty one stands for
    /// everything.
    lost: Vec<Vec<u8>>,
}

impl<'a> Merger<'a> {
    pub(super) fn new(own: &'a Path, base: &'a str) -> Result<Self, Error> {
        let git = |args: &[&str]| apart::git_at(own).args(args).line();
        let default = git(&["config", "merge.default"])?;
        let renormalizes = git(&["config", "--type=bool", "merge.renormalize"])?;
        Ok(Self {
            own,
            base,
            default: default.unwrap_or_else(|| "text".to_owned()),
            renormalizes: renormalizes.as_deref() == Some("true"),
            starts: HashMap::new(),
            moved: HashMap::new(),
        })
    }

    /// The files in conflict between the own changes of both sides. With the base branch, which has no
    /// start, these are all changes since the task has left it.
    pub(super) fn compare(&mut self, sides: &[Side; 2]) -> Result<Vec<String>, Error> {
        let [one, other] = sides;
        if one.starts.is_empty() || other.starts.is_empty() {
            return self.conflicts(None, [&one.commit, &other.commit]);
        }
        let first = self.start_of(one)?;
        let second = self.start_of(other)?;
        let Start { commit, disputed } = self.common_start(&first, &second)?;
        let moved_one = self.moved(one, &first.commit, &commit)?;
        let moved_other = self.moved(other, &second.commit, &commit)?;
        let commits = [&*moved_one.commit, &*moved_other.commit];
        let files = self.conflicts(Some(&commit), commits)?.into_iter();
        let (uncertain, files): (Vec<_>, Vec<_>) =
            files.partition(|file| is_at(file.as_bytes(), &disputed));
        if !files.is_empty() {
            return Ok(files);
        }
        // On the common start, a file has the name that it has in `disputed`.
        let is_disputed =
            !uncertain.is_empty() || { self.touched(&commit, &moved_one.commit, &disputed)? }
                .is_some()
                && { self.touched(&commit, &moved_other.commit, &disputed)? }.is_some();
        if is_disputed {
            return Err(Error::other(
                "both have changed a file in which what they started with is in conflict",
            ));
        }
        for (lost, changed) in [
            (&moved_one.lost, &moved_other.commit),
            (&moved_other.lost, &moved_one.commit),
        ] {
            if let Some(path) = self.touched(&commit, changed, lost)? {
                return Err(Error::other(format!(
                    "both have changed {path}, and one of them conflicts there with what the other \
                     one started with"
                )));
            }
        }
        Ok(files)
    }

    /// All that `side` started with.
    fn start_of(&mut self, side: &Side) -> Result<Start, Error> {
        let mut starts = side.starts.iter().map(|commit| Start {
            commit: commit.clone(),
            disputed: Vec::new(),
        });
        let first = starts.next().unwrap_or_default();
        starts.try_fold(first, |start, next| self.common_start(&start, &next))
    }

    /// What both starts have: the later one, or a merge of them if neither has the other, such as for a
    /// task that comes after another one.
    fn common_start(&mut self, one: &Start, other: &Start) -> Result<Start, Error> {
        let mut start = if one.commit == other.commit {
            Start {
                commit: one.commit.clone(),
                disputed: Vec::new(),
            }
        } else {
            self.merged_start([&one.commit, &other.commit])?
        };
        start.disputed.extend_from_slice(&one.disputed);
        start.disputed.extend_from_slice(&other.disputed);
        Ok(start)
    }

    /// The same for two different commits.
    fn merged_start(&mut self, commits: [&str; 2]) -> Result<Start, Error> {
        let both = commits.map(str::to_owned);
        if let Some(start) = self.starts.get(&both) {
            return Ok(start.clone());
        }
        let shared = apart::git_at(self.own).args(["merge-base"]).args(commits);
        let shared = shared.text()?;
        let [one, other] = commits;
        let mut in_order = [(one, other), (other, one)].into_iter();
        let later = in_order.find(|(earlier, _)| *earlier == shared.trim());
        let (commit, disputed) = if let Some((_, later)) = later {
            (later.to_owned(), Vec::new())
        } else {
            let merged = self.merge(&[], None, commits)?;
            let commit = commit_tree(apart::git_at(self.own), &merged.tree, &both)?;
            (commit, merged.lost)
        };
        let start = Start { commit, disputed };
        self.starts.insert(both, start.clone());
        Ok(start)
    }

    /// The own changes of `side` since `from` on top of `start`. What conflicts with that is no
    /// conflict between the two tasks. There, the lines of the task stay, as if it had solved the
    /// conflict so. The whole place counts as changed by it then, and the other task conflicts with
    /// it if it has changed something there. The marks of Git would hide that, because they stand
    /// around both versions.
    fn moved(&mut self, side: &Side, from: &str, start: &str) -> Result<Moved, Error> {
        if from == start {
            return Ok(Moved {
                commit: side.commit.clone(),
                lost: Vec::new(),
            });
        }
        let key = (side.clone(), start.to_owned());
        if let Some(moved) = self.moved.get(&key) {
            return Ok(moved.clone());
        }
        // A file that needs a program is found by the merge with the other task, if that has changed
        // it too.
        let merged = self.merge(&KEEP_FIRST, Some(from), [&side.commit, start])?;
        let parents = [start.to_owned()];
        let commit = commit_tree(apart::git_at(self.own), &merged.tree, &parents)?;
        let lost = merged.lost;
        let moved = Moved { commit, lost };
        self.moved.insert(key, moved.clone());
        Ok(moved)
    }

    /// The first file that `commit` changes since `start` and that is at one of `paths`.
    fn touched(
        &self,
        start: &str,
        commit: &str,
        paths: &[Vec<u8>],
    ) -> Result<Option<String>, Error> {
        if paths.is_empty() {
            return Ok(None);
        }
        let changed = ["diff-tree", "-r", "-z", "--name-only", "--no-renames"];
        let changed = apart::git_at(self.own).args(changed);
        let changed = changed.args([start, commit]).bytes()?;
        let mut changed = changed.split(|&byte| byte == 0);
        let path = changed.find(|path| !path.is_empty() && is_at(path, paths));
        Ok(path.map(|path| String::from_utf8_lossy(path).into_owned()))
    }

    /// The files in conflict in a merge of two commits that began at `start`, or where Git finds that
    /// they did. Fails if there are none and Git alone cannot say what comes of it: if a file needs a
    /// program, or if it names no file for a conflict, such as one about submodules, whose commits it
    /// does not have here.
    fn conflicts(&self, start: Option<&str>, commits: [&str; 2]) -> Result<Vec<String>, Error> {
        let merged = self.merge(&[], start, commits)?;
        let programs = self.programs(&merged.both_changed)?;
        // What Git says of these is of a merge as texts.
        let is_known = |file: &String| !programs.iter().any(|(path, _)| path == file);
        let files = merged.files.into_iter().filter(is_known).collect();
        let files = real_names(files, commits);
        if !files.is_empty() {
            return Ok(files);
        }
        if let Some((path, needs)) = programs.first() {
            return Err(Error::other(format!("{path} needs {needs}")));
        }
        if merged.is_clean {
            return Ok(files);
        }
        Err(Error::other(match merged.submodules.first() {
            Some(submodule) => format!("both have another commit of the submodule {submodule}"),
            None => "there is a conflict for which Git names no file".to_owned(),
        }))
    }

    fn merge(
        &self,
        options: &[&str],
        start: Option<&str>,
        commits: [&str; 2],
    ) -> Result<Merged, Error> {
        let merge = ["merge-tree", "--write-tree", "--name-only"];
        let merge = { apart::git_at(self.own) }
            .attributes_from(self.base)
            .args(merge)
            .args(options);
        let merge = merge.args(start.map(|start| format!("--merge-base={start}")));
        let mut merge = merge.args(["--messages", "-z"]).args(commits);
        let output = merge.output()?;
        if !is_merged(&output) {
            return Err(merge.failure(&output));
        }
        let merged = Merged::read(&output.stdout);
        let merged = merged.ok_or_else(|| merge.failed("Nook cannot read what it printed"))?;
        Ok(Merged {
            is_clean: output.status.success(),
            ..merged
        })
    }

    /// Those of `paths` that a program has to merge, and which one. Git has merged them as texts.
    fn programs(&self, paths: &[Vec<u8>]) -> Result<Vec<(String, String)>, Error> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let git = apart::git_at(self.own).attributes_from(self.base);
        let found = attributes(git, self.own, &["merge", "filter"], paths)?;
        let needs = { paths.iter().zip(found.chunks(6)) }.filter_map(|(path, found)| {
            let (merge, filter) = (&*found[2], &*found[5]);
            let path = String::from_utf8_lossy(path).into_owned();
            Some((path, self.program(merge, filter)?))
        });
        Ok(needs.collect())
    }

    /// The program that merges a file whose attributes `merge` and `filter` have these values.
    fn program(&self, merge: &str, filter: &str) -> Option<String> {
        let driver = match merge {
            "set" | "unset" => "text",
            "unspecified" => &self.default,
            named => named,
        };
        if !BUILT_IN.contains(&driver) {
            return Some(format!("the merge driver {driver:?}"));
        }
        let is_filtered = self.renormalizes && !["unspecified", "unset"].contains(&filter);
        is_filtered.then(|| format!("the filter {filter:?}"))
    }
}

/// `files` as they are called in the repository. Git adds the name of a side to a file that is in the
/// way of a directory, and that is one of `commits` here.
fn real_names(files: Vec<String>, commits: [&str; 2]) -> Vec<String> {
    let added = commits.map(|commit| format!("~{commit}"));
    let mut names = Vec::new();
    for file in files {
        let cut = added.iter().find_map(|added| file.split_once(added));
        let name = cut.map_or(&*file, |(name, _)| name).to_owned();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// Whether `path` is one of `paths`, or one of the two is a directory of the other.
fn is_at(path: &[u8], paths: &[Vec<u8>]) -> bool {
    let path = Path::new(OsStr::from_bytes(path));
    let mut paths = paths.iter().map(|path| Path::new(OsStr::from_bytes(path)));
    paths.any(|other| path.starts_with(other) || other.starts_with(path))
}

/// What `git merge-tree` made of two commits.
#[derive(Debug, Default, PartialEq, Eq)]
struct Merged {
    is_clean: bool,
    /// The result, also if there are conflicts.
    tree: String,
    /// The files in conflict that are no submodules.
    files: Vec<String>,
    /// The submodules in conflict.
    submodules: Vec<String>,
    /// The files that both sides have changed, so that Git merged what is in them.
    both_changed: Vec<Vec<u8>>,
    /// The paths of the conflicts after which the tree may not have what each side did, such as one
    /// about a file that a side has deleted. An empty one stands for a conflict without a path.
    lost: Vec<Vec<u8>>,
}

impl Merged {
    /// Reads what `git merge-tree --name-only --messages -z` printed: the tree, the files in conflict,
    /// an empty entry, and then of each message the number of its paths, these, its kind, and its text.
    /// `None` if it is anything else, also if the end is missing.
    fn read(printed: &[u8]) -> Option<Self> {
        let end = printed.iter().rposition(|&byte| byte == 0)?;
        let (printed, after) = (&printed[..end], &printed[end + 1..]);
        if !after.is_empty() && !after.starts_with(ADVICE) {
            return None;
        }
        let mut entries = printed.split(|&byte| byte == 0);
        let text = |entry: &[u8]| String::from_utf8_lossy(entry).into_owned();
        let mut merged = Self {
            tree: text(entries.next()?),
            ..Self::default()
        };
        loop {
            match entries.next()? {
                [] => break,
                file => merged.files.push(text(file)),
            }
        }
        while let Some(count) = entries.next() {
            let count: usize = std::str::from_utf8(count).ok()?.parse().ok()?;
            let paths = (0..count).map(|_| entries.next().map(<[u8]>::to_vec));
            let mut paths = paths.collect::<Option<Vec<_>>>()?;
            let (kind, _text) = (entries.next()?, entries.next()?);
            if kind == b"Auto-merging" {
                merged.both_changed.extend(paths);
            } else if kind.starts_with(b"CONFLICT") {
                if kind.starts_with(b"CONFLICT (submodule") {
                    merged
                        .submodules
                        .extend(paths.iter().map(|path| text(path)));
                }
                if paths.is_empty() {
                    paths.push(Vec::new());
                }
                merged.lost.extend(paths);
            }
        }
        let submodules = &merged.submodules;
        merged.files.retain(|file| !submodules.contains(file));
        Some(merged)
    }
}

#[cfg(test)]
mod tests;
