#![no_std]
#![forbid(unsafe_code)]
//! The cli buffer: a shell in a region of its own; a Module a Client
//! loads.
//!
//! Every line runs through exec.line at this surface. Completion and
//! line editing are shared with the terminal client.
//! Nothing here is a second line editor either; the keys go to the
//! shell's own `Line`, history and all.
//!
//! What it owns is a scratch draft of `/self/dev/buffers` holding the
//! transcript: every line run as `<path> > <line>` with what it
//! printed under it, and last the prompt with the line being typed.
//! One `text.replace` of the whole text per change, as the explorer
//! refills its listing; nothing ever flushes it, so the transcript is
//! this Client's own and the View is laid out over bytes it holds.
//!
//! `env` holds this surface's named text values. A whole read of
//! `view` is one frame. A run
//! that came back open is a Driver that follows, and each frame asks
//! it for what it has since, so a `follow` in the buffer shows new
//! bytes with no key pressed.
//!
//! `source PATH` checks a Fipe file before running it under the surface's
//! budget. `load -l PATH.fipe` exposes its public functions as commands.
//!
//! Leaving is `back` on `/self/dev/open`: the region shows again what
//! it showed before this buffer, which is the Client's to do.

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::{OnceCell, RefCell};

use reovim_client_api::chrome::{TOO_LONG, first_line};
use reovim_client_api::{BAR, Key, NONE, exec as execution, window};
use reovim_client_region::{Surface, count, drafted};
use reovim_client_sh::{Act, Line, Shell, complete};
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Handle, Hash, Module, Rd,
    Reply, Rights,
};
use reovim_sdk::cell::Open;
use reovim_sdk::env::{Store, env};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, encode, ops, sgr};
use reovim_text_api::text;

/// The most bytes one `text::Edit` takes, and a line that is run.
const PIECE: usize = 1 << 20;

/// The cli buffer, ready for a Client to load.
#[must_use]
pub fn boot() -> Booted {
    pasting(|_| String::new())
}

/// The cli buffer of [`boot`], told by `text` what a paste is: the text that
/// [`Key::Paste`] has the number of. Its first line goes in where one is typed.
///
/// ```
/// let booted = reovim_plugin_cli::pasting(|_| "a line".into());
/// assert_eq!(booted.drivers.len(), 1);
/// ```
#[must_use]
pub fn pasting(text: impl Fn(u32) -> String + 'static) -> Booted {
    let cli = Loaded { pasted: Some(Box::new(text)), ..Loaded::default() };
    let cli = Rc::new(cli);
    Booted { module: cli.clone(), drivers: alloc::vec![cli] }
}

/// A shell in a region: the transcript, the line being typed at the
/// prompt under it, and where that line stands.
///
/// `start` takes the rd the region was opened on and stands the Shell
/// there; everything after it is what has been typed since.
#[derive(Default)]
struct Cli {
    /// The scratch Buffer the transcript is in, and the handle on it.
    buffer: Option<Rd>,
    h: Option<Handle>,
    /// Where the line stands: what `cd` moves, what a relative target
    /// is read from, and what the prompt says.
    shell: Shell,
    /// The line being typed, with the lines submitted before it.
    line: Line,
    /// What has been run and answered, above the prompt, with the SGR
    /// escapes a Driver wrote taken out of it.
    transcript: String,
    /// Where those escapes stood, as spans of the Buffer's bytes: what
    /// the View carries for the Client to color.
    spans: Vec<window::Span>,
    /// The escape the last batch of a following run was cut in the
    /// middle of, which the batch after it begins with.
    carry: String,
    /// What the Buffer holds, as the last fill wrote it: what the next
    /// one replaces, and what says a fill would write nothing.
    text: String,
    /// The last run, while it came back open: each frame asks it for
    /// what the Driver it follows has since.
    following: Option<Open>,
    /// The region's columns, as `size` last said: what a listing lays
    /// its names across.
    cols: u64,
    /// Its rows, which the transcript scrolls in.
    rows: usize,
    /// Ctrl-C or Ctrl-D asked for the region back: this Plugin is
    /// over, and no key after that one is its own.
    leaving: bool,
}

