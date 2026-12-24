//! The indent of a line and the tabs and spaces it is made of.

use alloc::string::String;

/// `line` with its indent moved by `step` cells to the right or
/// left, tabs first; an empty line stays.
pub fn shift(line: &str, right: bool, tabstop: usize, step: usize) -> String {
    let (columns, rest) = shifted_to(line, right, tabstop, step);
    let mut out = whitespace(0, columns, tabstop);
    out.push_str(rest);
    out
}

/// How long [`shift`] leaves `line`.
pub fn shifted_size(
    line: &str,
    right: bool,
    tabstop: usize,
    by: usize,
) -> usize {
    let (columns, rest) = shifted_to(line, right, tabstop, by);
    blanks(0, columns, tabstop) + rest.len()
}

/// The cells of the indent [`shift`] leaves, and what comes after it.
fn shifted_to(
    line: &str,
    right: bool,
    tabstop: usize,
    step: usize,
) -> (usize, &str) {
    if line.is_empty() {
        return (0, line);
    }
    let rest = line.trim_start_matches([' ', '\t']);
    let columns =
        line[..line.len() - rest.len()].chars().fold(0usize, |col, c| {
            if c == '\t' { col / tabstop * tabstop + tabstop } else { col + 1 }
        });
    let columns = if right {
        columns.saturating_add(step)
    } else {
        columns.saturating_sub(step)
    };
    (columns, rest)
}

/// The tabs and the spaces after them from cell `from` to `to`.
const fn tabbed(from: usize, to: usize, tabstop: usize) -> (usize, usize) {
    let stops = to / tabstop - from / tabstop;
    (stops, if stops == 0 { to - from } else { to % tabstop })
}

/// The bytes of [`whitespace`].
pub const fn blanks(from: usize, to: usize, tabstop: usize) -> usize {
    let (tabs, spaces) = tabbed(from, to, tabstop);
    tabs + spaces
}

/// Whitespace from screen cell `from` to `to`: tabs while a stop
/// fits, spaces after, as `noexpandtab` writes it.
pub fn whitespace(from: usize, to: usize, tabstop: usize) -> String {
    let (tabs, spaces) = tabbed(from, to, tabstop);
    let mut out = "\t".repeat(tabs);
    out.push_str(&" ".repeat(spaces));
    out
}
