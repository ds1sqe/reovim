//! How a file reads in a notice: its path from the mirror's root and from
//! where the editor stands, read once and kept so a save that starts or
//! fails in a frame asks the tree for nothing.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_fs_api::climb::{climbed, parent};
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::{cell, ops, walk::ROOT};

use crate::Editor;
use crate::saves::Content;

/// How a write's file is named in a notice, read before the write can
/// fail: the line for a refusal is made in a frame.
#[derive(Clone, Default)]
pub struct Named {
    /// From where the editor stands, for the changed-file, read-only and
    /// directory notices.
    pub relative: Option<String>,
    /// From the mirror's root, for the notices of a copy left behind.
    pub absolute: Option<String>,
}

/// The names kept for the directory the editor stands in; moving it
/// empties them, as the relative form depends on it.
#[derive(Default)]
pub struct NameCache {
    cwd: Option<Rd>,
    by_source: BTreeMap<Rd, Named>,
}

impl NameCache {
    /// The kept names, emptied first when `cwd` moved.
    fn at(&mut self, cwd: Option<Rd>) -> &mut BTreeMap<Rd, Named> {
        if self.cwd != cwd {
            *self = Self { cwd, by_source: BTreeMap::new() };
        }
        &mut self.by_source
    }
}

impl Editor {
    /// The names of the file `target` or `content` writes, as a notice
    /// shows them. A name the tree cannot give stays unset. Kept names
    /// are used first, so a frame that starts a write asks nothing.
    pub(crate) fn named(
        &self,
        ctx: &dyn Calls,
        target: Option<Rd>,
        content: Content,
    ) -> Named {
        let source = match (target, content) {
            (Some(rd), _) | (None, Content::Bytes(rd)) => Some(rd),
            (None, Content::New(_) | Content::Partial(_)) => None,
            (None, Content::Buffer(rd)) => {
                // A mounted view writes the file below it.
                match self.mounted_file(rd) {
                    Some((_, view)) => Some(view.source),
                    None => super::draft_source(ctx, rd).ok().flatten(),
                }
            }
        };
        let kept = source.and_then(|rd| {
            let mut cache = self.source_names.borrow_mut();
            cache.at(self.cwd.get()).get(&rd).cloned()
        });
        kept.unwrap_or_else(|| self.remember_names(ctx, source))
    }

    /// Read the names of every listed file again once `:cd` has moved what
    /// the relative form is read from; a command that moved nothing costs
    /// no read. Every write that starts later,
    /// in a frame or not, finds its names kept.
    pub(crate) fn refresh_names(&self, ctx: &dyn Calls) {
        let cwd = self.cwd.get();
        if self.source_names.borrow().cwd == cwd {
            return;
        }
        self.source_names.borrow_mut().at(cwd);
        let Some(current) = self.vim.borrow().buffer() else { return };
        for (_, source) in
            self.file_drafts(ctx, Some(current)).unwrap_or_default()
        {
            self.remember_names(ctx, source);
        }
    }

    /// Read the names of `source` now and keep them.
    pub(crate) fn remember_names(
        &self,
        ctx: &dyn Calls,
        source: Option<Rd>,
    ) -> Named {
        let Some(rd) = source else { return Named::default() };
        let name = |relative| self.where_source(ctx, relative, source, None);
        let (relative, absolute) = (name(true), name(false));
        // What a frame or a silent server could not say is asked again.
        let known = relative.is_ok() && absolute.is_ok();
        let named = Named {
            relative: relative.ok().flatten(),
            absolute: absolute.ok().flatten(),
        };
        if !known {
            return named;
        }
        let mut cache = self.source_names.borrow_mut();
        cache.at(self.cwd.get()).insert(rd, named.clone());
        named
    }
}

impl Editor {
    /// The file the Buffer is over as a path of the person's:
    /// absolute under the mirror's root, or from where the editor
    /// stands under `relative`, where that name typed back is the same
    /// file, else absolute as well. `None` for a Buffer over nothing.
    pub(crate) fn wherever(
        &self,
        ctx: &dyn Calls,
        relative: bool,
    ) -> Result<Option<String>, Error> {
        self.where_source(
            ctx,
            relative,
            self.vim.borrow().source(),
            self.stay()?.name.as_deref(),
        )
    }

    pub(crate) fn where_source(
        &self,
        ctx: &dyn Calls,
        relative: bool,
        source: Option<Rd>,
        name: Option<&str>,
    ) -> Result<Option<String>, Error> {
        let (root, cwd) =
            (self.root.get().unwrap_or(ROOT), self.cwd.get().unwrap_or(ROOT));
        let root = ops::where_is(ctx, root)?;
        let under = |rd| -> Result<String, Error> {
            let at = ops::where_is(ctx, rd)?;
            let rest = at.strip_prefix(&root).unwrap_or(&at);
            Ok(rooted(rest.trim_start_matches('/')))
        };
        let path = match (source, name) {
            (Some(source), _) => under(source)?,
            (None, Some(name)) => rooted(name),
            (None, None) => return Ok(None),
        };
        if !relative {
            return Ok(Some(path));
        }
        let near = from_dir(&under(cwd)?, &path);
        let reaches = climbs_back(ctx, cwd, &near).unwrap_or(false);
        Ok(Some(if reaches { near } else { path }))
    }
}

/// `path`, which is under the mirror's own root, as a path of the
/// person's: the leading `/` that says to read it from there and not
/// from where the editor stands.
pub fn rooted(path: &str) -> String {
    format!("/{path}")
}

/// Whether the `..`s `near` starts with lead to the same directory when a
/// person types them: a linked one is left for the one above where it
/// leads, which its name in the tree does not say.
fn climbs_back(ctx: &dyn Calls, cwd: Rd, near: &str) -> Result<bool, Error> {
    let ups = near.split('/').take_while(|part| *part == "..").count();
    let up = "../".repeat(ups);
    let (typed, _) = climbed(ctx, cwd, &up, parent)?;
    Ok(typed == cell::resolve(ctx, cwd, &up)?)
}

/// `path` from `dir`, both names under the mirror's root: the names
/// they do not share, and `..` for each of `dir`'s that is left.
fn from_dir(dir: &str, path: &str) -> String {
    let split = |at: &str| -> Vec<String> {
        at.split('/')
            .filter(|part| !part.is_empty())
            .map(String::from)
            .collect()
    };
    let (dir, path) = (split(dir), split(path));
    let same = dir.iter().zip(&path).take_while(|(a, b)| a == b).count();
    let mut out: Vec<&str> = alloc::vec![".."; dir.len() - same];
    out.extend(path[same..].iter().map(String::as_str));
    out.join("/")
}
