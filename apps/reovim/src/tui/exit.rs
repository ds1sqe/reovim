//! The terminal owner decides whether to keep serving attached editors.

use super::{
    Calls, Editor, Error, Fail, Fault, Host, Links, RefCell, Write, cell, ops,
    report_exit, term,
};

// The embedded server runs on this thread. A lookup of a peer's
// state pumps its requests through Local::pause, including the reads
// that advance a paged write. Recheck all peers after any wait.
fn wait_for_writes(host: &Host, links: &RefCell<Links>) {
    loop {
        let clients = links.borrow_mut().closing_editors();
        if !clients.iter().any(|&client| writing(&host.own(), client))
            && !links.borrow().recheck_editors()
        {
            return;
        }
        host.poll_owned();
        host.serve();
    }
}

fn writing(ctx: &dyn Calls, client: reovim_client::Rd) -> bool {
    use reovim_client_api::saving;
    let state = cell::resolve(ctx, client, "self/vim/saving")
        .and_then(|rd| ops::bytes(ctx, rd))
        .and_then(|bytes| reovim_sdk::decode::<saving::State>(&bytes));
    match state {
        Ok(state) => state.phase == "running",
        Err(Error::Busy) => true,
        Err(_) => false,
    }
}

/// A forced exit cannot wait for peer replies. Dropping producers
/// abandons unfinished stages. Main waits for sealed installations
/// and cleanup after the terminal has been restored.
pub fn finish_terminal(
    served: &Host,
    editor: &Editor,
    links: Option<&RefCell<Links>>,
    result: Result<u8, Fail>,
    leave: impl FnOnce() -> Result<(), reovim_host::Error>,
    terminal: &mut dyn Write,
) -> Result<u8, Fail> {
    if result.is_ok()
        && !editor.forced_exit()
        && let Some(links) = links
    {
        wait_for_writes(served, links);
    }
    let _ = leave();
    if term::stopped() {
        return Err(Fail::Signal);
    }
    if links.is_none()
        && let Some(message) = editor.take_exit_warning()
    {
        report_exit(&served.own(), &message, terminal);
    }
    let mut wire = served.wire();
    if !wire.server_lost() {
        return result;
    }
    let Some(op) = wire.take_broken_reply() else {
        return Err(Fault::Carrier.into());
    };
    Err(Fail::Typed(1, format!("{op}: invalid server reply, link gone")))
}