/// The buffer's state behind one `RefCell`: no borrow of it outlives an
/// op, so a Driver that re-enters finds it free.
#[derive(Default)]
struct Loaded {
    env: Store,
    state: RefCell<Cli>,
    surface: Surface,
    /// See [`pasting`].
    pasted: Option<Box<dyn Fn(u32) -> String>>,
    view: OnceCell<Rd>,
    cells: cell::Cells,
    messages: reovim_client_region::messages::Stream,
}

impl Module for Loaded {
    /// A scratch Buffer of its own, the Shell stood where the region
    /// was opened, the first prompt shown, and the one cell a Plugin
    /// serves, `view`, beside its `env` api.
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let view = self.surface.start(ctx, home)?;
        self.messages.start(ctx, home)?;
        self.view.set(view).map_err(|_| Error::Invalid)?;
        let rd = ctx.register(DriverId(0), home, Some("env"))?;
        ctx.report(rd, Flags::READ.union(Flags::WRITE), &[env::decl()])?;
        let over = self.surface.region()?.ask(ctx)?.target;
        let buffer = drafted(ctx, None)?;
        let owner = ops::lookup(ctx, buffer, "owner")?;
        ops::put(ctx, owner, encode(&home))?;
        let rights = Rights::READ.union(Rights::WRITE);
        let h = ctx.open(buffer, rights)?;
        {
            let mut cli = self.state.borrow_mut();
            cli.buffer = Some(buffer);
            cli.h = Some(h);
        }
        self.sized(ctx)?;
        self.stand(ctx, over);
        let mut shell = self.state.borrow().shell.clone();
        shell.bind(ctx, home)?;
        self.state.borrow_mut().shell = shell;
        self.fill(ctx)
    }
}

impl Driver for Loaded {
    fn call(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let rd = Rd(rd);
        if api == env::hash() {
            return env::dispatch(&self.env, ctx, rd, method, input).into();
        }
        Reply::err(Error::Unsupported)
    }

    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        if let Some(read) = self.messages.read(Rd(rd), at, len) {
            return read.into();
        }
        if self.view.get() == Some(&Rd(rd)) {
            return self.surface.read(at, len, || self.framed(ctx));
        }
        self.cells.read(ctx, Rd(rd), at, len).into()
    }

    fn close(&self, ctx: &dyn Calls, rd: u64) -> Reply<()> {
        self.cells.close(ctx, Rd(rd)).into()
    }
}

impl Loaded {
    /// One frame: every key it has not taken, what the run it left
    /// open has printed since, the rows it has now, and the View.
    fn framed(&self, ctx: &dyn Calls) -> Result<Vec<u8>, Error> {
        let keys = self.surface.region()?.keys(ctx)?;
        let mut moved = false;
        for key in keys.iter().filter_map(|press| Key::of(press.key)) {
            moved = true;
            self.pressed(ctx, key)?;
        }
        // The region has been given away: there is no frame of this
        // Plugin's left to answer, and what it last showed stands.
        if self.state.borrow().leaving {
            return Ok(encode(&self.state.borrow().view()));
        }
        moved |= self.following(ctx)?;
        self.sized(ctx)?;
        if moved {
            self.fill(ctx)?;
        }
        Ok(encode(&self.state.borrow().view()))
    }

    /// The run that came back open, asked for what its Driver has
    /// printed since: true when there was anything, which is how a
    /// `cat -f` shows new bytes with no key pressed.
    fn following(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let Some(mut open) = self.state.borrow_mut().following.take() else {
            return Ok(false);
        };
        let (bytes, ended) = match open.more(ctx) {
            Ok(more) => more,
            Err(miss) => {
                let text = format!("{miss:?}\n");
                self.messages.push(ctx, 3, &text)?;
                self.state.borrow_mut().said(&text);
                return Ok(true);
            }
        };
        if !ended {
            self.state.borrow_mut().following = Some(open);
        }
        if bytes.is_empty() {
            return Ok(false);
        }
        let said = String::from_utf8_lossy(&bytes).into_owned();
        self.messages.push(ctx, 6, &said)?;
        self.state.borrow_mut().said(&said);
        Ok(true)
    }

