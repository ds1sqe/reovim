//! Zero-context hunk boundaries become source-line marks and destinations.

use alloc::{format, vec::Vec};
use reovim_client_api::{git::Destination, looks};
use reovim_git_api::result::Hunk;
use reovim_kernel_interface::Error;
use reovim_sdk::sgr;

pub fn line(hunk: &Hunk) -> u64 {
    hunk.buffer_line.saturating_sub(u64::from(hunk.buffer_lines == 0))
}

pub fn signs(hunks: &[Hunk], first: u64, last: u64) -> Vec<looks::Sign> {
    let mut signs = Vec::new();
    for hunk in hunks {
        let (start, count, glyph, look) = mark(hunk);
        let end = start.saturating_add(count).min(last.saturating_add(1));
        let start = start.max(first);
        signs.extend((start..end).take(4096 - signs.len()).map(|line| {
            looks::Sign {
                line,
                glyph: glyph.into(),
                look,
                priority: 50,
                until: 0,
            }
        }));
    }
    signs
}

// Hunk identity and the old text can change without moving a mark.
// Include the offsets used to choose signs for a viewport's byte range.
pub fn same(previous: Option<&crate::Query>, next: &crate::Query) -> bool {
    let Some(old) = previous else { return next.hunks.is_empty() };
    let mut marks = old.hunks.iter().map(mark);
    if !marks.clone().eq(next.hunks.iter().map(mark)) {
        return false;
    }
    old.revision == next.revision
        || marks.all(|(at, n, ..)| {
            let from = usize::try_from(at).unwrap_or(usize::MAX);
            let count =
                usize::try_from(n.saturating_add(1)).unwrap_or(usize::MAX);
            let before = old.lines.iter().skip(from).take(count);
            before.eq(next.lines.iter().skip(from).take(count))
        })
}

fn mark(hunk: &Hunk) -> (u64, u64, &'static str, u64) {
    if hunk.buffer_lines == 0 {
        (line(hunk), 1, "_", sgr::RED)
    } else if hunk.index_lines == 0 {
        (line(hunk), hunk.buffer_lines, "+", sgr::GREEN)
    } else {
        (line(hunk), hunk.buffer_lines, "~", sgr::YELLOW)
    }
}

pub fn navigate(
    hunks: &[Hunk],
    at: u64,
    count: u64,
    backward: bool,
) -> Result<Destination, Error> {
    if hunks.is_empty() {
        return Err(Error::Invalid);
    }
    let first = if backward {
        hunks
            .iter()
            .rposition(|hunk| line(hunk) < at)
            .unwrap_or(hunks.len() - 1)
    } else {
        hunks.iter().position(|hunk| line(hunk) > at).unwrap_or(0)
    };
    let count = count.max(1);
    let offset = (count - 1) % hunks.len() as u64;
    let offset = usize::try_from(offset).map_err(|_| Error::Invalid)?;
    let target = if backward {
        (first + hunks.len() - offset) % hunks.len()
    } else {
        (first + offset) % hunks.len()
    };
    let wrapped = if backward {
        line(&hunks[first]) >= at || count > first as u64 + 1
    } else {
        line(&hunks[first]) <= at || count > (hunks.len() - first) as u64
    };
    let suffix = if wrapped { " (wrapped)" } else { "" };
    Ok(Destination {
        line: line(&hunks[target]),
        message: format!("Hunk {} of {}{suffix}", target + 1, hunks.len()),
    })
}

pub fn selected(hunks: &[Hunk], at: u64) -> Result<(usize, &Hunk), Error> {
    hunks
        .iter()
        .enumerate()
        .find(|(_, hunk)| {
            let from = line(hunk);
            at >= from && at < from.saturating_add(hunk.buffer_lines.max(1))
        })
        .ok_or(Error::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hunk(at: u64, old: u64, new: u64) -> Hunk {
        Hunk {
            id: at + 1,
            index_line: at,
            index_lines: old,
            buffer_line: at,
            buffer_lines: new,
            index_at: 0,
            index_len: 0,
            buffer_at: 0,
            buffer_len: 0,
        }
    }

    #[test]
    fn top_bottom_changes_additions_and_deletions_keep_zero_based_anchors() {
        let hunks =
            [hunk(0, 1, 0), hunk(2, 1, 1), hunk(4, 0, 2), hunk(8, 1, 0)];
        let marks = signs(&hunks, 0, 9);
        assert_eq!(
            marks
                .iter()
                .map(|s| (s.line, s.glyph.as_str()))
                .collect::<Vec<_>>(),
            [(0, "_"), (2, "~"), (4, "+"), (5, "+"), (7, "_")]
        );
        assert_eq!(signs(&hunks, 5, 5)[0].line, 5);
    }

    #[test]
    fn counts_wrap_in_both_directions_and_empty_has_no_destination() {
        let hunks = [hunk(0, 1, 1), hunk(3, 1, 1), hunk(8, 1, 1)];
        assert_eq!(navigate(&hunks, 0, 2, false).unwrap().line, 8);
        assert_eq!(navigate(&hunks, 8, 2, false).unwrap().line, 3);
        assert!(
            navigate(&hunks, 8, 2, false).unwrap().message.contains("wrapped")
        );
        assert_eq!(navigate(&hunks, 0, 2, true).unwrap().line, 3);
        assert_eq!(navigate(&hunks, 3, u64::MAX, true).unwrap().line, 3);
        assert_eq!(navigate(&[], 0, 1, false), Err(Error::Invalid));
        assert_eq!(navigate(&[hunk(0, 1, 0)], 0, 1, true).unwrap().line, 0);
    }
}
