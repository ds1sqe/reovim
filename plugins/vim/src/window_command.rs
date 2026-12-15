//! Semantic window commands decoded by Vim, performed by its host.

use crate::{Effect, Key, Mode, Pending, Vim};
use alloc::string::String;

/// A window operation. Zero counts retain the command's default meaning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowCommand {
    /// Split the active window; axis 1 is columns, 2 rows.
    Split { axis: u8, size: usize, before: bool },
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
    /// Exchange the current tile with its directional neighbour.
    ///
    /// ```
    /// use reovim_plugin_vim::window_command::WindowCommand;
    /// let _left = WindowCommand::Swap { direction: "left" };
    /// ```
    Swap { direction: &'static str },
    /// Grow or shrink allocated cells along one axis.
    Resize { axis: u8, amount: i64 },
    /// Set allocated cells. Size zero requests the maximum.
    Fit { axis: u8, size: usize },
    /// Maximize both axes, or equalize the tab if already maximal.
    ///
    /// ```
    /// use reovim_client_api::{NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Effect, Key, Vim, keyed};
    /// use reovim_plugin_vim::window_command::WindowCommand;
    /// let mut vim = Vim::default();
    /// vim.enter_window_mode();
    /// let press = Press { key: 0, when: 0, source: NONE };
    /// let m = keyed(Key::Char('m'), origin::TYPED, &press);
    /// let maximize = Effect::Window(WindowCommand::MaximizeOrEqualize);
    /// assert_eq!(vim.key(m), maximize);
    /// ```
    MaximizeOrEqualize,
    /// Equalize the active tab's layout.
    Equalize,
}

impl WindowCommand {
    /// Decode a window mode key for execution or a passive hint.
    ///
    /// ```
    /// use reovim_plugin_vim::{Key, window_command::WindowCommand};
    /// assert_eq!(WindowCommand::in_mode(Key::Char('o')),
    ///            Some(WindowCommand::Only(0)));
    /// ```
    #[must_use]
    pub fn in_mode(key: Key) -> Option<Self> {
        Some(match key {
            Key::Char('|' | '-') => Self::Split {
                axis: if key == Key::Char('|') { 1 } else { 2 },
                before: false,
                size: 0,
            },
            Key::Char(c) if c.is_ascii_uppercase() => {
                Self::Swap { direction: direction(c)? }
            }
            Key::Char('m') => Self::MaximizeOrEqualize,
            Key::Char('h' | 'j' | 'k' | 'l' | 'c' | 'o' | '=') => {
                return Self::of(key, 0);
            }
            _ => return None,
        })
    }

    fn of(key: Key, count: usize) -> Option<Self> {
        let amount = i64::try_from(count.max(1)).unwrap_or(i64::MAX);
        Some(match key {
            Key::Char('s') => {
                Self::Split { axis: 2, size: count, before: true }
            }
            Key::Char('v') => {
                Self::Split { axis: 1, size: count, before: true }
            }
            Key::Char('c') => Self::Close { index: count, quit: false },
            Key::Char('q') => Self::Close { index: count, quit: true },
            Key::Char('o') => Self::Only(count),
            Key::Char('w' | 'W') | Key::Ctrl('w') => {
                Self::Cycle { backward: key == Key::Char('W'), index: count }
            }
            Key::Char(c @ ('h' | 'j' | 'k' | 'l')) => {
                Self::Focus { direction: direction(c)?, count }
            }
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

const fn direction(c: char) -> Option<&'static str> {
    Some(match c.to_ascii_lowercase() {
        'h' => "left",
        'j' => "down",
        'k' => "up",
        'l' => "right",
        _ => return None,
    })
}

impl Vim {
    pub(super) fn quick_focus(&self, key: Key) -> Option<WindowCommand> {
        let Key::Ctrl(c) = key else { return None };
        // A register line end decodes to Ctrl-j, even in a linewise yank.
        if c == 'j' && self.taken.as_ref()?.origin != crate::origin::TYPED {
            return None;
        }
        Some(WindowCommand::Focus { direction: direction(c)?, count: 1 })
    }

    /// Enter persistent window navigation from Normal.
    ///
    /// ```
    /// use reovim_plugin_vim::{Mode, Vim};
    /// let mut vim = Vim::default();
    /// vim.enter_window_mode();
    /// assert_eq!(vim.mode(), Mode::Window);
    /// ```
    pub const fn enter_window_mode(&mut self) -> Effect {
        if matches!(self.mode, Mode::Normal) {
            self.mode = Mode::Window;
            return Effect::Moved;
        }
        Effect::Nothing
    }

    pub(super) fn window_key(&mut self, key: Key) -> Effect {
        match key {
            Key::Esc => {
                self.mode = Mode::Normal;
                Effect::Moved
            }
            Key::Alt(c) => {
                self.let_alt_go(c);
                Effect::Nothing
            }
            _ => WindowCommand::in_mode(key)
                .map_or(Effect::Nothing, Effect::Window),
        }
    }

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