    /// The columns and rows the region has now, and what a run writes
    /// for them: the columns a listing lays its names across, and
    /// color, which [`read`] takes back out of the text.
    fn sized(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let held: window::Size = self.surface.region()?.size(ctx)?;
        let mut cli = self.state.borrow_mut();
        cli.cols = held.cols;
        cli.rows = count(held.rows);
        // What a run writes for: the columns a listing lays its names
        // across, and color, which `read` takes back out of the text.

        Ok(())
    }

    /// Where the line starts: the rd the region was opened on, named
    /// to the shell's own `cd` as `rd:<n>`, so the path the prompt
    /// shows is the one the shell itself finds and no path is spelled
    /// here. A target that is no Container is that `cd`'s own refusal,
    /// and the line stands at the root with nothing said.
    fn stand(&self, ctx: &dyn Calls, over: Rd) {
        if over == NONE {
            return;
        }
        if ops::info(ctx, over)
            .is_ok_and(|info| info.flags.contains(Flags::CONTAINER))
            && let Ok(path) = ops::where_is(ctx, over)
        {
            self.state.borrow_mut().shell = Shell::at(over, path);
        }
    }

    /// One key, which is the shell's line editor's: its acts, and the
    /// two that leave the region are `back`. A key after the one that
    /// gave the region away is none of this Plugin's.
    fn pressed(&self, ctx: &dyn Calls, key: Key) -> Result<(), Error> {
        if self.state.borrow().leaving {
            return Ok(());
        }
        if let Key::Paste(number) = key {
            return self.paste(ctx, number);
        }
        let act = self.state.borrow_mut().line.key(key);
        match act {
            Act::Nothing | Act::Redraw => {}
            Act::Submit(line) => self.ran(ctx, &line)?,
            Act::Complete => self.completing(ctx),
            // Ctrl-L: what has been run and answered goes, and the
            // line being typed stands where it stood.
            Act::Clear => {
                let mut cli = self.state.borrow_mut();
                cli.transcript.clear();
                cli.spans.clear();
            }
            // Ctrl-C, and Ctrl-D on an empty line.
            Act::Quit => {
                self.state.borrow_mut().leaving = true;
                return self.surface.region()?.backs(ctx);
            }
        }
        Ok(())
    }

    /// The first line of a paste, each char as if typed, or none of it
    /// where the line would be too long to run.
    fn paste(&self, ctx: &dyn Calls, number: u32) -> Result<(), Error> {
        let Some(text) = &self.pasted else { return Ok(()) };
        let text = text(number);
        let (line, more) = first_line(&text);
        if self.state.borrow().line.text().len() + line.len() > PIECE {
            return self.messages.push(ctx, 3, TOO_LONG);
        }
        line.chars().try_for_each(|c| self.pressed(ctx, Key::Char(c)))?;
        more.map_or(Ok(()), |more| self.messages.push(ctx, 6, &more))
    }

    /// Tab: what may stand where the line does, found over the tree
    /// from where the Shell stands, which the line then takes. Several
    /// candidates are ordinary output first, the prompt and the line
    /// as it stood frozen above them and a fresh one below, one a row
    /// as the process cli's own `offer` writes them, the buffer
    /// scrolling under as many as there are; one alone or none is as
    /// it was, the line simply taking what `apply` gives it.
    fn completing(&self, ctx: &dyn Calls) {
        let (shell, word) = {
            let cli = self.state.borrow();
            (cli.shell.clone(), String::from(cli.line.text()))
        };
        let found = complete(ctx, &shell, &word);
        if found.candidates.len() > 1 {
            let mut cli = self.state.borrow_mut();
            cli.prompted(&word);
            cli.said(&format!("{}\n", found.candidates.join("\n")));
        }
        self.state.borrow_mut().line.apply(&found);
    }

    /// One line submitted: the prompt and the line into the
    /// transcript, then what the line printed under it. An empty line
    /// is a new prompt and nothing else.
    ///
    /// A run that came back open is a Driver that follows: it is kept,
    /// and every frame from now on asks it for what it has since.
    fn ran(&self, ctx: &dyn Calls, line: &str) -> Result<(), Error> {
        // The prompt the line was typed at, which a `cd` moves.
        if !self.state.borrow_mut().prompted(line) {
            return Ok(());
        }
        // The borrow is gone before the line runs: a Driver of this
        // Client's own may come back in here.
        let outcome = self
            .execute(ctx, line)
            .and_then(|result| self.output(ctx, &result));
        let said = match outcome {
            Ok(said) => said,
            Err(error) => {
                let text = format!("{error:?}\n");
                self.messages.push(ctx, 3, &text)?;
                text
            }
        };
        self.state.borrow_mut().said(&said);
        Ok(())
    }

