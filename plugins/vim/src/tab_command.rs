//! Tab intents decoded by Vim and performed through Client tab resources.

use alloc::string::String;

/// A tab operation; Ex addresses retain their text until the host has tabs.
///
/// ```
/// use reovim_plugin_vim::tab_command::TabCommand;
/// let next = TabCommand::Cycle { backward: false, count: 0 };
/// assert!(matches!(next, TabCommand::Cycle { count: 0, .. }));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabCommand {
    /// `gt` selects an absolute count; `gT` steps backward by the count.
    Cycle { backward: bool, count: usize },
    /// Open a tab after the addressed tab; an empty path makes a Buffer.
    New { address: String, path: String },
    /// Close the addressed tab, retaining its Buffers.
    Close { address: String, target: String },
    /// Retain the addressed tab and its layout.
    Only { address: String, target: String },
    /// Select the addressed absolute tab, or cycle forward without a count.
    Next { address: String, count: String },
    /// Step backward by a count, wrapping at the first tab.
    Previous { address: String, count: String },
    /// Move after the addressed position, or to the end without an address.
    Move { address: String, target: String },
}
