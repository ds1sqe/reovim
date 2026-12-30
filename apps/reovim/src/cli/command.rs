//! A declared process-shaped command observer, outside editor frames.

use super::Mode;
use crate::Fail;
use reovim_client::{Calls, Host};
use reovim_host::term;
use reovim_kernel_interface::{Error, Handle, Rd, Rights};
use reovim_sdk::{
    command_stream::{self, Read, Status, Stream},
    ops,
};
use std::io::{IsTerminal as _, Write as _};
use std::time::{Duration, Instant};

struct Open<'a> {
    ctx: &'a dyn Calls,
    h: Handle,
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        let _ = ops::close(self.ctx, self.h);
    }
}

pub(super) fn follow(
    mut ctx: &dyn Calls,
    host: &Host,
    rd: Rd,
    mode: Mode,
    color: bool,
) -> Result<(), Fail> {
    term::catch_interrupt();
    let open =
        Open { ctx, h: ctx.open(rd, Rights::READ.union(Rights::WRITE))? };
    let sources = command_stream::Call(&mut ctx, open.h).progress()?;
    let mut progress = Progress {
        source: sources.first().copied(),
        visible: false,
        text: String::new(),
        tick: Instant::now(),
        terminal: std::io::stderr().is_terminal(),
    };
    let result = drive(ctx, host, open.h, mode, color, &mut progress);
    progress.clear(mode)?;
    result
}

fn drive(
    mut ctx: &dyn Calls,
    host: &Host,
    h: Handle,
    mode: Mode,
    color: bool,
    progress: &mut Progress,
) -> Result<(), Fail> {
    let mut ended = [false; 2];
    let mut line_start = true;
    loop {
        super::serve(host)?;
        let output = read(ctx, h, Stream::Out, &mut ended[0])?;
        let errors = read(ctx, h, Stream::Err, &mut ended[1])?;
        if !output.is_empty() || !errors.is_empty() {
            progress.clear(mode)?;
        }
        if let Some(last) = output.last() {
            line_start = *last == b'\n';
        }
        mode.show(&output, color)?;
        error(mode, &errors)?;
        let status = command_stream::Call(&mut ctx, h).wait()?;
        if ended == [true; 2] {
            return exit(status);
        }
        if line_start {
            progress.poll(ctx, mode)?;
        }
        if !mode.wait_for(1)? {
            mode.leaving(|| command_stream::Call(&mut ctx, h).cancel())?;
            return interrupted(mode);
        }
    }
}

fn interrupted(mode: Mode) -> Result<(), Fail> {
    if mode == Mode::Raw {
        Ok(())
    } else {
        Err(Fail::Typed(130, String::new()))
    }
}

fn read(
    mut ctx: &dyn Calls,
    h: Handle,
    stream: Stream,
    ended: &mut bool,
) -> Result<Vec<u8>, Error> {
    if *ended {
        return Ok(Vec::new());
    }
    match command_stream::Call(&mut ctx, h)
        .read(command_stream::Request { stream, len: command_stream::CHUNK })?
    {
        Read::Pending => Ok(Vec::new()),
        Read::Data(bytes) => Ok(bytes),
        Read::Eof => {
            *ended = true;
            Ok(Vec::new())
        }
    }
}

fn exit(status: Status) -> Result<(), Fail> {
    let code = match status {
        Status::Exited(code) => u8::try_from(code).unwrap_or(2),
        Status::Signalled(signal) => signal
            .checked_add(128)
            .and_then(|code| u8::try_from(code).ok())
            .unwrap_or(2),
        Status::Failed(error) => {
            return Err(Fail::Typed(2, format!("command stream: {error:?}")));
        }
        Status::Running => return Err(Error::Invalid.into()),
    };
    if code == 0 { Ok(()) } else { Err(Fail::Typed(code, String::new())) }
}

fn error(mode: Mode, bytes: &[u8]) -> Result<(), Fail> {
    let formatted = (mode == Mode::Raw).then(|| carriage(bytes));
    let bytes = formatted.as_deref().unwrap_or(bytes);
    std::io::stderr().write_all(bytes).map_err(|_| Error::Closed)?;
    std::io::stderr().flush().map_err(|_| Error::Closed)?;
    Ok(())
}

fn carriage(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for byte in bytes {
        if *byte == b'\n' {
            out.push(b'\r');
        }
        out.push(*byte);
    }
    out
}

struct Progress {
    source: Option<Rd>,
    visible: bool,
    text: String,
    tick: Instant,
    terminal: bool,
}

impl Progress {
    fn clear(&mut self, mode: Mode) -> Result<(), Fail> {
        if self.visible {
            error(mode, b"\r\x1b[2K")?;
            self.visible = false;
        }
        Ok(())
    }

    fn poll(&mut self, ctx: &dyn Calls, mode: Mode) -> Result<(), Fail> {
        if !self.terminal || self.tick.elapsed() < Duration::from_millis(50) {
            return Ok(());
        }
        self.tick = Instant::now();
        let Some(source) = self.source else { return Ok(()) };
        let text = progress(ctx, source)?;
        if text.is_empty() || text == self.text {
            return Ok(());
        }
        self.clear(mode)?;
        error(mode, format!("\r{text}").as_bytes())?;
        self.text = text;
        self.visible = true;
        Ok(())
    }
}

fn progress(ctx: &dyn Calls, rd: Rd) -> Result<String, Error> {
    use reovim_sdk::{
        decode,
        progress::{self, Progress},
    };
    use reovim_search_api::directory_progress;
    let info = ops::info(ctx, rd)?;
    let (value, found) = if info.apis.contains(&directory_progress::hash()) {
        let p: directory_progress::Progress = decode(&ops::bytes(ctx, rd)?)?;
        (
            Progress { done: p.done, total: p.total },
            format!("{} found; ", p.matched),
        )
    } else if info.apis.contains(&progress::hash()) {
        (progress::read(ctx, rd)?, String::new())
    } else {
        return Ok(String::new());
    };
    let total =
        if value.total == 0 { "?".into() } else { value.total.to_string() };
    let eta = progress::eta(&info, &value)
        .map_or_else(|| "?".into(), |ns| format!("{}ms", ns / 1_000_000));
    Ok(format!("grep: {found}{}/{total}; ETA {eta}", value.done))
}

/// Only the argv directory facade translates the native process cwd.
pub(super) fn directory(ctx: &dyn Calls, path: &str) -> Result<String, Fail> {
    if path.starts_with('/') {
        return Ok(path.into());
    }
    let absolute = std::path::absolute(path).map_err(|_| Error::Invalid)?;
    let path = absolute.to_str().ok_or(Error::Unsupported)?;
    let root = reovim_sdk::cell::resolve(
        ctx,
        reovim_sdk::walk::ROOT,
        "/module/fs/root",
    )?;
    let open = Open { ctx, h: ctx.open(root, Rights::READ)? };
    let mut caller = ctx;
    let result =
        reovim_fs_api::fs_native::Call(&mut caller, open.h).lookup(path.into());
    let rd = result.map_err(|error| {
        let reason = if error == Error::Gone {
            "not found".into()
        } else {
            format!("{error:?}")
        };
        Fail::Typed(2, format!("grep: {path}: {reason}"))
    })?;
    Ok(ops::where_is(ctx, rd)?)
}
