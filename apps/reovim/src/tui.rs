//! `reovim tui [FILE]` over the link, and bare `reovim [FILE]` with
//! the server in the same process: the terminal loop, drawing in plain
//! ANSI. Keys go to the tui, the frame comes back.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::io::Write;
use std::rc::Rc;
use std::time::{Duration, Instant};

use reovim_client::dev::{self, Table, Want};
use reovim_client::present::Stage;
use reovim_client::{Calls, Clip, Error, Fault, Host};
use reovim_client_api::{BAR, Key, display};
use reovim_client_region::drafted;
use reovim_client_tui::{Frame, Step, Tui};
use reovim_host::{clipboard, term, wake};
use reovim_kernel_runtime::Kernel;
use reovim_plugin_vim_host::Editor;
use reovim_sdk::look;
use reovim_sdk::path::{split, under};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, ops};

use crate::Fail;
use crate::local::Local;
use crate::log::Sink;
use crate::remote::Remote;
use crate::server::{Links, boot};

/// What runs between keys: nothing over the link, the server's step in
/// the bare form.
type Serve<'a> = &'a mut dyn FnMut(bool) -> Result<Option<term::Event>, Fail>;

/// Which Plugin the binary makes for what a region is asked to show,
/// and the name it is loaded under at `/self`: Vim by name and for a
/// cell, the explorer by name and for a Container, the cli buffer by
/// name alone, no rd being of its shape. The names are the app's; the
/// tui knows none of them.
///
/// One `Editor` across every swap of the region (01.0): what a stay
/// keeps of Vim's state outlives it, and a second stay is a second
/// `Stay` over the one engine, not a fresh one.
fn table(vim: Rc<Editor>) -> Table {
    Box::new(move |want| {
        let made = match want {
            Want::Named("vim") | Want::Cell => ("vim", vim.booted()),
            Want::Named("explorer") | Want::Container => {
                ("explorer", reovim_plugin_explorer::boot())
            }
            Want::Named("cli") => ("cli", reovim_plugin_cli::boot()),
            Want::Named(_) => return None,
        };
        Some((String::from(made.0), made.1))
    })
}

/// The clipboard of the machine this binary runs on, which is the one
/// the person sits at: the host's tool behind two closures, the only
/// std in the path from it to `/self/dev/clipboard`.
fn clip() -> Clip {
    Clip::new(
        Box::new(|| clipboard::read().map_err(mapped)),
        Box::new(|bytes| clipboard::write(bytes).map_err(mapped)),
    )
}

/// Host failures as the tree's: no tool is `Unsupported`, a tool that
/// failed is `Busy`.
const fn mapped(error: reovim_host::Error) -> Error {
    match error {
        reovim_host::Error::NotFound | reovim_host::Error::Exists => {
            Error::Invalid
        }
        reovim_host::Error::Denied => Error::Denied,
        reovim_host::Error::Io => Error::Busy,
        reovim_host::Error::Unsupported => Error::Unsupported,
    }
}

/// `reovim tui`: a Client over the link, named so a cut link can be
/// taken up again.
pub fn remote(
    socket: &str,
    line: Option<usize>,
    files: &[String],
) -> Result<u8, Fail> {
    if std::env::var("REOVIM_PERF_FRAME_TRACE").as_deref() == Ok("1") {
        return Err(Fail::Cli("frame trace requires the bare editor".into()));
    }
    let credential = format!("tui:{}", std::process::id()).into_bytes();
    let client = Remote::client(socket, credential, None)?;
    run(crate::client::loaded(client)?, line, ("", files), None, &mut |_| {
        Ok(None)
    })
}

/// Bare `reovim`: the server on this thread over `/`, listening at
/// `socket` and served between keys, so a cli or another tui reaches
/// this editor.
pub fn bare(
    socket: &str,
    log: Option<&str>,
    sys: &[(String, String)],
    line: Option<usize>,
    files: &[String],
) -> Result<u8, Fail> {
    let (kernel, _modules) = boot("/", sys)?;
    // Before the terminal is taken: the hook `enter` installs wraps
    // this one, so a panic gives the terminal back, then says where
    // the core went.
    crate::dump::watch(&kernel);
    let (notifier, waiting) = wake::pair()?;
    let links = Rc::new(RefCell::new(Links::listen(
        socket,
        Some(notifier.clone()),
        &kernel,
    )?));
    let mut sink = log.map(|path| Sink::open(&kernel, path)).transpose()?;
    let dir = under("", &reovim_host::dirs::work()?);
    let files: Vec<String> =
        files.iter().map(|file| under(&dir, file)).collect();
    let client = Local::client(&kernel, Some(&links))?;
    let loaded = crate::client::loaded(client)?;
    let host = &loaded.host;
    // The terminal is the editor's, so where it listens is said in the
    // log the `server` form prints on stderr.
    let entry = cell::resolve(&host.own(), ROOT, "/sys/log")?;
    ops::put(&host.own(), entry, format!("listen {socket}").into_bytes())?;
    run(loaded, line, (&dir, &files), Some(&waiting), &mut |admit| {
        serve_bare(&links, &kernel, &notifier, &mut sink, admit)
    })
}

