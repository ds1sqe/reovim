//! `reovim cli`: one link and one Client. One typed line runs and
//! exits; none reads lines until the end of the input, as lines from a
//! pipe or as an edited line with completion on a terminal.

use std::io::{ErrorKind, Write as _};
use std::rc::Rc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, sleep};
use std::time::Duration;

use reovim_client::{Calls, Fault, Host};
use reovim_client_api::{Key, exec};
use reovim_client_sh::{Act, Line, Shell, complete};
use reovim_host::term;
use reovim_kernel_interface::{Rd, Rights};
use reovim_sdk::cell::Open;
use reovim_sdk::ops;
use reovim_sdk::{cell, decode, walk::ROOT};

use crate::Fail;
use crate::plain;
use crate::remote::Remote;

mod command;

/// Ctrl-L, as a shell answers it: the screen empty and the line drawn
/// again at the top of it.
const CLEAR: &[u8] = b"\x1b[2J\x1b[H";

/// Between one read of an open run's cell and the next. A Driver that
/// follows does its work inside that read, so the tick is how often one
/// is asked; when the link learns to push, this wait becomes a wake.
const TICK: u64 = 50;

/// What is known of a line whose answer did not come. The server cannot
/// know this Client again, so nobody asks for that answer once more.
const UNANSWERED: &str = "\
link gone, the answer is lost; the command may have taken effect";

/// Run `line`, or an interactive session when it is empty.
pub fn run(socket: &str, line: &[String], color: bool) -> Result<(), Fail> {
    let host = linked(socket)?;
    asked(&host, line, color).map_err(|fail| match fail {
        Fail::Pipe | Fail::Signal | Fail::Typed(1, _) => fail,
        _ if !host.wire().server_lost() => fail,
        _ if term::stopped() => Fail::Signal,
        _ => Fault::Carrier.into(),
    })
}

fn asked(host: &Rc<Host>, line: &[String], color: bool) -> Result<(), Fail> {
    let service = reovim_plugin_fipe::boot();
    host.load("fipe", service.module, service.drivers)?;
    let surface = reovim_sdk::env::surface();
    host.load("term", surface.module, surface.drivers)?;
    let ctx = host.own();
    if !line.is_empty() {
        let text = match line {
            [flag, text] if flag == "-c" => text.clone(),
            _ => directory_grep(&ctx, line)?.unwrap_or_else(|| argv(line)),
        };
        return once(&ctx, host, &text, color, Mode::Cooked);
    }
    if term::is_tty() {
        terminal(&ctx, host, color)
    } else {
        piped(&ctx, host, color)
    }
}

/// Run the service's typed line and preserve its declared exit tier.
fn typed(
    ctx: &dyn Calls,
    host: &Host,
    text: &str,
    mode: Mode,
    color: bool,
) -> Result<(), Fail> {
    let rd = cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
    let h = ctx.open(rd, Rights::WRITE)?;
    let mut caller = ctx;
    let output = exec::Call(&mut caller, h).line(exec::Line {
        label: String::new(),
        surface: "/self/term".into(),
        text: text.into(),
    });
    let closed = ops::close(ctx, h);
    let output = output?;
    closed?;
    let result: exec::LineResult = decode(&ops::bytes(ctx, output)?)?;
    if result.tier != 1 {
        // The service has taken the colors out, except out of `cat -raw`.
        mode.put(&result.output)?;
    }
    if result.tier == 0 {
        if result.stream != ROOT {
            return typed_stream(ctx, host, result.stream, mode, color);
        }
        return Ok(());
    }
    let message = if result.tier == 1 {
        String::from_utf8_lossy(&result.output).into_owned()
    } else {
        format!("{}{}", result.diagnostics, result.fault)
    };
    Err(Fail::Typed(result.tier, message.trim_end().into()))
}

fn typed_stream(
    ctx: &dyn Calls,
    host: &Host,
    rd: Rd,
    mode: Mode,
    color: bool,
) -> Result<(), Fail> {
    if ops::info(ctx, rd)?.apis.contains(&reovim_sdk::command_stream::hash()) {
        return command::follow(ctx, host, rd, mode, color);
    }
    term::catch_interrupt();
    let mut open = Open::stream(ctx, rd)?;
    let (bytes, ended) = open.more(ctx)?;
    if ended {
        return mode.show(&bytes, color);
    }
    mode.show(&bytes, color).inspect_err(|_| {
        let _ = open.close(ctx);
    })?;
    follow(ctx, host, open, mode, color)
}

