//! Busy syntax reads yield a frame; the engine owns selection and continuation.

use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_plugin_vim::{TreeObject, TreeWant};
use reovim_sdk::ops;
use reovim_syntax_api::view;

use crate::Editor;

impl Editor {
    pub(super) fn tree_read(
        &self,
        ctx: &dyn Calls,
        want: &TreeWant,
    ) -> Result<(), Error> {
        let stay = self.stay()?;
        if stay.tree_busy.get() {
            return Ok(());
        }
        let result = self.tree_objects(ctx, want);
        if matches!(result, Err(Error::Busy)) {
            stay.tree_busy.set(true);
            return Ok(());
        }
        let result = self.tree_current(ctx).and(result);
        let effect = match result {
            Ok(objects) => {
                self.vim.borrow_mut().tree_found(want.epoch, Some(&objects))
            }
            Err(Error::Invalid | Error::Gone | Error::Unsupported) => {
                self.vim.borrow_mut().tree_found(want.epoch, None)
            }
            Err(error) => return self.tree_refused(ctx, error),
        };
        self.performed(ctx, effect)
    }

    pub(super) fn tree_changed(
        &self,
        ctx: &dyn Calls,
        draft: reovim_kernel_interface::Rd,
    ) -> Result<(), Error> {
        if self.stay()?.draft != draft
            || self.vim.borrow().tree_wants().is_none()
        {
            return Ok(());
        }
        self.tree_refused(ctx, Error::Stale)
    }

    fn tree_refused(&self, ctx: &dyn Calls, error: Error) -> Result<(), Error> {
        self.vim.borrow_mut().interrupted();
        self.clear_inputs(ctx)?;
        self.fails(match error {
            Error::Stale => "Syntax changed; command cancelled",
            Error::NoSpace => "Syntax query limit reached",
            _ => "Syntax query failed",
        });
        Ok(())
    }

    pub(super) fn tree_current(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let bytes = ops::whole(ctx, self.handle()?)?;
        if self.vim.borrow().text().as_bytes() == bytes {
            return Ok(());
        }
        self.reloaded(ctx)?;
        Err(Error::Stale)
    }

    fn tree_objects(
        &self,
        mut ctx: &dyn Calls,
        want: &TreeWant,
    ) -> Result<Vec<TreeObject>, Error> {
        let draft = self.vim.borrow().buffer().ok_or(Error::Gone)?;
        let rd = ops::lookup(ctx, draft, "syntax")?;
        let h = ctx.open(rd, Rights::READ)?;
        let result = if matches!(want.capture, "angle" | "tag") {
            tree_nodes(ctx, h, want)
        } else {
            view::Call(&mut ctx, h)
                .objects(view::Range {
                    from: want.from as u64,
                    to: want.to as u64,
                })
                .and_then(captures)
        };
        let _ = ops::close(ctx, h);
        result
    }
}

fn tree_nodes(
    mut ctx: &dyn Calls,
    h: reovim_kernel_interface::Handle,
    want: &TreeWant,
) -> Result<Vec<TreeObject>, Error> {
    if want.capture == "tag" && want.inside {
        return tag_inner(ctx, h, want);
    }
    let answer = view::Call(&mut ctx, h).node(want.at as u64)?;
    answer
        .items
        .into_iter()
        .filter(|node| {
            want.capture == "angle"
                || matches!(
                    node.kind.as_str(),
                    "element" | "script_element" | "style_element"
                )
        })
        .map(|node| object(node.at, node.len, "tag.outer".into()))
        .collect()
}

fn tag_inner(
    mut ctx: &dyn Calls,
    h: reovim_kernel_interface::Handle,
    want: &TreeWant,
) -> Result<Vec<TreeObject>, Error> {
    let start = view::Call(&mut ctx, h).node((want.from + 1) as u64)?;
    let end = view::Call(&mut ctx, h).node(want.to.saturating_sub(1) as u64)?;
    if start.generation != end.generation {
        return Err(Error::Stale);
    }
    let open = start.items.iter().find(|node| node.kind == "start_tag");
    let close = end.items.iter().find(|node| node.kind == "end_tag");
    open.zip(close)
        .map(|(open, close)| {
            let at = open.at.checked_add(open.len).ok_or(Error::Invalid)?;
            let len = close.at.checked_sub(at).ok_or(Error::Invalid)?;
            object(at, len, "tag.inner".into())
        })
        .into_iter()
        .collect()
}

fn object(at: u64, len: u64, kind: String) -> Result<TreeObject, Error> {
    let end = at.checked_add(len).ok_or(Error::Invalid)?;
    Ok(TreeObject {
        at: usize::try_from(at).map_err(|_| Error::Invalid)?,
        end: usize::try_from(end).map_err(|_| Error::Invalid)?,
        kind,
    })
}

fn captures(answer: view::Objects) -> Result<Vec<TreeObject>, Error> {
    answer
        .items
        .into_iter()
        .map(|item| object(item.at, item.len, item.kind))
        .collect()
}