fn serve_bare(
    links: &RefCell<Links>,
    kernel: &Kernel,
    notifier: &wake::Sender,
    sink: &mut Option<Sink>,
    admit: bool,
) -> Result<Option<term::Event>, Fail> {
    let input = serve_bare_to(
        links,
        kernel,
        Instant::now() + crate::server::REMOTE_BUDGET,
        || terminal_input(admit, 0, None),
    )?;
    if input.is_some() {
        return Ok(input);
    }
    if links.borrow_mut().has_message() {
        notifier.notify()?;
    }
    sink.as_mut().map_or(Ok(()), Sink::step)?;
    Ok(input)
}

fn serve_bare_to(
    links: &RefCell<Links>,
    kernel: &Kernel,
    deadline: Instant,
    mut input: impl FnMut() -> Result<Option<term::Event>, reovim_host::Error>,
) -> Result<Option<term::Event>, Fail> {
    if let Some(input) = input()? {
        return Ok(Some(input));
    }
    kernel.poll_workers(1);
    for served in 0..crate::server::REMOTE_BATCH {
        if !links.borrow_mut().has_message() {
            return Ok(None);
        }
        if served != 0
            && let Some(input) = input()?
        {
            return Ok(Some(input));
        }
        if Instant::now() >= deadline {
            break;
        }
        links.borrow_mut().step(kernel, Some(Duration::ZERO));
    }
    Ok(None)
}

/// The loop in the host's terminal mode, left on every exit, a fault
/// printed after; the exit code the tui asked for.
fn run(
    loaded: crate::client::Loaded,
    line: Option<usize>,
    (dir, files): (&str, &[String]),
    waiting: Option<&wake::Receiver>,
    serve: Serve,
) -> Result<u8, Fail> {
    let host = loaded.host;
    host.bind_jobs(Box::new(|name, input| {
        if name != "fipe" {
            return Err(Error::Unsupported);
        }
        crate::jobs::start(reovim_plugin_fipe::analysis::check, input)
    }))?;
    let mut producer = reovim_plugin_fipe::analysis::producer();
    producer.snapshots = &[reovim_plugin_diagnostics::SnapshotSource {
        name: "fipe.run",
        root: "/self/notebook",
    }];
    let diagnostics =
        reovim_plugin_diagnostics::Diagnostics::new(vec![producer]);
    let service = diagnostics.booted();
    let diagnostic_module =
        host.load("diagnostics", service.module, service.drivers)?;
    let fipe = reovim_plugin_fipe::Fipe::new();
    let booted = fipe.booted();
    let fipe_module = host.load("fipe", booted.module, booted.drivers)?;
    let init = captured_config(&host.own())?;
    let editor = init.map_or_else(Editor::new, Editor::with_init);
    let line = line.map(|line| u64::try_from(line).unwrap_or(u64::MAX));
    // The one place a name is split: what comes off the first file is
    // the view's to read, never this binary's.
    let mut names: Vec<&str> = files.iter().map(String::as_str).collect();
    let mut locator = "";
    if let Some(first) = names.first_mut() {
        (*first, locator) = located(&host.own(), first);
    }
    let dev = dev::boot(
        &host,
        table(editor.clone()),
        clip(),
        dir,
        names.first().copied(),
        line,
        locator,
    )?;
    drafts(&host.own(), &names)?;
    for (name, plugin) in [
        ("statusline", reovim_plugin_statusline::boot()),
        ("bufferline", reovim_plugin_bufferline::boot()),
        ("minibuffer", reovim_plugin_minibuffer::boot()),
        ("picker", reovim_plugin_picker::boot()),
        ("whichkey", reovim_plugin_whichkey::boot()),
        ("notifications", reovim_plugin_notifications::boot()),
    ] {
        host.load(name, plugin.module, plugin.drivers)?;
    }
    // The tui takes the Host; what answers a remote holds it too.
    let served = host.clone();
    let mut tui = Tui::open(host, dev)?;
    term::enter()?;
    let result = drive(
        &mut tui,
        serve,
        &served,
        &editor,
        &Services {
            diagnostics,
            diagnostic_module,
            fipe,
            fipe_module,
            notebook: loaded.notebook,
            notebook_module: loaded.notebook_module,
        },
        waiting,
    );
    let _ = term::leave();
    result
}