    fn output(
        &self,
        ctx: &dyn Calls,
        result: &execution::LineResult,
    ) -> Result<String, Error> {
        let notice = format!(
            "{}{}{}",
            String::from_utf8_lossy(&result.output),
            result.diagnostics,
            result.fault,
        );
        let level = if result.tier != 0 {
            3
        } else if result.diagnostics.is_empty() {
            6
        } else {
            4
        };
        self.messages.push(ctx, level, &notice)?;
        if let Some(mut previous) = self.state.borrow_mut().following.take() {
            let _ = previous.close(ctx);
        }
        if result.stream != ROOT {
            self.state.borrow_mut().following =
                Some(Open::stream(ctx, result.stream)?);
        }
        Ok(format!(
            "{}{}{}",
            String::from_utf8_lossy(&result.output),
            result.diagnostics,
            result.fault
        ))
    }

    fn execute(
        &self,
        ctx: &dyn Calls,
        line: &str,
    ) -> Result<execution::LineResult, Error> {
        let home = cell::resolve(ctx, ROOT, "/self/cli")?;
        let cols = self.state.borrow().cols;
        self.env.put(reovim_sdk::env::Set {
            key: "screen".into(),
            value: cols.to_string(),
        });
        self.env.put(reovim_sdk::env::Set {
            key: "color".into(),
            value: "true".into(),
        });
        let service = cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
        let output = ops::call(
            ctx,
            service,
            execution::hash(),
            &execution::decl().methods[2],
            encode(&execution::Line {
                label: String::new(),
                surface: ops::where_is(ctx, home)?,
                text: line.into(),
            }),
        )?;
        let output = reovim_sdk::decode(&output)?;
        reovim_sdk::decode(&ops::bytes(ctx, output)?)
    }

    /// The Buffer filled with what the region shows now, whole, so a
    /// change is one revision. A key that moved the cursor alone
    /// leaves the text as it was and writes nothing.
    fn fill(&self, mut ctx: &dyn Calls) -> Result<(), Error> {
        let mut shell = self.state.borrow().shell.clone();
        shell.refresh(ctx)?;
        self.state.borrow_mut().shell = shell;
        let h = self.state.borrow().h.ok_or(Error::Closed)?;
        let text = self.state.borrow().filled();
        let next = || self.state.borrow().refilled(&text);
        while let Some(edit) = next() {
            let at = count(edit.at);
            let end = at + edit.text.len();
            text::Call(&mut ctx, h).replace(edit)?;
            // What the Buffer has now, and no more than it took.
            let held = &mut self.state.borrow_mut().text;
            held.truncate(at);
            held.push_str(&text[at..end]);
        }
        Ok(())
    }
}

impl Cli {
    /// What the region shows now.
    fn filled(&self) -> String {
        format!(
            "{}{}{}",
            self.transcript,
            self.shell.prompt(),
            self.line.text()
        )
    }

    /// The next piece of `text` in place of what the region showed from
    /// there on, or nothing where it shows all of it.
    fn refilled(&self, text: &str) -> Option<text::Edit> {
        if text == self.text {
            return None;
        }
        let pairs = text.bytes().zip(self.text.bytes());
        let same = pairs.take_while(|(new, old)| new == old).count();
        let at = text.floor_char_boundary(same);
        let end = text.floor_char_boundary(at + PIECE);
        let len = (self.text.len() - at) as u64;
        Some(text::Edit { at: at as u64, len, text: text[at..end].into() })
    }

    /// The prompt and the line into the transcript; false for an empty
    /// line, which is a new prompt and nothing else.
    fn prompted(&mut self, line: &str) -> bool {
        let prompt = self.shell.prompt();
        self.transcript.push_str(&prompt);
        self.transcript.push_str(line);
        self.transcript.push('\n');
        !line.trim().is_empty()
    }