/// Every op a remote asked of this Client's tree, run and answered.
/// The cli's own loop makes no `Since`, so the list rides the one made
/// here: on each tick of a run that follows or of a wait for a piped
/// line, and before each wait for a key. It fails once the server is lost.
fn serve(host: &Host) -> Result<(), Fail> {
    let _ = ops::since(&host.own(), 0);
    host.serve();
    if host.wire().server_lost() {
        return Err(Fault::Carrier.into());
    }
    Ok(())
}

/// The terminal's columns, which a listing lays its names out across; 0
/// when stdout is a pipe, and then one name goes per line.
fn width() -> u64 {
    if !term::is_tty_out() {
        return 0;
    }
    term::size().map_or(0, |(columns, _)| u64::from(columns))
}

/// How an open run writes and waits: a cooked terminal or a pipe, where
/// Ctrl-C arrives as SIGINT and a newline is a newline; or raw mode,
/// where Ctrl-C is a key and every newline needs its return.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Mode {
    Cooked,
    Raw,
}

impl Mode {
    fn show(self, bytes: &[u8], color: bool) -> Result<(), Fail> {
        if color {
            return self.put(bytes);
        }
        self.put(&reovim_sdk::sgr::plain(bytes))
    }

    /// The bytes as they are.
    fn put(self, bytes: &[u8]) -> Result<(), Fail> {
        match self {
            Self::Cooked => write(bytes),
            Self::Raw => shown(bytes),
        }
    }

    /// Up to `TICK` milliseconds for Ctrl-C; false once it has come.
    fn wait(self) -> Result<bool, Fail> {
        self.wait_for(TICK)
    }

    fn wait_for(self, millis: u64) -> Result<bool, Fail> {
        if self == Self::Cooked {
            sleep(Duration::from_millis(millis));
            return Ok(!term::interrupted() && !term::stopped());
        }
        let event = term::poll(millis)?;
        let quit = term::Event::Key(term::Key::Ctrl('c'));
        Ok(!term::stopped() && event != Some(quit))
    }

    /// Run `last`, what the Server is told once Ctrl-C has come. That
    /// Ctrl-C ends the wait for a Server that does not answer it.
    fn leaving<T>(self, last: impl FnOnce() -> T) -> T {
        if self == Self::Raw {
            return last();
        }
        term::interrupt_again();
        let told = last();
        let _ = term::interrupted();
        told
    }
}

/// One typed line: what the run printed, and the loop for one that came
/// back open.
fn once(
    ctx: &dyn Calls,
    host: &Host,
    text: &str,
    color: bool,
    mode: Mode,
) -> Result<(), Fail> {
    let surface = cell::resolve(ctx, ROOT, "/self/term")?;
    for (key, value) in
        [("screen", width().to_string()), ("color", color.to_string())]
    {
        let values = ops::lookup(ctx, surface, "env")?;
        ops::call(
            ctx,
            values,
            reovim_sdk::env::env::hash(),
            &reovim_sdk::env::env::decl().methods[1],
            reovim_sdk::encode(&reovim_sdk::env::Set {
                key: key.into(),
                value,
            }),
        )?;
    }
    match typed(ctx, host, text, mode, color) {
        Err(Fail::Pipe) => Err(Fail::Pipe),
        // A follow that Ctrl-C ended is done, but its goodbye may be left.
        told if term::stopped() && (told.is_err() || crate::remote::left()) => {
            Err(Fail::Typed(1, Fail::Signal.to_string()))
        }
        _ if host.wire().server_lost() => {
            Err(Fail::Typed(1, UNANSWERED.into()))
        }
        Err(fail @ Fail::Typed(..)) => Err(fail),
        Err(fail) => Err(Fail::Typed(2, fail.to_string())),
        Ok(()) => Ok(()),
    }
}

/// Join argv as Fipe; a standalone `|` keeps its pipeline meaning. The
/// first word and the one after a `|` name a command; any other is text
/// unless it is a flag or a number, as `help tree` means the name.
fn argv(words: &[String]) -> String {
    let mut command = true;
    let mut line = Vec::new();
    for word in words {
        let plain = !word.is_empty()
            && word.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || b"_./-".contains(&byte)
            });
        // `inf` and `nan` parse as numbers and are names here.
        let number = word.starts_with(|c: char| c.is_ascii_digit())
            && word.parse::<f64>().is_ok();
        let bare = command || word.starts_with('-') || number;
        let quoted = word != "|" && !(plain && bare);
        line.push(if quoted { quote(word) } else { word.clone() });
        command = word == "|";
    }
    line.join(" ")
}