/// Every name in `files` opened as a draft, in the order given, through
/// [`drafted`]: `dev::boot`'s ask is the first, already read into
/// `windows/0/ask`'s target, so its own open here answers that same
/// draft and costs no new one, which is why it stands as draft `0`. A
/// name not on disk, or a source `open` refuses (a directory), is
/// skipped; from the second name on, that is said in `/sys/log`. The
/// first is not said: not on disk it is the new file the ask already
/// names, and a directory is the explorer's, `table` answering it a
/// `Want::Container`.
///
/// The first name having no room in the Buffers is the one refusal
/// this stops at: it is the name the region was opened on, so nothing
/// opens at all, and [`Fail::Big`] names that file, where `no space`
/// alone names none. A later name that is too big is skipped and
/// said, as any other the open refuses.
fn drafts(ctx: &dyn Calls, files: &[&str]) -> Result<(), Fail> {
    for (index, file) in files.iter().enumerate() {
        let path = format!("/module/fs/root/{file}");
        let opened = cell::resolve(ctx, ROOT, &path)
            .and_then(|source| drafted(ctx, Some(source)));
        let Err(error) = opened else { continue };
        if index == 0 && error == Error::NoSpace {
            return Err(Fail::Big(String::from(*file)));
        }
        if index > 0 {
            warned(ctx, &format!("open {file}: {}", Fault::Kernel(error)))?;
        }
    }
    Ok(())
}

/// Capture the config directory's startup file before any Plugin starts.
fn captured_config(ctx: &dyn Calls) -> Result<Option<String>, Error> {
    let Ok(directory) = reovim_host::dirs::config() else { return Ok(None) };
    let path = format!("{directory}/reovim/init");
    match captured(&path) {
        Ok(text) => Ok(text),
        Err(cause) => {
            warned(ctx, &format!("init: {path}: {cause}"))?;
            Ok(None)
        }
    }
}

/// One read to EOF, decoded whole before the caller can run any line.
fn captured(path: &str) -> Result<Option<String>, &'static str> {
    let bytes = match reovim_host::fs::read_all(path) {
        Ok(bytes) => bytes,
        Err(reovim_host::Error::NotFound) => return Ok(None),
        Err(_) => return Err("unreadable"),
    };
    String::from_utf8(bytes).map(Some).map_err(|_| "not UTF-8")
}

/// `FILE[:LOCATOR]` as the editor opens it: the whole name while a
/// file of it is there, so `a:b` on disk opens `a:b`, else the path
/// [`split`] names while a file of *that* is there, and the rest with
/// it. A name no file holds either way is whole, and is the new file
/// it asks for.
///
/// The rest is handed on unread: which locators mean anything is the
/// view's, not this binary's, and a new domain adds a view, never a
/// line here.
fn located<'a>(ctx: &dyn Calls, file: &'a str) -> (&'a str, &'a str) {
    let there = |name: &str| {
        cell::resolve(ctx, ROOT, &format!("/module/fs/root/{name}")).is_ok()
    };
    if there(file) {
        return (file, "");
    }
    match split(file) {
        (path, Some(locator)) if there(path) => (path, locator),
        _ => (file, ""),
    }
}

/// A startup failure in the shared diagnostic stream.
fn warned(ctx: &dyn Calls, text: &str) -> Result<(), Error> {
    let entry = cell::resolve(ctx, ROOT, "/sys/log")?;
    ops::put(ctx, entry, format!("<4>{text}").into_bytes()).map(|_| ())
}

struct Services {
    diagnostics: Rc<reovim_plugin_diagnostics::Diagnostics>,
    diagnostic_module: reovim_kernel_interface::ModuleId,
    fipe: Rc<reovim_plugin_fipe::Fipe>,
    fipe_module: reovim_kernel_interface::ModuleId,
    notebook: Rc<reovim_plugin_notebook::Notebook>,
    notebook_module: reovim_kernel_interface::ModuleId,
}

