//! The terminal owner decides whether to keep serving attached editors.

use std::thread::sleep;

use reovim_kernel_interface::{Kind, Op};

use super::{
    Calls, Duration, Editor, Error, Fail, Host, Instant, Kernel, Links, ROOT,
    RefCell, Write, cell, ops, term, warned,
};

/// The links that a bare editor serves, on the Kernel of its thread.
pub type Served<'a> = (&'a RefCell<Links>, &'a Kernel);

/// How long a quit waits for a server that does not answer.
const LEAVE: Duration = Duration::from_secs(1);

/// After so many looks at the save, 5 ms apart, the wait for it shows.
const SLOW: u32 = 60;
const GONE: &str = "link gone, changes that were not saved are lost";
const LEFT: &str = "\
left during a wait for an answer. While the server lives it keeps every
finished change. Text not ended with Esc and keys typed during the wait
are lost.";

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
/// process anyway. If that takes long, `terminal` says what it is.
fn after_save(
    host: &Host,
    editor: &Editor,
    mut links: Option<Served>,
    terminal: &mut dyn Write,
) -> Option<String> {
    let remote = links.is_none();
    let name = editor.saving_name(&host.own()).unwrap_or_default();
    let mut turns = 0;
    editor.finish_save(&host.own(), || {
        // Nobody serves the other editors from here on.
        if let Some((links, kernel)) = links.take() {
            links.borrow_mut().close(kernel);
        }
        turns += 1;
        if turns == SLOW {
            let _ = writeln!(terminal, "reovim: still saving {name}");
        }
        sleep(Duration::from_millis(5));
        host.poll_owned();
        // An editor on the same server may be asking for our state.
        let _ = ops::since(&host.own(), 0);
        host.serve();
        let ends = || term::stopped() || term::interrupted();
        !(remote && (crate::remote::left() || ends()))
    })
}

/// Say that this Client quits. The server keeps the place of a link
/// that only dropped, for its Client to come back to.
fn say_quit(host: &Host) {
    let Ok(rd) = ops::lookup(&host.own(), ROOT, "self") else { return };
    let until = Instant::now() + LEAVE;
    let mut said = None;
    while Instant::now() < until && !term::stopped() {
        let mut wire = host.wire();
        if wire.server_lost()
            || said.is_some_and(|id| wire.take_completion(id).is_some())
        {
            return;
        }
        if said.is_none() {
            let gone = Op::Changed { rd, kind: Kind::Gone };
            said = wire.submit_owned(gone).ok();
        }
        wire.poll_owned();
        drop(wire);
        sleep(Duration::from_millis(1));
    }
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
        // A silent server would hold the log's line back for good.
        if served.silent() {
            let _ = writeln!(terminal, "reovim: {message}");
        } else {
            report_exit(&served.own(), &message, terminal);
        }
    }
    // `drive` ends with an error when the link is lost.
    let lost = served.wire().server_lost();
    let save = (lost || matches!(result, Ok(_) | Err(Fail::Signal)))
        .then(|| after_save(served, editor, links, terminal));
    if links.is_none() && !matches!(result, Err(Fail::Signal)) {
        say_quit(served);
    }
    let told: Vec<_> =
        save.flatten().into_iter().chain(ended(served)).collect();
    if told.is_empty() {
        return result;
    }
    Err(Fail::Typed(1, told.join("\nreovim: ")))
}

/// Why the link ended, when nobody asked for it.
fn ended(served: &Host) -> Option<String> {
    if crate::remote::left() {
        return Some(LEFT.to_string());
    }
    let mut wire = served.wire();
    if term::stopped() || !wire.server_lost() {
        return None;
    }
    let broken = wire.take_broken_reply();
    Some(broken.map_or_else(
        || GONE.to_string(),
        |op| format!("{op}: invalid server reply, link gone"),
    ))
}

pub fn report_exit(ctx: &dyn Calls, message: &str, terminal: &mut dyn Write) {
    if warned(ctx, message).is_err() {
        let _ = writeln!(terminal, "reovim: {message}");
    }
}