    /// What a line printed, under it: its own lines with the escapes
    /// taken out and a span where each run of one stood, and a last
    /// line that ends in no newline gets one, the prompt following it.
    fn said(&mut self, out: &str) {
        self.carry.push_str(out);
        let said = core::mem::take(&mut self.carry);
        let at = self.transcript.len() as u64;
        let (text, spans) = read(&said, at, &mut self.carry);
        if text.is_empty() {
            return;
        }
        self.transcript.push_str(&text);
        self.spans.extend(spans);
        if !text.ends_with('\n') {
            self.transcript.push('\n');
        }
    }

    /// What to show: the cursor where the line is being typed, the
    /// prompt line the last of the rows the region has, and nothing in
    /// the status row, which the frame already names.
    fn view(&self) -> window::View {
        let top = self.top() as u64;
        window::View {
            over: self.buffer.unwrap_or(NONE),
            top,
            cursor: self.cursor() as u64,
            // The line is always being typed into, so the cursor
            // stands before the char it is on, as a prompt's does.
            shape: BAR,
            spans: self.shown(top),
            status: String::new(),
        }
    }

    /// The spans from the first byte shown, as Vim's are: a View
    /// carries a bounded sequence, and one above `top` has no cell of
    /// the region to stand on.
    fn shown(&self, top: u64) -> Vec<window::Span> {
        self.spans.iter().filter(|span| span.to > top).cloned().collect()
    }

    /// The byte the cursor is on: the transcript, then what the prompt
    /// and the line hold before the cursor the line editor keeps,
    /// which it counts in chars.
    fn cursor(&self) -> usize {
        let (line, column) = self.line.render(&self.shell.prompt());
        let before: usize = line.chars().take(column).map(char::len_utf8).sum();
        self.transcript.len() + before
    }

    /// The first byte shown: the start of the line that leaves the
    /// prompt on the last row the region has, so a transcript longer
    /// than the region scrolls with it.
    fn top(&self) -> usize {
        let lines = self.text.matches('\n').count() + 1;
        let height = self.rows.max(1);
        let Some(over) = lines.checked_sub(height) else { return 0 };
        let mut at = 0;
        for _ in 0..over {
            at += self.text[at..].find('\n').map_or(0, |end| end + 1);
        }
        at
    }
}

/// What a control sequence begins with.
const ESC: char = '\x1b';

