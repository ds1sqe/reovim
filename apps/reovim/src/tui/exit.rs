//! The terminal owner decides whether to keep serving attached editors.

use super::{
    Calls, Duration, Editor, Error, Fail, Fault, Host, Kernel, Links, RefCell,
    Write, cell, ops, report_exit, term,
};

/// The links that a bare editor serves, on the Kernel of its thread.
pub type Served<'a> = (&'a RefCell<Links>, &'a Kernel);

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

/// The line for the saves that failed and whose files have not landed
/// since. Whoever started the editor learns of them no other way. A
/// running one is awaited first. A signal or a Ctrl-C ends that wait
/// only for an editor on a server: main waits for the files of this
/// process anyway, and says nothing before.
fn after_save(
    host: &Host,
    editor: &Editor,
    mut links: Option<Served>,
) -> Option<String> {
    let remote = links.is_none();
    editor.finish_save(&host.own(), || {
        // Nobody serves the other editors from here on.
        if let Some((links, kernel)) = links.take() {
            links.borrow_mut().close(kernel);
        }
        std::thread::sleep(Duration::from_millis(5));
        host.poll_owned();
        // An editor on the same server may be asking for our state.
        let _ = host.wire().since();
        host.serve();
        !(remote && (term::stopped() || term::interrupted()))
    })
}

/// A forced exit cannot wait for peer replies. Dropping producers
/// abandons unfinished stages. Main waits for sealed installations
/// and cleanup after the terminal has been restored.
pub fn finish_terminal(
    served: &Host,
    editor: &Editor,
    links: Option<Served>,
    result: Result<u8, Fail>,
    leave: impl FnOnce() -> Result<(), reovim_host::Error>,
    terminal: &mut dyn Write,
) -> Result<u8, Fail> {
    if result.is_ok()
        && !editor.forced_exit()
        && let Some((links, _)) = links
    {
        wait_for_writes(served, links);
    }
    let _ = leave();
    let result = if term::stopped() { Err(Fail::Signal) } else { result };
    if !matches!(result, Err(Fail::Signal))
        && links.is_none()
        && let Some(message) = editor.take_exit_warning()
    {
        report_exit(&served.own(), &message, terminal);
    }
    if matches!(result, Ok(_) | Err(Fail::Signal))
        && let Some(line) = after_save(served, editor, links)
    {
        return Err(Fail::Typed(1, line));
    }
    let mut wire = served.wire();
    if matches!(result, Err(Fail::Signal)) || !wire.server_lost() {
        return result;
    }
    let Some(op) = wire.take_broken_reply() else {
        return Err(Fault::Carrier.into());
    };
    Err(Fail::Typed(1, format!("{op}: invalid server reply, link gone")))
}
