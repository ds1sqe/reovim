//! Commands that a person asked for may wait for a silent server. Keys
//! and frames may not.

use alloc::boxed::Box;
use core::cell::{Cell, OnceCell};

use reovim_plugin_vim::Effect;

use crate::{Editor, Quit};

#[derive(Default)]
pub struct Commanded {
    runs: Cell<bool>,
    told: OnceCell<Box<dyn Fn(bool)>>,
}

impl Commanded {
    /// Whether anyone is told of commands: the host of an attached editor.
    pub fn attached(&self) -> bool {
        self.told.get().is_some()
    }
}

/// Whether the Ex command `name` is worth a wait for the server. A quit
/// is not, nor what is all done here, nor a key `bound` to a window split.
pub fn needs_server(name: &str, bound: bool) -> bool {
    let split = matches!(name, "split" | "vsplit" | "new" | "vnew" | "tabnew");
    !(bound && split
        || matches!(
            name,
            "quit"
                | "qall"
                | "cquit"
                | "substitute"
                | "delete"
                | "global"
                | "vglobal"
                | "nohlsearch"
                | "set"
                | "options"
                | "colorscheme"
                | "bind"
                | "messages"
                | "jumps"
                | "cancel"
                | "point"
                | "search"
                | "close"
                | "hide"
                | "only"
                | "tabclose"
                | "tabonly"
                | "tabnext"
                | "tabprevious"
                | "tabmove"
                | "WindowMode"
        ))
}

impl Editor {
    /// Tell `told` where a command begins and where it ends.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// editor.on_command(|runs| assert!(runs || !runs));
    /// ```
    pub fn on_command(&self, told: impl Fn(bool) + 'static) {
        let _ = self.commanded.told.set(Box::new(told));
    }

    /// `run` as a part of the command that a person asked for.
    pub(crate) fn commanded<T>(&self, run: impl FnOnce() -> T) -> T {
        if self.commanded.runs.replace(true) {
            return run();
        }
        let told = self.commanded.told.get();
        let tell = |runs| told.map_or((), |told| told(runs));
        tell(true);
        let done = run();
        tell(false);
        self.commanded.runs.set(false);
        done
    }

    /// Whether `effect` is a command, and none runs yet.
    pub(crate) const fn commands(&self, effect: &Effect) -> bool {
        !self.commanded.runs.get()
            && matches!(
                effect,
                Effect::Save(_)
                    | Effect::SaveAs(..)
                    | Effect::SaveAll(_)
                    | Effect::WriteQuit { .. }
                    | Effect::Quit(Quit::Write | Quit::WriteAll(_))
                    | Effect::Switch(_)
                    | Effect::Close(..)
                    | Effect::Explore(_)
                    | Effect::Open(_)
                    | Effect::Reload(_)
                    | Effect::FileAtCursor
                    | Effect::Goto(_)
            )
    }
}
