//! `..` in a name a person typed.
//!
//! The tree gives a linked directory the parent its name stands in; the
//! system goes above the directory the link leads to. The module that
//! owns the files is asked, so a name here is the file it is in a shell.
use alloc::format;
use alloc::string::String;

use reovim_fs_api::climb::{climbed, parent};
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::walk::ROOT;

use crate::Editor;

/// Why no `..` of `name` led anywhere, after the word for the command.
pub fn refusal(code: &str, name: &str, error: Error) -> String {
    let why = match error {
        Error::Invalid => "outside the server's directory:",
        Error::Denied => "permission denied:",
        Error::Busy => return format!("{code}: \"{name}\": Busy"),
        _ => "no directory before \"..\" in",
    };
    format!("{code}: {why} \"{name}\"")
}

impl Editor {
    /// Where a path of the person's starts and what is left of it: the
    /// mirror's own root for a leading `/`, where `:w /NAME` writes
    /// and not the tree's, else where the editor stands; from there
    /// above each `..`, so what is left has none.
    pub(super) fn from<'a>(
        &self,
        ctx: &dyn Calls,
        path: &'a str,
    ) -> Result<(Rd, &'a str), Error> {
        let (from, rest) = path.strip_prefix('/').map_or_else(
            || (self.cwd.get(), path),
            |rest| (self.root.get(), rest.trim_start_matches('/')),
        );
        climbed(ctx, from.unwrap_or(ROOT), rest, parent)
    }

    /// As [`Self::from`], saying after `code` why there is none.
    pub(super) fn start<'a>(
        &self,
        ctx: &dyn Calls,
        path: &'a str,
        code: &str,
    ) -> Option<(Rd, &'a str)> {
        self.from(ctx, path)
            .inspect_err(|error| self.fails(&refusal(code, path, *error)))
            .ok()
    }
}
