//! The last step before the terminal: what goes through here gives it no
//! order.

use std::borrow::Cow;

use reovim_client_api::{one_line, visible, width};

/// What a control character becomes. Whoever drew the row had to show it,
/// so this is the sign that one place forgot to.
const FORGOTTEN: char = '\u{fffd}';

type Runs = Vec<(u64, u64, u64)>;

/// `text` and its `runs` without a control character. The runs count
/// bytes, and stay on the characters they were on.
pub fn row(text: &str, runs: Runs) -> (Cow<'_, str>, Runs) {
    if !text.contains(char::is_control) {
        return (Cow::Borrowed(text), runs);
    }
    let mut plain = String::new();
    // Where each byte of `text` is now, and its end.
    let mut now = Vec::with_capacity(text.len() + 1);
    for c in text.chars() {
        now.extend((0..c.len_utf8()).map(|part| plain.len() + part));
        plain.push(if c.is_control() { FORGOTTEN } else { c });
    }
    now.push(plain.len());
    let moved = |at: u64| {
        let old = usize::try_from(at).ok().and_then(|at| now.get(at));
        // Past the end: the cell of the line end, as many bytes further.
        let past = || at - text.len() as u64 + plain.len() as u64;
        old.map_or_else(past, |&at| at as u64)
    };
    let runs = runs
        .into_iter()
        .map(|(from, to, look)| (moved(from), moved(to), look))
        .collect();
    (Cow::Owned(plain), runs)
}

/// What the program says before or after the editor, on lines of its own.
pub fn lines(text: &str) -> String {
    text.split('\n').map(one_line).collect::<Vec<_>>().join("\n")
}

/// The line of a prompt, and the cells in front of the cursor that stands
/// behind `before` of its chars.
pub fn prompt(text: &str, before: usize) -> (Cow<'_, str>, usize) {
    let cells = |c| visible(c).map(width).sum::<usize>();
    (one_line(text), text.chars().take(before).map(cells).sum())
}

#[cfg(test)]
mod tests;
