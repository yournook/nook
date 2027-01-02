//! Whether the disks have room for an update, asked before anything changes. A full disk in the
//! middle would leave files that are cut off.

use std::fs::{self, File};
use std::io::{BufRead as _, BufReader};
use std::path::Path;

use nook_protocol::base::WhyNotUpdated;

use super::by_git::MISSING;
use crate::Error;
use crate::repository::git::{PROTOCOLS, git};
use crate::system::below::Below;
use crate::system::files::file_error;
use crate::system::room::Room;

/// For the record, the refs, and what hooks write.
const SPARE: u64 = 1024 * 1024;

const BLOCK: u64 = 4096;

/// What `git diff-tree` says of a file.
#[derive(Debug)]
pub(super) struct Listed<'a> {
    pub(super) path: &'a Path,
    pub(super) was: String,
    pub(super) mode: String,
    pub(super) blob: String,
}

/// In bytes.
#[derive(Debug, Default, PartialEq, Eq)]
struct Need {
    /// For the copies.
    nook: u64,
    /// For what Git writes, and for a file beside the one that is put back.
    place: u64,
}

/// `None` if there is room, or if nobody can say. `dir` is that of the update.
pub(super) fn no_room(
    room: &Room,
    dir: &Path,
    (place, index): (&Path, &Path),
    files: &[Listed<'_>],
) -> Result<Option<WhyNotUpdated>, Error> {
    let (Some(of_nook), Some(of_place)) = (room.disk(dir), room.disk(place)) else {
        return Ok(None);
    };
    let need = need(dir, (place, index), files)?;
    let refuse = |path: &Path, needed, free| {
        let place = path.display().to_string();
        let too_much = needed > free;
        too_much.then_some(WhyNotUpdated::NoRoom {
            place,
            needed,
            free,
        })
    };
    if of_nook.id == of_place.id {
        return Ok(refuse(place, need.nook + need.place, of_place.free));
    }
    let of_place = refuse(place, need.place, of_place.free);
    Ok(of_place.or_else(|| refuse(dir, need.nook, of_nook.free)))
}

fn need(dir: &Path, (place, index): (&Path, &Path), files: &[Listed<'_>]) -> Result<Need, Error> {
    let below = Below::new(place).map_err(|error| file_error(place, &error))?;
    let index = fs::metadata(index).map_or(0, |it| blocks(it.len()));
    let (mut copies, mut more, mut largest) = (0, 0, 0);
    for (file, new) in files.iter().zip(sizes(dir, place, files)?) {
        let found = below.find(file.path);
        let found = found.map_err(|error| file_error(&place.join(file.path), &error))?;
        let is_there = found.is_some();
        let old = found
            .filter(|it| !it.is_dir())
            .map_or(0, |it| blocks(it.size));
        copies += old;
        largest = largest.max(old);
        // Git writes none that a sparse checkout leaves out.
        if is_there || file.was == MISSING {
            more += blocks(new).saturating_sub(old);
        }
    }
    Ok(Need {
        nook: copies + index + SPARE,
        place: more + largest + index + SPARE,
    })
}

fn blocks(size: u64) -> u64 {
    size.next_multiple_of(BLOCK)
}

/// Of the new content of the files. 0 if nobody can say, as in a partial clone without the content.
fn sizes(dir: &Path, place: &Path, files: &[Listed<'_>]) -> Result<Vec<u64>, Error> {
    let asked = dir.join("blobs");
    let blobs: Vec<_> = files.iter().map(|file| &file.blob[..]).collect();
    let blobs = blobs.join("\n");
    let input = fs::write(&asked, blobs).and_then(|()| File::open(&asked));
    let input = input.map_err(|error| file_error(&asked, &error))?;
    let sizes = git(place, ["cat-file", "--batch-check=%(objectsize)"])
        .env(PROTOCOLS, "")
        .input(input)
        .bytes()?;
    let lines = BufReader::new(&sizes[..]).lines();
    let sizes = lines.map(|line| line.ok().and_then(|it| it.parse().ok()).unwrap_or(0));
    Ok(sizes.collect())
}

#[cfg(test)]
mod tests;