/// `word` as a Fipe string. What Fipe refuses to see as it is, a control
/// character, U+200B or U+FEFF, is written by its bytes.
fn quote(word: &str) -> String {
    let written = |ch: char| {
        let refused = ch.is_control() || matches!(ch, '\u{200b}' | '\u{feff}');
        let mut held = [0; 4];
        let text = ch.encode_utf8(&mut held);
        if refused || ch.is_ascii() {
            return text.as_bytes().escape_ascii().to_string();
        }
        text.to_string()
    };
    format!("\"{}\"", word.chars().map(written).collect::<String>())
}

fn directory_grep(
    ctx: &dyn Calls,
    words: &[String],
) -> Result<Option<String>, Fail> {
    let (pattern, directory, files) = match words {
        [name, pattern, directory] if name == "grep" => {
            (pattern, directory, false)
        }
        [name, flag, pattern, directory] if name == "grep" && flag == "-l" => {
            (pattern, directory, true)
        }
        _ => return Ok(None),
    };
    let directory = command::directory(ctx, directory)
        .map_err(|fail| Fail::Typed(2, fail.to_string()))?;
    Ok(Some(format!(
        "grep_dir {} {}{}",
        quote(pattern),
        quote(&directory),
        if files { " -files" } else { "" }
    )))
}

/// A run still open, read on every tick: what the cell holds now is
/// printed and nothing is printed between, the empty read that ends the
/// cell ends the loop, and Ctrl-C closes the cell and is no failure.
fn follow(
    ctx: &dyn Calls,
    host: &Host,
    mut open: Open,
    mode: Mode,
    color: bool,
) -> Result<(), Fail> {
    if mode == Mode::Cooked {
        term::catch_interrupt();
    }
    while mode.wait().inspect_err(|_| {
        let _ = open.close(ctx);
    })? {
        serve(host)?;
        let (bytes, ended) = open.more(ctx)?;
        if ended {
            return mode.show(&bytes, color);
        }
        mode.show(&bytes, color).inspect_err(|_| {
            let _ = open.close(ctx);
        })?;
    }
    Ok(mode.leaving(|| open.close(ctx))?)
}

/// A Client on the server at `socket`, behind the one door; a link
/// that never opened says so with the path, which only the app knows.
/// The viewer connects the same way.
pub fn linked(socket: &str) -> Result<Rc<Host>, Fail> {
    match Remote::client(socket, Vec::new(), None) {
        Err(Fail::Host(_) | Fail::Client(Fault::Carrier)) => {
            Err(Fail::Cli(format!("no server at {socket}")))
        }
        other => crate::client::over(other?),
    }
}

/// To stdout, flushed.
pub fn write(bytes: &[u8]) -> Result<(), Fail> {
    let mut out = std::io::stdout();
    out.write_all(bytes).and_then(|()| out.flush()).map_err(|error| {
        if error.kind() == ErrorKind::BrokenPipe {
            return Fail::Pipe;
        }
        Fail::Cli(format!("write error: {error}"))
    })
}

/// One typed line per stdin line until the end of the input, which ends
/// the session; a fault ends the line, not the session.
fn piped(ctx: &dyn Calls, host: &Host, color: bool) -> Result<(), Fail> {
    // A read of stdin blocks, and between two lines this Client's tree is
    // still read by others, so the read has a thread of its own.
    let (sent, lines) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let _ = std::io::stdin().lines().try_for_each(|line| sent.send(line));
    });
    let mut last = Ok(());
    while !term::stopped() {
        let line = match lines.recv_timeout(Duration::from_millis(TICK)) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => {
                serve(host)?;
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        last = match line {
            Ok(line) if line.trim().is_empty() => continue,
            Ok(line) => once(ctx, host, &line, color, Mode::Cooked),
            Err(error) if error.kind() == ErrorKind::InvalidData => {
                Err(Fail::Typed(2, "the line is not UTF-8".into()))
            }
            Err(error) => {
                return Err(Fail::Cli(format!("read error: {error}")));
            }
        };
        if matches!(last, Err(Fail::Pipe)) || host.wire().server_lost() {
            return last;
        }
        if let Err(fail) = &last {
            eprintln!("reovim: {}", plain::lines(&fail.to_string()));
        }
    }
    match last {
        Err(Fail::Typed(tier, _)) => Err(Fail::Typed(tier, String::new())),
        Ok(()) if term::stopped() => Err(Fail::Signal),
        other => other,
    }
}