/// The text `said` holds with the escapes taken out, and one span per
/// run of one, in the Buffer's bytes from `at`. A sequence this chunk
/// cut in two is left in `carry` for the chunk after it to begin with.
///
/// A Driver writes one shape and never nests it: `\x1b[<code>m`, the
/// run, `\x1b[0m`. The reset ends the run open, and so do a code that
/// stands for no style, a second colour, and the end of the output.
fn read(
    said: &str,
    at: u64,
    carry: &mut String,
) -> (String, Vec<window::Span>) {
    let (mut text, mut spans) = (String::new(), Vec::new());
    let mut open: Option<window::Span> = None;
    let mut rest = said;
    while let Some(esc) = rest.find(ESC) {
        text.push_str(&rest[..esc]);
        let to = at + text.len() as u64;
        let ended = |run: window::Span| window::Span { to, ..run };
        let Some((code, after)) = sgr::csi(&rest[esc..]) else {
            carry.push_str(&rest[esc..]);
            rest = "";
            break;
        };
        // A sequence that is no SGR says nothing of style and goes
        // alone, the run standing across it.
        if let Some(code) = code {
            spans.extend(open.take().map(ended));
            let run = |style| window::Span { from: to, to, style };
            open = sgr::style(code).map(run);
        }
        rest = after;
    }
    text.push_str(rest);
    let to = at + text.len() as u64;
    spans.extend(open.map(|run| window::Span { to, ..run }));
    (text, spans)
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    use reovim_client_api::{
        BLUE, BOLD, DIM, GREEN, RED, RED_BOLD, YELLOW, window,
    };

    use super::read;

    /// One whole output through the reader, which carries nothing past
    /// its end.
    fn reading(said: &str, at: u64) -> (String, Vec<window::Span>) {
        let mut carry = String::new();
        let read = read(said, at, &mut carry);
        assert!(carry.is_empty(), "nothing of it was cut in two");
        read
    }

    /// One chunk of a following run, as [`super::Cli::said`] gives it:
    /// what the chunk before it left carried, then the chunk.
    fn chunk(
        carry: &mut String,
        said: &str,
        at: u64,
    ) -> (String, Vec<window::Span>) {
        carry.push_str(said);
        let whole = core::mem::take(carry);
        read(&whole, at, carry)
    }

    /// The seven a Driver under `/bin` writes, and the style each
    /// stands for: coreutils' listing, and sysutils' through its `sgr`.
    const CODES: [(&str, u64); 7] = [
        ("1;34", BLUE),
        ("32", GREEN),
        ("31", RED),
        ("1;31", RED_BOLD),
        ("1", BOLD),
        ("33", YELLOW),
        ("2", DIM),
    ];

    /// One span of the Buffer's bytes.
    const fn span(from: u64, to: u64, style: u64) -> window::Span {
        window::Span { from, to, style }
    }

    #[test]
    fn every_code_a_driver_writes_round_trips_to_its_style() {
        for (code, style) in CODES {
            let said = format!("one \x1b[{code}mtwo\x1b[0m three\n");
            let (text, spans) = reading(&said, 10);
            assert_eq!(text, "one two three\n", "no escape is left");
            assert_eq!(spans, [span(14, 17, style)], "where the run stood");
        }
    }

    #[test]
    fn each_name_of_a_listing_is_a_span_of_its_own() {
        let said = "\x1b[1;34mbin\x1b[0m  \x1b[32mls\x1b[0m  plain\n";
        let (text, spans) = reading(said, 0);
        assert_eq!(text, "bin  ls  plain\n");
        let shown = vec![span(0, 3, BLUE), span(5, 7, GREEN)];
        assert_eq!(spans, shown, "what was written plain is no span");
    }

    #[test]
    fn a_run_a_driver_wrote_without_color_is_no_span() {
        let (text, spans) = reading("a  b  sub\n", 0);
        assert_eq!(text, "a  b  sub\n");
        assert_eq!(spans, [], "nothing to take out and nothing to color");
    }

    #[test]
    fn a_code_that_stands_for_no_style_ends_the_run_and_is_dropped() {
        let (text, spans) = reading("\x1b[7mone\x1b[0m two\n", 0);
        assert_eq!(text, "one two\n", "the escape goes either way");
        assert_eq!(spans, [], "a style the Client does not name is none");
    }

    #[test]
    fn a_sequence_that_is_no_style_goes_alone_and_takes_no_text_with_it() {
        // `\x1b[2K` clears a row and says nothing of style: it ends at
        // its own final byte and the text on either side of it stands.
        let (text, spans) = reading("one\x1b[2Ktwo\x1b[32mthree\x1b[0m\n", 0);
        assert_eq!(text, "onetwothree\n", "nothing between was eaten");
        assert_eq!(spans, [span(6, 11, GREEN)], "the run after it");
    }

    #[test]
    fn an_escape_two_chunks_were_cut_between_is_read_with_the_second() {
        let mut carry = String::new();
        let (text, spans) = chunk(&mut carry, "one\x1b[3", 0);
        assert_eq!(text, "one", "no half of an escape is text");
        assert_eq!(spans, []);
        let (text, spans) = chunk(&mut carry, "2mtwo\x1b[0m\n", 3);
        assert_eq!(text, "two\n", "the escape was whole with this chunk");
        assert_eq!(spans, [span(3, 6, GREEN)]);
        assert!(carry.is_empty(), "and nothing is held for the next");
    }

    #[test]
    fn a_second_colour_ends_the_run_the_first_opened() {
        // A Driver never nests a run, so a colour before the reset is
        // where the run before it ended.
        let (text, spans) = reading("\x1b[32ma\x1b[31mb\x1b[0m\n", 0);
        assert_eq!(text, "ab\n");
        let shown = vec![span(0, 1, GREEN), span(1, 2, RED)];
        assert_eq!(spans, shown, "neither run is lost");
    }

    #[test]
    fn a_run_the_output_ends_inside_is_a_span_to_the_end() {
        let (text, spans) = reading("\x1b[32mgreen\n", 0);
        assert_eq!(text, "green\n", "a Driver that wrote no reset");
        assert_eq!(spans, [span(0, 6, GREEN)]);
    }
}