fn drive(
    tui: &mut Tui,
    serve: Serve,
    host: &Host,
    editor: &Editor,
    services: &Services,
    waiting: Option<&wake::Receiver>,
) -> Result<u8, Fail> {
    // The shape the terminal was last told of: it is told again only
    // when the Plugin has changed it.
    let mut shape = None;
    let mode = std::env::var("REOVIM_PERF_PROBES").ok();
    let probes = matches!(mode.as_deref(), None | Some("all" | "present"));
    let trace = crate::frame_trace::Trace::open(host, tui)?;
    let mut fault = None;
    let mut drawn = draw(tui, &mut shape, host, probes, trace, fault.as_ref())?;
    let mut idle = Instant::now();
    let mut diagnostic_error = None;
    loop {
        let next_fault = host.poll_owned();
        let fault_changed = next_fault != fault;
        fault = next_fault;
        let admit = editor.input_room();
        let event = serve(admit)?;
        let event = if event.is_some() {
            event
        } else {
            checks(
                &services.diagnostics,
                &host.calls(services.diagnostic_module),
                &mut diagnostic_error,
            )?;
            execution_event(tui, host, editor, services, waiting)?
        };
        let event = if !admit && term::size()? != drawn {
            Some(term::Event::Resize)
        } else {
            event
        };
        let key = matches!(event, Some(term::Event::Key(_)));
        let admitted = (key && probes).then(Instant::now);
        let quiet = event.is_none();
        if !quiet {
            idle = Instant::now();
        }
        let step = match event {
            Some(term::Event::Key(key)) => tui.key(map(key)),
            // A resize is a reason to draw: `draw` reads the terminal
            // again, so the frame the Plugin makes is the new shape's.
            Some(term::Event::Resize) => {
                shape = None;
                Ok(Step::Changed)
            }
            None if term::stopped() => return Err(Fail::Signal),
            None => tui.tick(),
        };
        let step = match step {
            Ok(step) => step,
            Err(error) => {
                observed_input(host, key, admitted, true);
                return Err(error.into());
            }
        };
        // The step's own `Since` brought over what a remote asked of
        // this Client; it is answered here, at the one depth where
        // nothing of the Client's own is on the stack.
        host.serve();
        let step = match step {
            Step::Same if fault_changed => Step::Changed,
            step => step,
        };
        match step {
            Step::Same if key => host.unpresented(false),
            Step::Same => {}
            Step::Changed => {
                let result =
                    draw(tui, &mut shape, host, probes, trace, fault.as_ref());
                observed_input(host, key, admitted, result.is_err());
                drawn = result?;
            }
            Step::Quit(code) => {
                host.unpresented(true);
                return Ok(code);
            }
        }
        if quiet {
            prepare_idle(editor, &host.own(), idle.elapsed());
        }
    }
}

fn checks(
    service: &reovim_plugin_diagnostics::Diagnostics,
    ctx: &dyn Calls,
    previous: &mut Option<Error>,
) -> Result<(), Fail> {
    let failure = service.tick(ctx, reovim_host::clock::monotonic()).err();
    if failure == *previous {
        return Ok(());
    }
    *previous = failure;
    if let Some(error) = failure {
        warned(ctx, &format!("diagnostics: {error:?}"))?;
    }
    Ok(())
}

