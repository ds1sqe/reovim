//! Release window bindings before retiring a file draft.

use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::{
    open,
    windows::{tabs, windows},
};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{cell, ops, walk::ROOT};

use crate::{Editor, Listed, replacement};

impl Editor {
    pub(super) fn delete_source(
        &self,
        ctx: &dyn Calls,
        original: Rd,
        view: Rd,
        mut list: Vec<Listed>,
        command: &str,
    ) -> Result<(), Error> {
        list.retain(|item| item.draft != original);
        let current = self.stay()?.draft;
        let previous = self.discard_detached.replace(true);
        let result = self.release_draft_windows(ctx, view, &list, command);
        self.discard_detached.set(previous);
        if !result? {
            return Ok(());
        }
        if current != view && current != original {
            return self.retire_source(ctx, original);
        }
        let source = crate::draft_source(ctx, current)?;
        self.close_current(ctx, current, source, &list)?;
        let queued = &self.stay()?.discard_on_show;
        if queued.get().is_some() {
            queued.set(Some(crate::Discard::Source(original)));
        }
        Ok(())
    }

    // Only the view can authorize restoration. Never discard again using
    // the original draft refreshed with a possible peer revision.
    pub(super) fn retire_source(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let source = crate::draft_source(ctx, rd)?;
        crate::closed_draft(self.close_draft(ctx, rd))?;
        self.vim.borrow_mut().forgot(rd, source);
        Ok(())
    }

    pub(super) fn release_draft_windows(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        list: &[Listed],
        command: &str,
    ) -> Result<bool, Error> {
        self.passing.set(true);
        let released = self.windows_call(ctx, |call| {
            release_displayed(self, ctx, call, draft, list, command)
        });
        self.passing.set(false);
        released
    }

    fn release_window(
        &self,
        ctx: &dyn Calls,
        call: &mut windows::Call<'_, &dyn Calls>,
        window: Rd,
        draft: Rd,
        list: &[Listed],
    ) -> Result<(), Error> {
        if crate::window_commands::ordered(ctx, call)?.as_slice() != [window] {
            return call.close(window);
        }
        let alternate =
            self.vim.borrow().window_alternate(window).ok().flatten().filter(
                |source| {
                    !list
                        .iter()
                        .any(|i| i.draft == draft && i.source == *source)
                },
            );
        let target = replacement(list, Some(draft), alternate)
            .filter(|item| item.draft != draft)
            .map(|item| item.draft);
        let target = match target {
            Some(target) => target,
            None => self.create_draft(ctx, "")?,
        };
        let ask = open::Ask {
            target,
            plugin: "vim".into(),
            name: String::new(),
            line: 0,
            locator: String::new(),
        };
        let result = call.show(windows::Show { window, ask });
        if result.is_err() && !list.iter().any(|item| item.draft == target) {
            self.close_draft(ctx, target)?;
        }
        result
    }
}

fn release_displayed(
    editor: &Editor,
    ctx: &dyn Calls,
    call: &mut windows::Call<'_, &dyn Calls>,
    draft: Rd,
    list: &[Listed],
    command: &str,
) -> Result<bool, Error> {
    let invoked = editor.stay()?.window;
    let Some(targets) = displayed_draft(editor, ctx, call, draft)? else {
        editor
            .fails(&alloc::format!("E516: No buffers were deleted: {command}"));
        return Ok(false);
    };
    let targets: Vec<_> =
        targets.into_iter().filter(|&(_, rd)| rd != invoked).collect();
    if targets.is_empty() {
        return Ok(true);
    }
    let before = call.current()?.tab;
    let manager = cell::resolve(ctx, ROOT, "/self/dev/tabs")?;
    let h = ctx.open(manager, Rights::READ | Rights::WRITE)?;
    let mut caller = ctx;
    let mut tabs = tabs::Call(&mut caller, h);
    let result = targets.into_iter().try_for_each(|(tab, rd)| {
        tabs.select(tab)?;
        editor.release_window(ctx, call, rd, draft, list)
    });
    let restored = tabs.select(before);
    let closed = ops::close(ctx, h);
    result.and(restored).and(closed).map(|()| true)
}

fn displayed_draft(
    editor: &Editor,
    ctx: &dyn Calls,
    call: &mut windows::Call<'_, &dyn Calls>,
    draft: Rd,
) -> Result<Option<Vec<(Rd, Rd)>>, Error> {
    let root = cell::resolve(ctx, ROOT, "/self/dev/windows")?;
    let mut targets = Vec::new();
    for window in ops::children(ctx, root)? {
        let info = call.inspect(window)?;
        let stays = editor.stays.borrow();
        if stays
            .get(&window)
            .is_some_and(|s| s.draft == draft && info.view != s.cells.view)
        {
            return Ok(None);
        }
        if info.over == draft {
            targets.push((info.tab, window));
        }
    }
    Ok(Some(targets))
}