/// The line editor under raw mode; back to cooked on every exit.
fn terminal(ctx: &dyn Calls, host: &Host, color: bool) -> Result<(), Fail> {
    term::enter()?;
    let result = edit(ctx, host, color);
    let _ = term::leave();
    result
}

fn edit(ctx: &dyn Calls, host: &Host, color: bool) -> Result<(), Fail> {
    let mut line = Line::default();
    let mut shell = Shell::default();
    shell.bind(ctx, cell::resolve(ctx, ROOT, "/self/term")?)?;
    draw(&line, &shell)?;
    loop {
        // A signal or a terminal that went away ends the wait for
        // good; without this the loop would spin on an empty poll.
        if term::stopped() {
            return Err(Fail::Signal);
        }
        serve(host)?;
        let key = match term::poll(1000)? {
            Some(term::Event::Key(key)) => key,
            // One row, which the terminal lays out again by itself. What
            // a wait wrote on the last row goes.
            Some(term::Event::Resize) => {
                write(b"\x1b[J")?;
                draw(&line, &shell)?;
                continue;
            }
            _ => continue,
        };
        match line.key(map(key)) {
            Act::Nothing => continue,
            Act::Redraw => {}
            Act::Clear => write(CLEAR)?,
            Act::Complete => offer(ctx, &shell, &mut line)?,
            Act::Submit(text) => submit(ctx, host, &mut shell, &text, color)?,
            Act::Quit => return raw(b"\n"),
        }
        draw(&line, &shell)?;
    }
}

/// Tab: one candidate goes into the line, several are printed one a
/// line above it.
fn offer(ctx: &dyn Calls, shell: &Shell, line: &mut Line) -> Result<(), Fail> {
    let completion = complete(ctx, shell, line.text());
    if completion.candidates.len() > 1 {
        let names = plain::lines(&completion.candidates.join("\n"));
        raw(format!("\n{names}\n").as_bytes())?;
    }
    line.apply(&completion);
    Ok(())
}

/// Enter: the line runs. A run that follows runs until Ctrl-C, which is
/// a key here, and the line comes back after.
fn submit(
    ctx: &dyn Calls,
    host: &Host,
    shell: &mut Shell,
    text: &str,
    color: bool,
) -> Result<(), Fail> {
    raw(b"\n")?;
    if text.trim().is_empty() {
        return Ok(());
    }
    if let Err(fail) = once(ctx, host, text, color, Mode::Raw) {
        if host.wire().server_lost() {
            return Err(fail);
        }
        let said = plain::lines(&fail.to_string());
        raw(format!("reovim: {said}\n").as_bytes())?;
    }
    shell.refresh(ctx)?;
    Ok(())
}

/// The prompt and the line on the current row, cursor placed.
fn draw(line: &Line, shell: &Shell) -> Result<(), Fail> {
    let (text, before) = line.render(&shell.prompt());
    let (text, column) = plain::prompt(&text, before);
    let right =
        if column > 0 { format!("\x1b[{column}C") } else { String::new() };
    write(format!("\r\x1b[2K{text}\r{right}").as_bytes())
}

/// Output on its own lines: bytes that do not end in one get a newline,
/// or the prompt would draw over them.
fn shown(bytes: &[u8]) -> Result<(), Fail> {
    raw(bytes)?;
    if bytes.is_empty() || bytes.ends_with(b"\n") {
        return Ok(());
    }
    raw(b"\n")
}

/// Bytes to the terminal in raw mode: every newline needs a return.
fn raw(bytes: &[u8]) -> Result<(), Fail> {
    let mut out = Vec::with_capacity(bytes.len());
    for &b in bytes {
        if b == b'\n' {
            out.push(b'\r');
        }
        out.push(b);
    }
    write(&out)
}

pub const fn map(key: term::Key) -> Key {
    match key {
        term::Key::Char(c) => Key::Char(c),
        term::Key::Enter => Key::Enter,
        term::Key::ShiftEnter => Key::ShiftEnter,
        term::Key::CtrlEnter => Key::CtrlEnter,
        term::Key::Tab => Key::Tab,
        term::Key::Backspace => Key::Backspace,
        term::Key::Delete => Key::Delete,
        term::Key::Left => Key::Left,
        term::Key::Right => Key::Right,
        term::Key::Up => Key::Up,
        term::Key::Down => Key::Down,
        term::Key::Home => Key::Home,
        term::Key::End => Key::End,
        term::Key::Ctrl(c) => Key::control(c),
        term::Key::Esc => Key::Esc,
        term::Key::Alt(c) => Key::Alt(c),
    }
}