fn elapsed(at: Instant) -> u64 {
    u64::try_from(at.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

fn observed_input(
    host: &Host,
    key: bool,
    start: Option<Instant>,
    failed: bool,
) {
    if key {
        observed(host, Stage::Input, start, failed);
    }
}

fn observed(host: &Host, stage: Stage, start: Option<Instant>, failed: bool) {
    if let Some(start) = start {
        host.observe_presentation(stage, Some(elapsed(start)), failed);
    }
}

fn prepare_idle(editor: &Editor, ctx: &dyn Calls, idle: Duration) {
    if idle >= Duration::from_millis(100) {
        editor.prepare(ctx);
    }
}

/// The whole frame: text rows, the status row inverted, the cursor
/// hidden while it is drawn, placed after and given its shape when
/// that is not the shape `shape` says the terminal already has.
fn draw(
    tui: &mut Tui,
    shape: &mut Option<u64>,
    host: &Host,
    probes: bool,
    trace: Option<crate::frame_trace::Trace>,
    fault: Option<&Fault>,
) -> Result<(u16, u16), Fail> {
    let (cols, rows) = term::size()?;
    let traced = trace.map(|trace| trace.start(host)).transpose()?;
    let start = probes.then(Instant::now);
    let content_rows = rows.saturating_sub(u16::from(fault.is_some())).max(1);
    let frame = tui.frame(cols, content_rows);
    observed(host, Stage::Frame, start, frame.is_err());
    let frame = frame?;
    let traced =
        traced.map(crate::frame_trace::Started::constructed).transpose()?;
    let start = probes.then(Instant::now);
    let result = handoff(&frame, content_rows, cols, shape, fault, rows);
    observed(host, Stage::Handoff, start, result.is_err());
    result?;
    if let Some(traced) = traced {
        traced.finish(host, tui)?;
    }
    Ok((cols, rows))
}

fn handoff(
    frame: &Frame,
    rows: u16,
    cols: u16,
    shape: &mut Option<u64>,
    fault: Option<&Fault>,
    terminal_rows: u16,
) -> Result<(), Fail> {
    let Frame { lines, cursor, shape: wanted, status, runs } = frame;
    let wanted = *wanted;
    let full = lines.len() >= usize::from(rows);
    let text_rows =
        usize::from(if full { rows } else { rows.saturating_sub(1).max(1) });
    let blank = String::new();
    let rest =
        std::iter::repeat_n(&blank, text_rows.saturating_sub(lines.len()));
    let mut screen = String::from("\x1b[?25l\x1b[H");
    let none = Vec::new();
    for (row, line) in lines.iter().chain(rest).take(text_rows).enumerate() {
        let tuples = tupled(runs.get(row).unwrap_or(&none));
        let shown = look::painted(line, &tuples);
        let _ = write!(screen, "\x1b[2K{shown}");
        if row + 1 < usize::from(rows) {
            screen.push_str("\r\n");
        }
    }
    let status: String = status.chars().take(usize::from(cols)).collect();
    if rows > 1 && !full {
        let _ = write!(screen, "\x1b[2K\x1b[7m{status}\x1b[0m");
    }
    if let Some(fault) = fault {
        let text: String =
            fault_text(fault).chars().take(usize::from(cols)).collect();
        let _ = write!(
            screen,
            "\x1b[{terminal_rows};1H\x1b[2K\x1b[7m{text}\x1b[0m"
        );
    }
    let (row, col) = (cursor.0 + 1, cursor.1 + 1);
    let _ = write!(screen, "\x1b[{row};{col}H");
    if *shape != Some(wanted) {
        // DECSCUSR: a steady bar or a steady block.
        screen.push_str(if wanted == BAR { "\x1b[6 q" } else { "\x1b[2 q" });
        *shape = Some(wanted);
    }
    screen.push_str("\x1b[?25h");
    Ok(out(screen.as_bytes())?)
}

fn fault_text(fault: &Fault) -> String {
    match fault {
        Fault::Carrier => String::from("connection lost; local edits kept"),
        Fault::Wire => {
            String::from("invalid connection reply; local edits kept")
        }
        Fault::Kernel(error) => {
            format!("{}; local edits kept", Fault::Kernel(*error))
        }
    }
}

/// `runs`, already looks and already bytes, as [`look::painted`] takes
/// them; the viewer's own painting reuses this too.
pub fn tupled(runs: &[display::Run]) -> Vec<(u64, u64, u64)> {
    runs.iter().map(|run| (run.from, run.to, run.style)).collect()
}

/// Bytes to stdout, flushed; the viewer's own drawing reuses this too.
pub fn out(bytes: &[u8]) -> Result<(), Fault> {
    let mut stdout = std::io::stdout();
    stdout
        .write_all(bytes)
        .and_then(|()| stdout.flush())
        .map_err(|_| Fault::Carrier)
}

const fn map(key: term::Key) -> Key {
    match key {
        term::Key::Char(c) => Key::Char(c),
        term::Key::Enter => Key::Enter,
        term::Key::ShiftEnter => Key::ShiftEnter,
        term::Key::CtrlEnter => Key::CtrlEnter,
        term::Key::Tab => Key::Tab,
        term::Key::Backspace => Key::Backspace,
        term::Key::Left => Key::Left,
        term::Key::Right => Key::Right,
        term::Key::Up => Key::Up,
        term::Key::Down => Key::Down,
        term::Key::Home => Key::Home,
        term::Key::End => Key::End,
        term::Key::Ctrl(c) => Key::Ctrl(c),
        term::Key::Esc => Key::Esc,
        term::Key::Alt(c) => Key::Alt(c),
    }
}

fn terminal_input(
    admit: bool,
    wait: u64,
    wake: Option<&wake::Receiver>,
) -> Result<Option<term::Event>, reovim_host::Error> {
    if !admit {
        std::thread::sleep(Duration::from_millis(wait.min(2)));
        return Ok(None);
    }
    wake.map_or_else(|| term::poll(wait), |wake| term::poll_woken(wait, wake))
}

fn execution_event(
    tui: &Tui,
    host: &Host,
    editor: &Editor,
    services: &Services,
    waiting: Option<&wake::Receiver>,
) -> Result<Option<term::Event>, Fail> {
    let mut input = terminal_input(editor.input_room(), 0, None)?;
    let started = Instant::now();
    let mut poll_error = None;
    let active =
        services.fipe.tick(&host.calls(services.fipe_module), || {
            if input.is_some()
                || poll_error.is_some()
                || !editor.input_room()
                || started.elapsed() >= Duration::from_millis(2)
            {
                return false;
            }
            match terminal_input(editor.input_room(), 0, None) {
                Ok(event) => input = event,
                Err(error) => poll_error = Some(error),
            }
            input.is_none() && poll_error.is_none()
        })?;
    if let Some(error) = poll_error {
        return Err(error.into());
    }
    if input.is_none() {
        services.notebook.tick(&host.calls(services.notebook_module));
        editor.notebook_completed(&host.own());
    }
    let wait = tui.wait_ms(if active || editor.waiting() { 1 } else { 20 })?;
    if input.is_some() {
        Ok(input)
    } else {
        Ok(terminal_input(editor.input_room(), wait, waiting)?)
    }
}

#[cfg(test)]
pub mod history_tests;

#[cfg(test)]
mod tests {
    use reovim_client_api::display;
    use reovim_sdk::{look, sgr};

    use super::tupled;

    #[test]
    fn bare_input_is_polled_after_budget_with_a_request_still_queued() {
        use crate::server::Links;
        use reovim_host::{clock, link, term};
        use reovim_kernel_interface::wire::{self, MAX_FRAME_BYTES, Message};
        use reovim_kernel_interface::{Out, Reply};
        use reovim_kernel_runtime::{Heap, Kernel, Limits};
        use std::cell::{Cell, RefCell};
        use std::time::{Duration, Instant};
        let path = std::env::temp_dir()
            .join(format!("reovim-bare-budget-{}.sock", std::process::id()));
        let kernel = Kernel::new(clock::now, Heap::default, Limits::default());
        let links = RefCell::new(
            Links::listen(path.to_str().unwrap(), None, &kernel)
                .unwrap_or_else(|error| panic!("{error}")),
        );
        let peer = link::open(path.to_str().unwrap()).unwrap();
        let connect =
            Message::Connect { credential: Vec::new(), session: None };
        link::send(&peer, &wire::encode(1, &connect), MAX_FRAME_BYTES).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while !links.borrow_mut().has_message() {
            assert!(Instant::now() < end, "request did not arrive");
            std::thread::yield_now();
        }
        let polled = Cell::new(false);
        let result =
            super::serve_bare_to(&links, &kernel, Instant::now(), || {
                polled.set(true);
                Ok(None)
            })
            .unwrap_or_else(|error| panic!("{error}"));
        assert!(result.is_none());
        assert!(polled.get());
        assert!(links.borrow_mut().has_message());
        let input = term::Event::Key(term::Key::Char('x'));
        let result =
            super::serve_bare_to(&links, &kernel, Instant::now(), || {
                Ok(Some(input))
            })
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(result, Some(input));
        assert!(links.borrow_mut().has_message());
        polled.set(false);
        let result = super::serve_bare_to(
            &links,
            &kernel,
            Instant::now() + Duration::from_secs(5),
            || {
                assert!(!polled.replace(true), "duplicate pre-service poll");
                Ok(None)
            },
        )
        .unwrap_or_else(|error| panic!("{error}"));
        assert!(result.is_none());
        assert!(polled.get());
        let bytes = link::recv(&peer, MAX_FRAME_BYTES).unwrap();
        assert!(matches!(
            wire::decode(&bytes),
            Some((1, Message::Reply(Reply::Ready(Ok(Out::Rds(_))))))
        ));
    }

    /// A row's runs, already resolved to looks as `on_row` leaves
    /// them: what the app paints from, and no more.
    fn run(from: u64, to: u64, meaning: u64) -> display::Run {
        display::Run { from, to, style: sgr::look(meaning) }
    }

    #[test]
    fn every_run_of_a_row_is_drawn_in_the_look_it_holds() {
        let runs = vec![run(0, 3, sgr::BLUE), run(5, 7, sgr::GREEN)];
        let drawn = look::painted("bin  ls", &tupled(&runs));
        assert_eq!(drawn, "\x1b[1;34mbin\x1b[0m  \x1b[32mls\x1b[0m");
    }

    #[test]
    fn a_run_past_the_text_shows_that_byte_as_a_space() {
        let runs = vec![run(0, 4, sgr::SELECTION)];
        assert_eq!(
            look::painted("abc", &tupled(&runs)),
            "\x1b[48;2;79;82;88mabc \x1b[0m"
        );
    }

    use reovim_client::dev;
    use reovim_client::{Calls, Rd};
    use reovim_sdk::decode;
    use reovim_sdk::log;
    use reovim_sdk::walk::ROOT;
    use reovim_sdk::{cell, ops};

    use super::{clip, drafts, located, table};
    use crate::client;
    use crate::local::Local;
    use crate::server;

    #[test]
    fn early_input_keeps_rust_until_one_hundred_ms_idle() {
        let dir = std::env::temp_dir()
            .join(format!("reovim-idle-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("file"), b"abc\n").unwrap();
        let (kernel, _modules) = server::boot(dir.to_str().unwrap(), &[])
            .unwrap_or_else(|error| panic!("{error}"));
        let host = client::over(Local::client(&kernel, None).unwrap())
            .unwrap_or_else(|error| panic!("{error}"));
        let service = reovim_plugin_fipe::boot();
        host.load("fipe", service.module, service.drivers).unwrap();
        let editor = super::Editor::new();
        let dev = dev::boot(
            &host,
            table(editor.clone()),
            clip(),
            "",
            Some("file"),
            None,
            "",
        )
        .unwrap();
        let mut tui = super::Tui::open(host.clone(), dev).unwrap();
        tui.frame(80, 24).unwrap();
        super::prepare_idle(
            &editor,
            &host.own(),
            std::time::Duration::from_millis(99),
        );
        for key in
            [super::Key::Char('i'), super::Key::Char('x'), super::Key::Esc]
        {
            tui.key(key).unwrap();
        }
        assert_eq!(editor.text(), "xabc\n");
        assert_eq!(editor.resolved_keys(), 0);
        let exported = cell::resolve(&host.own(), ROOT, "/self/insert/resolve");
        assert!(exported.is_err(), "early input did not load the resolver");
        super::prepare_idle(
            &editor,
            &host.own(),
            std::time::Duration::from_millis(100),
        );
        for key in
            [super::Key::Char('i'), super::Key::Char('z'), super::Key::Esc]
        {
            tui.key(key).unwrap();
        }
        assert_eq!(editor.text(), "zxabc\n");
        assert!(editor.resolved_keys() > 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_capture_is_the_text_or_why_not() {
        let dir = std::env::temp_dir()
            .join(format!("reovim-capture-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("init");
        let path = file.to_str().unwrap();
        assert_eq!(super::captured(path), Ok(None));
        std::fs::write(&file, b"set ic\n").unwrap();
        assert_eq!(super::captured(path), Ok(Some("set ic\n".into())));
        std::fs::write(&file, [0xff]).unwrap();
        assert_eq!(super::captured(path), Err("not UTF-8"));
        assert_eq!(super::captured(dir.to_str().unwrap()), Err("unreadable"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// `a`, `b` and a directory `d` on disk, `missing` not: `drafts`
    /// over the four, the ask (`dev::boot`'s own `file`) among them,
    /// makes two, in order, and says the other two once each, but not
    /// the first, which is the ask's own case.
    #[test]
    fn the_files_are_drafts_in_the_order_given() {
        let dir = std::env::temp_dir()
            .join(format!("reovim-paths-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a"), "alpha").unwrap();
        std::fs::write(dir.join("b"), "beta").unwrap();
        std::fs::create_dir(dir.join("d")).unwrap();
        let root = dir.to_str().unwrap();

        let Ok((kernel, _modules)) = server::boot(root, &[]) else {
            panic!("the server did not boot")
        };
        let client = Local::client(&kernel, None).unwrap();
        let Ok(host) = client::over(client) else { panic!("no host") };
        dev::boot(
            &host,
            table(super::Editor::new()),
            clip(),
            "",
            Some("a"),
            None,
            "",
        )
        .unwrap();

        let own = host.own();
        let ctx: &dyn Calls = &own;
        let Ok(()) = drafts(ctx, &["a", "b", "missing", "d"]) else {
            panic!("a name the opening should pass over stopped it")
        };

        let list = cell::resolve(ctx, ROOT, "/self/dev/buffers").unwrap();
        let made = ops::children(ctx, list).unwrap();
        assert_eq!(made.len(), 2, "a and b are on disk, missing and d not");
        let a = cell::resolve(ctx, ROOT, "/module/fs/root/a").unwrap();
        let b = cell::resolve(ctx, ROOT, "/module/fs/root/b").unwrap();
        let origin = |draft: Rd| -> Rd {
            let source = cell::resolve(ctx, draft, "source").unwrap();
            decode(&ops::bytes(ctx, source).unwrap()).unwrap()
        };
        let over: Vec<Rd> = made.iter().map(|&draft| origin(draft)).collect();
        assert_eq!(over, [a, b], "a and b, in the order given");

        let entry = cell::resolve(ctx, ROOT, "/sys/log").unwrap();
        let bytes = ops::bytes(ctx, entry).unwrap();
        let said: Vec<String> =
            log::parse(&bytes).iter().map(log::Entry::text).collect();
        let holds = |text: &str| said.iter().any(|line| line.contains(text));
        assert!(holds("open missing:"), "the log: {said:?}");
        assert!(holds("open d:"), "the log: {said:?}");
        assert!(!holds("open a:"), "the log: {said:?}");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The first file having no room in the Buffers: the opening
    /// stops there and the word names that file, which `no space` on
    /// its own does not. Behind a name that opened, the same file is
    /// skipped and said, as any other name the open refuses.
    #[test]
    fn a_first_file_past_what_the_editor_holds_is_named() {
        let dir = std::env::temp_dir()
            .join(format!("reovim-too-big-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a"), "alpha").unwrap();
        // Sparse: no byte of it is written, and the read of it is
        // what a Buffer of 64 MiB refuses.
        let big = std::fs::File::create(dir.join("big")).unwrap();
        big.set_len(65 << 20).unwrap();
        drop(big);
        let root = dir.to_str().unwrap();

        let Ok((kernel, _modules)) = server::boot(root, &[]) else {
            panic!("the server did not boot")
        };
        let client = Local::client(&kernel, None).unwrap();
        let Ok(host) = client::over(client) else { panic!("no host") };
        let table = table(super::Editor::new());
        dev::boot(&host, table, clip(), "", Some("big"), None, "").unwrap();

        let own = host.own();
        let ctx: &dyn Calls = &own;
        let Err(fail) = drafts(ctx, &["big"]) else {
            panic!("a file the editor cannot hold was opened")
        };
        assert_eq!(fail.to_string(), "big: more than the editor holds");

        let Ok(()) = drafts(ctx, &["a", "big"]) else {
            panic!("a name behind one that opened stopped the opening")
        };
        let entry = cell::resolve(ctx, ROOT, "/sys/log").unwrap();
        let said = ops::bytes(ctx, entry).unwrap();
        let said: Vec<String> =
            log::parse(&said).iter().map(log::Entry::text).collect();
        let holds = |text: &str| said.iter().any(|line| line.contains(text));
        assert!(holds("open big: no space"), "the log: {said:?}");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `FILE:LOCATOR` as the app reads it, which is as little as it
    /// can: the whole name while a file of it is there, else the path
    /// before the first colon while that is, and the rest handed on
    /// unread.
    #[test]
    fn a_name_splits_only_where_no_file_holds_it_whole() {
        let dir = std::env::temp_dir()
            .join(format!("reovim-locator-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("README.md"), "one\n").unwrap();
        std::fs::write(dir.join("a:b"), "colon\n").unwrap();
        // `a` too, so `a:b` is a name the split could take apart.
        std::fs::write(dir.join("a"), "plain\n").unwrap();
        let root = dir.to_str().unwrap();

        let Ok((kernel, _modules)) = server::boot(root, &[]) else {
            panic!("the server did not boot")
        };
        let client = Local::client(&kernel, None).unwrap();
        let Ok(host) = client::over(client) else { panic!("no host") };
        let own = host.own();
        let ctx: &dyn Calls = &own;

        assert_eq!(located(ctx, "README.md:12"), ("README.md", "12"));
        assert_eq!(located(ctx, "README.md:12:5"), ("README.md", "12:5"));
        assert_eq!(located(ctx, "a:b"), ("a:b", ""), "the whole name wins");
        assert_eq!(located(ctx, "README.md"), ("README.md", ""));
        assert_eq!(located(ctx, "x:"), ("x:", ""), "an empty rest");
        assert_eq!(located(ctx, "new:file"), ("new:file", ""), "no path");

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
