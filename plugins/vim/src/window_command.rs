//! Semantic window commands decoded by Vim, performed by its host.

use crate::{Effect, Key, Pending, Vim};
use alloc::string::String;

/// A window operation. Zero counts retain the command's default meaning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowCommand {
    /// Split the active window; axis 1 is columns, 2 rows.
    Split { axis: u8, size: usize },
    /// Split over a named path; an empty path creates an unnamed Buffer.
    Open { axis: u8, size: usize, path: String },
    /// Close the indexed window (zero is current); quit permits last exit.
    Close { index: usize, quit: bool },
    /// Keep the indexed window, or the current one for zero.
    Only(usize),
    /// Select the indexed window, or traverse once when index is zero.
    Cycle { backward: bool, index: usize },
    /// Move through neighbours; recent selects the last accessed window.
    Focus { direction: &'static str, count: usize },
    /// Grow or shrink allocated cells along one axis.
    Resize { axis: u8, amount: i64 },
    /// Set allocated cells; zero requests the maximum.
    Fit { axis: u8, size: usize },
    /// Equalize the active tab's layout.
    Equalize,
}

impl WindowCommand {
    fn of(key: Key, count: usize) -> Option<Self> {
        let amount = i64::try_from(count.max(1)).unwrap_or(i64::MAX);
        Some(match key {
            Key::Char('s') => Self::Split { axis: 2, size: count },
            Key::Char('v') => Self::Split { axis: 1, size: count },
            Key::Char('c') => Self::Close { index: count, quit: false },
            Key::Char('q') => Self::Close { index: count, quit: true },
            Key::Char('o') => Self::Only(count),
            Key::Char('w' | 'W') | Key::Ctrl('w') => {
                Self::Cycle { backward: key == Key::Char('W'), index: count }
            }
            Key::Char('h') => Self::Focus { direction: "left", count },
            Key::Char('j') => Self::Focus { direction: "down", count },
            Key::Char('k') => Self::Focus { direction: "up", count },
            Key::Char('l') => Self::Focus { direction: "right", count },
            Key::Char('p') => Self::Focus { direction: "recent", count: 1 },
            Key::Char('=') => Self::Equalize,
            Key::Char('+') => Self::Resize { axis: 2, amount },
            Key::Char('-') => Self::Resize { axis: 2, amount: -amount },
            Key::Char('>') => Self::Resize { axis: 1, amount },
            Key::Char('<') => Self::Resize { axis: 1, amount: -amount },
            Key::Char('_') => Self::Fit { axis: 2, size: count },
            Key::Char('|') => Self::Fit { axis: 1, size: count },
            _ => return None,
        })
    }
}

impl Vim {
    pub(crate) const fn window_prefix(&mut self, count: usize) -> Effect {
        self.pending.key = Some('\u{17}');
        self.pending.window_count = count;
        self.pending.count = 0;
        self.keep_want = true;
        Effect::Nothing
    }

    pub(crate) fn window_second(&mut self, key: Key, after: usize) -> Effect {
        let before = self.pending.window_count;
        self.pending = Pending::default();
        let count = match (before, after) {
            (0, count) | (count, 0) => count,
            _ => before.saturating_mul(after),
        };
        let effect = WindowCommand::of(key, count)
            .map_or(Effect::Nothing, Effect::Window);
        self.settle(&effect);
        effect
    }
}
