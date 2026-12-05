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
    pub(super) fn release_draft_windows(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        list: &[Listed],
        command: &str,
    ) -> Result<bool, Error> {
        self.windows_call(ctx, |call| {
            release_displayed(self, ctx, call, draft, list, command)
        })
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
            None => crate::drafted(ctx, None)?,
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
            crate::window_commands::close_fresh(ctx, target)?;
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
