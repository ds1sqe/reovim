//! Where the files named at start-up are to open.

use reovim_client::{Calls, Error};
use reovim_client_api::reference::find;
use reovim_plugin_vim_host::Editor;
use reovim_sdk::cell;
use reovim_sdk::walk::ROOT;

/// Cut each file's name at its place, which is the view's to read, never
/// this binary's. Answers the first one; the others wait in the editor.
pub(super) fn places<'a>(
    ctx: &dyn Calls,
    editor: &Editor,
    files: &mut [(&'a str, &'a str)],
) -> Result<&'a str, Error> {
    let mut first = "";
    for (at, (_, file)) in files.iter_mut().enumerate() {
        let (path, place) = located(ctx, file);
        *file = path;
        if at == 0 {
            first = place;
        } else if !place.is_empty() {
            let path = format!("/module/fs/root/{path}");
            editor.open_at(cell::resolve(ctx, ROOT, &path)?, place);
        }
    }
    Ok(first)
}

/// `FILE[:LOCATOR]` as the editor opens it, by [`find`]. A name no file
/// holds either way is whole, and is the new file it asks for.
///
/// The rest is handed on unread: which locators mean anything is the
/// view's, and a new domain adds a view, never a line here.
pub(super) fn located<'a>(
    ctx: &dyn Calls,
    file: &'a str,
) -> (&'a str, &'a str) {
    let there = |name: &'a str| {
        let path = format!("/module/fs/root/{name}");
        Ok::<_, Error>(cell::resolve(ctx, ROOT, &path).ok().map(|_| name))
    };
    find(file, there).ok().flatten().unwrap_or((file, ""))
}
