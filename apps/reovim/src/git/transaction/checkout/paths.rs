//! Git's diagnostic paths are unframed; accept only one known reconstruction.

use super::{Failure, command, failed};
use reovim_host::process::Service;
use std::{collections::BTreeSet, sync::atomic::AtomicU8};

const TRACKED: &[u8] = concat!(
    "error: Your local changes to the following ",
    "files would be overwritten by checkout:\n"
)
.as_bytes();
const UNTRACKED: &[u8] = concat!(
    "error: The following untracked working tree ",
    "files would be overwritten by checkout:\n"
)
.as_bytes();
const REMOVED: &[u8] = concat!(
    "error: The following untracked working tree ",
    "files would be removed by checkout:\n"
)
.as_bytes();
const DIRECTORIES: &[u8] = concat!(
    "error: Updating the following directories ",
    "would lose untracked files in them:\n"
)
.as_bytes();
const COMMIT: &[u8] = concat!(
    "Please commit your changes or stash them ",
    "before you switch branches.\n"
)
.as_bytes();
const MOVE: &[u8] = b"Please move or remove them before you switch branches.\n";
const HEADERS: [(&[u8], usize); 4] =
    [(TRACKED, 1), (UNTRACKED, 2), (REMOVED, 2), (DIRECTORIES, 3)];
const MODES: usize = 5;

pub(super) fn candidates(
    service: &Service,
    cwd: &[u8],
    decision: &AtomicU8,
) -> Result<BTreeSet<Vec<u8>>, Failure> {
    let mut paths = BTreeSet::new();
    let mut bytes = 0;
    for args in [
        vec![
            b"diff".as_slice(),
            b"--name-only",
            b"--no-renames",
            b"-z",
            b"--no-ext-diff",
            b"--no-textconv",
            b"--",
        ],
        vec![
            b"diff".as_slice(),
            b"--cached",
            b"--name-only",
            b"--no-renames",
            b"-z",
            b"--no-ext-diff",
            b"--no-textconv",
            b"--",
        ],
        vec![b"ls-files".as_slice(), b"--others", b"--exclude-standard", b"-z"],
    ] {
        let raw = command::run(service, cwd, &args, Vec::new(), &[], decision)?;
        collect(&raw, &mut paths, &mut bytes)?;
    }
    Ok(paths)
}

fn collect(
    raw: &[u8],
    paths: &mut BTreeSet<Vec<u8>>,
    bytes: &mut usize,
) -> Result<(), Failure> {
    if raw.is_empty() {
        return Ok(());
    }
    let raw = raw.strip_suffix(&[0]).ok_or_else(|| failed("Invalid"))?;
    for path in raw.split(|&b| b == 0) {
        insert_path(path, paths, bytes)?;
    }
    Ok(())
}

fn insert_path(
    path: &[u8],
    paths: &mut BTreeSet<Vec<u8>>,
    bytes: &mut usize,
) -> Result<(), Failure> {
    if path.is_empty() || path.len() > 4096 {
        return Err(failed("Invalid"));
    }
    insert(path, paths, bytes)?;
    for at in
        path.iter().enumerate().filter_map(|(at, &b)| (b == b'/').then_some(at))
    {
        insert(&path[..at], paths, bytes)?;
        insert(&path[..=at], paths, bytes)?;
    }
    Ok(())
}

fn insert(
    path: &[u8],
    paths: &mut BTreeSet<Vec<u8>>,
    bytes: &mut usize,
) -> Result<(), Failure> {
    if paths.contains(path) {
        return Ok(());
    }
    if paths.len() == 4096 || bytes.saturating_add(path.len()) > 65536 {
        return Err(failed("NoSpace"));
    }
    *bytes += path.len();
    paths.insert(path.to_vec());
    Ok(())
}

pub(super) fn would_overwrite(detail: &[u8]) -> bool {
    start(detail).is_some()
}

fn start(detail: &[u8]) -> Option<usize> {
    HEADERS
        .iter()
        .filter_map(|(header, _)| {
            detail.windows(header.len()).position(|part| part == *header)
        })
        .min()
}

#[derive(Clone, Copy)]
struct Previous {
    node: usize,
    path: Option<(usize, usize)>,
}

struct Grid {
    ways: Vec<u8>,
    previous: Vec<Option<Previous>>,
}

pub(super) fn reconstruct(
    detail: &[u8],
    paths: &BTreeSet<Vec<u8>>,
) -> Option<Vec<Vec<u8>>> {
    if detail.len() > 4096 {
        return None;
    }
    let data = &detail[start(detail)?..];
    let nodes = (data.len() + 1) * MODES;
    let mut grid = Grid { ways: vec![0; nodes], previous: vec![None; nodes] };
    grid.ways[0] = 1;
    for at in 0..data.len() {
        position(&mut grid, data, paths, at);
    }
    let end = data.len() * MODES + 4;
    if grid.ways[end] != 1 {
        return None;
    }
    recover(&grid, data, end)
}

fn position(
    grid: &mut Grid,
    data: &[u8],
    paths: &BTreeSet<Vec<u8>>,
    at: usize,
) {
    for mode in 0..4 {
        let node = at * MODES + mode;
        if grid.ways[node] == 0 {
            continue;
        }
        visit(grid, data, paths, at, mode, node);
    }
}

fn visit(
    grid: &mut Grid,
    data: &[u8],
    paths: &BTreeSet<Vec<u8>>,
    at: usize,
    mode: usize,
    node: usize,
) {
    if mode == 0 || mode == 3 {
        headers(grid, data, at, node);
    }
    if mode == 0 {
        return;
    }
    let footer = match mode {
        1 => COMMIT,
        2 => MOVE,
        _ => b"",
    };
    if !footer.is_empty() && data[at..].starts_with(footer) {
        add(grid, (at + footer.len()) * MODES, node, None);
    }
    tokens(grid, data, paths, at, mode, node);
}

fn headers(grid: &mut Grid, data: &[u8], at: usize, node: usize) {
    for (header, mode) in HEADERS {
        if data[at..].starts_with(header) {
            add(grid, (at + header.len()) * MODES + mode, node, None);
        }
    }
    if data[at..].starts_with(b"Aborting\n") {
        add(grid, (at + 9) * MODES + 4, node, None);
    }
    if data[at] == b'\n' {
        add(grid, (at + 1) * MODES, node, None);
    }
}

fn tokens(
    grid: &mut Grid,
    data: &[u8],
    paths: &BTreeSet<Vec<u8>>,
    at: usize,
    mode: usize,
    node: usize,
) {
    if data[at] != b'\t' {
        return;
    }
    for end in at + 1..data.len() {
        if data[end] != b'\n' || !paths.contains(&data[at + 1..end]) {
            continue;
        }
        add(grid, (end + 1) * MODES + mode, node, Some((at + 1, end)));
    }
}

fn add(
    grid: &mut Grid,
    next: usize,
    from: usize,
    path: Option<(usize, usize)>,
) {
    if grid.ways[next] == 0 {
        grid.previous[next] = Some(Previous { node: from, path });
    }
    grid.ways[next] = grid.ways[next].saturating_add(grid.ways[from]).min(2);
}

fn recover(grid: &Grid, data: &[u8], mut at: usize) -> Option<Vec<Vec<u8>>> {
    let mut paths = BTreeSet::new();
    while at != 0 {
        let previous = grid.previous[at]?;
        if let Some((from, end)) = previous.path {
            paths.insert(data[from..end].to_vec());
        }
        at = previous.node;
    }
    Some(paths.into_iter().collect())
}

#[cfg(test)]
mod tests;
