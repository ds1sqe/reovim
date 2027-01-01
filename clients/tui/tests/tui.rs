//! The tui on a Kernel with fs and text, beside a second Client, over
//! a stub Plugin.
//!
//! The stub is a Module the Client loaded: it registers the one cell a
//! Plugin serves, `view`, takes the keys it has not taken and answers
//! the View a test scripted. So each case judges only what the tui
//! owns: the keys it writes, the size it writes, the View laid out over
//! its own copy of the text that View names, the status row, the watch,
//! and the code it leaves with. What a key means is the Plugin's, and
//! the nvim corpus in plugins/vim judges that; the region's swap is
//! `dev`'s, and clients/core/tests/dev.rs judges that.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use reovim_client::dev::{self, Clip, Table};
use reovim_client::{Client, Host, ROOT};
use reovim_client_api::{
    BAR, BLOCK, BLUE, GREEN, Key, MATCH, NONE, RED, SELECTION, display, looks,
    open, window,
};
use reovim_client_region::{Region, Surface};
use reovim_client_tui::{Frame, Step, Tui};
use reovim_kernel_interface::{
    Booted, Calls, Decl, Driver, DriverId, Error, Flags, Handle, Hash, Module,
    Rd, Reply, Rights,
};
use reovim_rig::{Limits, Rig, buffer_over, shown};
use reovim_sdk::{cell, decode, encode, log, ops, sgr};
use reovim_text_api::{history, publish, text};

/// What a scripted Plugin does with the next key.
#[derive(Clone, Debug)]
enum Act {
    /// That View to the region, over the Buffer it shows.
    Show(window::View),
    /// `text` in place of `len` bytes at `at`, on its Buffer.
    Edit(u64, u64, String),
    /// The head one revision back, then that View.
    Undo(window::View),
    /// The head published to its source.
    Save,
    /// The draft written to that file, which names a Buffer over
    /// nothing.
    SaveAs(String),
    /// That file made under the root, as the fs Module makes one.
    Make(String),
    /// A second Buffer over nothing holding that text: the Views it
    /// shows from then on name that one.
    Second(String),
    /// Leave with that code.
    Exit(u8),
    Refuse(Error),
}

/// What the stub was told and what it is to do next.
#[derive(Default)]
struct Script {
    /// What the region was opened with.
    ask: Option<open::Ask>,
    size: Option<window::Size>,
    /// Its own Buffer, and the handle it holds on it.
    buffer: Option<Rd>,
    h: Option<Handle>,
    /// The rd the Views it shows name: its own Buffer until a second
    /// one takes its place.
    shows: Option<Rd>,
    /// Every key it took, in order.
    keys: Vec<Key>,
    acts: VecDeque<Act>,
    frame_error: Option<Error>,
    event: Option<(Rd, u64)>,
    /// The View it answers now.
    view: Option<window::View>,
}

impl Script {
    /// One key taken, and the act it was scripted for.
    fn took(&mut self, key: Key) -> Option<Act> {
        self.keys.push(key);
        self.acts.pop_front()
    }
}

/// What a stub holds: its script, and the `view` cell it serves.
#[derive(Default)]
struct Held {
    script: RefCell<Script>,
    /// The `view` cell it serves and the cells of `/self/dev`.
    surface: Surface,
}

/// A Plugin of scripted calls. The state is shared, so a test writes
/// the script and reads what was recorded while the Host holds the
/// Module itself.
#[derive(Clone, Default)]
struct Stub(Rc<Held>);

impl Stub {
    /// Its Module and its one Driver, for a table to give.
    fn booted(&self) -> Booted {
        let stub = Rc::new(self.clone());
        Booted { module: stub.clone(), drivers: vec![stub] }
    }

    /// What it does with the next key.
    fn will(&self, act: Act) {
        self.0.script.borrow_mut().acts.push_back(act);
    }

    /// The keys it took, in order.
    fn pressed(&self) -> Vec<Key> {
        self.0.script.borrow().keys.clone()
    }

    /// The sizes it was written, in order: the one it started with and
    /// every one after it.
    fn sizes(&self) -> Vec<(u64, u64)> {
        let size = self.0.script.borrow().size.clone();
        size.map(|size| (size.cols, size.rows)).into_iter().collect()
    }

    /// What the region was opened with.
    fn started(&self) -> open::Ask {
        self.0.script.borrow().ask.clone().unwrap()
    }

    /// Its own Buffer, which the Views it shows name until a second
    /// one takes its place.
    fn buffer(&self) -> Rd {
        self.0.script.borrow().buffer.unwrap()
    }

    /// The cells of `/self/dev` it holds.
    fn region(&self) -> &Region {
        self.0.surface.region().unwrap()
    }

    /// That View over the Buffer the stub shows: a Plugin names the rd
    /// its View is in the bytes of, and the test says the rest.
    fn over(&self, view: &window::View) -> window::View {
        let mut view = view.clone();
        view.over = self.0.script.borrow().shows.unwrap_or(NONE);
        view
    }

    /// One frame: the keys it has not taken, each with the act it was
    /// given for it, and the View it shows now.
    fn framed(&self, ctx: &dyn Calls) -> Result<Vec<u8>, Error> {
        let keys = self.region().keys(ctx)?;
        for key in keys.iter().filter_map(|press| Key::of(press.key)) {
            let act = self.0.script.borrow_mut().took(key);
            act.map_or(Ok(()), |act| self.act(ctx, &act))?;
        }
        self.watched(ctx)?;
        if let Some(error) = self.0.script.borrow().frame_error {
            return Err(error);
        }
        let held = self.region().size(ctx)?;
        let mut script = self.0.script.borrow_mut();
        script.size = Some(held);
        Ok(script.view.as_ref().map(encode).unwrap_or_default())
    }

    fn watched(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let Some((rd, cursor)) = self.0.script.borrow().event else {
            return Ok(());
        };
        let (events, since) = ops::since(ctx, cursor)?;
        self.0.script.borrow_mut().event = Some((rd, since));
        if events.iter().any(|event| event.rd == rd) {
            return Err(Error::Stale);
        }
        Ok(())
    }

    /// The one act, performed.
    fn act(&self, mut ctx: &dyn Calls, act: &Act) -> Result<(), Error> {
        let h = self.0.script.borrow().h.unwrap();
        match act {
            Act::Show(view) => {
                let shown = self.over(view);
                self.0.script.borrow_mut().view = Some(shown);
                Ok(())
            }
            Act::Edit(at, len, text) => {
                let edit =
                    text::Edit { at: *at, len: *len, text: text.clone() };
                text::Call(&mut ctx, h).replace(edit)
            }
            Act::Undo(view) => {
                history::Call(&mut ctx, h).undo()?;
                let shown = self.over(view);
                self.0.script.borrow_mut().view = Some(shown);
                Ok(())
            }
            Act::Save => publish::Call(&mut ctx, h).save(),
            Act::SaveAs(name) => {
                let path = format!("/module/fs/root/{name}");
                let target = cell::resolve(ctx, ROOT, &path)?;
                publish::Call(&mut ctx, h).save_as(target)
            }
            Act::Make(name) => {
                let root = cell::resolve(ctx, ROOT, "/module/fs/root")?;
                let input = encode(name);
                ops::call_by_name(ctx, root, "create", input).map(|_| ())
            }
            Act::Second(text) => self.second(ctx, text),
            Act::Refuse(error) => Err(*error),
            Act::Exit(code) => self.region().ends(ctx, *code),
        }
    }

    /// A Buffer of its own over nothing, holding `text`: what a Plugin
    /// drawing something that is not the Client's file makes.
    fn second(&self, mut ctx: &dyn Calls, text: &str) -> Result<(), Error> {
        let buffer = buffer_over(ctx, None)?;
        let h = ctx.open(buffer, Rights::READ.union(Rights::WRITE))?;
        let edit = text::Edit { at: 0, len: 0, text: String::from(text) };
        text::Call(&mut ctx, h).replace(edit)?;
        self.0.script.borrow_mut().shows = Some(buffer);
        Ok(())
    }
}

impl Module for Stub {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.0.surface.start(ctx, home)?;
        let ask = self.region().ask(ctx)?;
        let source = (ask.target != NONE).then_some(ask.target);
        let buffer = buffer_over(ctx, source)?;
        let h = ctx.open(buffer, Rights::READ.union(Rights::WRITE))?;
        let script = &mut *self.0.script.borrow_mut();
        script.ask = Some(ask);
        (script.buffer, script.shows) = (Some(buffer), Some(buffer));
        script.h = Some(h);
        Ok(())
    }
}

impl Driver for Stub {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        _: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.0.surface.read(at, len, || self.framed(ctx))
    }
}

/// A View over the whole text, with a block cursor at that byte. The
/// rd it is in the bytes of is the stub's to fill in.
fn view(cursor: u64, status: &str) -> window::View {
    window::View { cursor, ..shown(NONE, status) }
}

/// A styled span of bytes.
const fn span(from: u64, to: u64, style: u64) -> window::Span {
    window::Span { from, to, style }
}

/// The tui over `rig` with one stub Plugin for whatever the region is
/// asked to show, opened over `file`: the tui, the stub and the Host
/// they stand on, which is what reads the cells the tui writes.
fn hosted(rig: &Rig, file: Option<&str>) -> (Tui, Stub, Rc<Host>) {
    let stub = Stub::default();
    let one = stub.clone();
    let table: Table =
        Box::new(move |_| Some((String::from("stub"), one.booted())));
    let host = rig.host();
    let dev =
        dev::boot(&host, table, Clip::none(), "", file, None, "").unwrap();
    // Source projection fixtures retain nvim's full text width.
    let option =
        cell::resolve(&host.own(), dev, "display/0/options/scrollbar").unwrap();
    ops::put(&host.own(), option, b"0\n".to_vec()).unwrap();
    (Tui::open(host.clone(), dev).unwrap(), stub, host)
}

/// As [`hosted`], for the cases that need no Host of their own.
fn over(rig: &Rig, file: Option<&str>) -> (Tui, Stub) {
    let (tui, stub, _) = hosted(rig, file);
    (tui, stub)
}

/// One key, `act` what the stub does for it. The key itself is the
/// stub's to ignore: what a key means is the Plugin's.
fn press(tui: &mut Tui, stub: &Stub, act: Act) -> Result<Step, Error> {
    stub.will(act);
    tui.key(Key::Char('.'))
}

/// The frame at the size the app always asks for.
fn frame(tui: &mut Tui) -> Frame {
    tui.frame(80, 24).unwrap()
}

fn buffer_of(client: &mut Client, tui: &Tui) -> Rd {
    let buffer = tui.over().unwrap();
    let name = client.name(buffer).unwrap();
    assert_eq!(client.resolve(&format!("/module/text/{name}")), Ok(buffer));
    buffer
}

fn assert_lines(frame: &Frame, expected: &[&str]) {
    let end = frame.lines.len() - usize::from(!frame.status.is_empty());
    let body: Vec<_> = frame.lines[..end].iter().map(String::as_str).collect();
    assert_eq!(&body[..expected.len()], expected);
    assert!(body[expected.len()..].iter().all(|line| line.is_empty()));
}

/// The rds the `handle` lines of `/sys/core` name: every handle the
/// Kernel holds, whoever holds it.
fn handled(client: &mut Client) -> Vec<u64> {
    let core = client.resolve("/sys/core").unwrap();
    let text = String::from_utf8(client.read_all(core).unwrap()).unwrap();
    text.lines()
        .filter_map(|line| line.strip_prefix("handle "))
        .filter_map(|line| {
            line.split(' ').nth(2)?.strip_prefix("rd=")?.parse().ok()
        })
        .collect()
}

/// How many handles are open on `rd`, as the Kernel's core says.
fn open_on(client: &mut Client, rd: Rd) -> usize {
    handled(client).iter().filter(|on| **on == rd.0).count()
}

#[test]
fn the_region_the_tui_opened_is_the_file_it_was_given() {
    let rig = Rig::new("opened");
    rig.file("note", b"first\n");
    let (tui, stub) = over(&rig, Some("note"));
    let mut other = rig.client();
    // The tui was the first to connect: session 1, its one client. It
    // writes nothing into its client rd; what this Client serves is
    // `ls /self/dev`, which clients/core judges.
    let clients = other.resolve("/session/1/client").unwrap();
    assert_eq!(other.children(clients).unwrap().len(), 1);

    let ask = stub.started();
    let note = other.resolve("/module/fs/root/note").unwrap();
    assert_eq!(ask.target, note, "the file the region is on");
    assert_eq!(ask.name, "", "a file that is there needs no making");
    assert_eq!(ask.line, 0);
    assert_eq!(stub.sizes(), [(80, 23)], "the size it started at");
    assert_eq!(tui.over(), None, "nothing laid out until a View names it");
}

#[test]
fn a_size_the_tui_has_not_written_is_written_before_the_frame() {
    let rig = Rig::new("resize");
    rig.file("note", b"first\n");
    let (mut tui, stub) = over(&rig, Some("note"));
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(0, ""))),
        Ok(Step::Changed)
    );
    assert_eq!(stub.sizes(), [(80, 23)], "the size it started at");
    frame(&mut tui);
    assert_eq!(stub.sizes(), [(80, 23)], "and the app asked for that one");
    tui.frame(40, 10).unwrap();
    tui.frame(40, 10).unwrap();
    assert_eq!(stub.sizes(), [(40, 9)], "the status row is not its");
}

#[test]
fn a_view_is_laid_out_over_the_tui_s_own_text() {
    let rig = Rig::new("layout");
    rig.file("note", "a\tb\n한글x\nlast\n".as_bytes());
    let (mut tui, stub) = over(&rig, Some("note"));
    // The cursor on `b`, the second line's name selected, `x` a match.
    let mut shown = view(2, "-- VISUAL LINE --");
    shown.spans = vec![span(4, 10, SELECTION), span(10, 11, MATCH)];
    assert_eq!(press(&mut tui, &stub, Act::Show(shown)), Ok(Step::Changed));
    let frame = frame(&mut tui);
    assert_lines(&frame, &["a       b", "한글x", "last"]);
    assert_eq!(frame.cursor, (0, 8), "the cell after the tab");
    let runs = [
        display::Run { from: 0, to: 6, style: sgr::look(SELECTION) },
        display::Run { from: 6, to: 7, style: sgr::look(MATCH) },
    ];
    assert_eq!(frame.runs[1], runs, "a wide char is two bytes, one look each");

    // The right mark leaves one cell of the second wide glyph exposed.
    let mut shown = view(12, "");
    shown.top = 5;
    assert_eq!(press(&mut tui, &stub, Act::Show(shown)), Ok(Step::Changed));
    let frame = tui.frame(4, 3).unwrap();
    assert_lines(&frame, &["한 ›", "last"]);
    assert_eq!(frame.cursor, (1, 0));
}

#[test]
fn a_span_of_any_other_style_reaches_the_frame_with_its_look() {
    let rig = Rig::new("styled");
    rig.file("note", "bin  ls\n한글x\n".as_bytes());
    let (mut tui, stub) = over(&rig, Some("note"));
    // The two names of the first row and a wide one of the second, in
    // looks the tui does not draw itself.
    let mut shown = view(0, "");
    shown.spans = vec![span(0, 3, BLUE), span(5, 7, GREEN), span(8, 14, RED)];
    assert_eq!(press(&mut tui, &stub, Act::Show(shown)), Ok(Step::Changed));
    let frame = frame(&mut tui);
    let row0 = [
        display::Run { from: 0, to: 3, style: sgr::look(BLUE) },
        display::Run { from: 5, to: 7, style: sgr::look(GREEN) },
    ];
    assert_eq!(frame.runs[0], row0, "each run of a row, in bytes");
    let row1 = [display::Run { from: 0, to: 6, style: sgr::look(RED) }];
    assert_eq!(frame.runs[1], row1, "a wide char is two of its own bytes");
}

#[test]
fn a_view_over_another_buffer_is_laid_out_over_that_one() {
    let rig = Rig::new("over");
    rig.file("note", b"first\n");
    let (mut tui, stub) = over(&rig, Some("note"));
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(0, ""))),
        Ok(Step::Changed)
    );
    let own = tui.over().unwrap();
    assert_lines(&frame(&mut tui), &["first"]);

    // A Buffer of the Plugin's own, over nothing: the View names it,
    // and the tui lays out over that instead.
    let second = Act::Second("listing\nhere\n".into());
    assert_eq!(press(&mut tui, &stub, second), Ok(Step::Same), "nothing shown");
    let shown = Act::Show(view(8, "-- LIST --"));
    assert_eq!(press(&mut tui, &stub, shown), Ok(Step::Changed));
    let laid = tui.over().unwrap();
    assert_ne!(laid, own, "another rd than the one it started over");
    let frame = frame(&mut tui);
    assert_lines(&frame, &["listing", "here"]);
    // A Buffer over nothing adds no name: the region is the rd it was
    // opened on, and the revisions are the laid Buffer's.
    assert_eq!(frame.status, "note  2:1  r2[+]   -- LIST --");

    // And what was laid before is let go.
    let mut other = rig.client();
    assert_eq!(open_on(&mut other, own), 1, "only the Plugin's own handle");
}

#[test]
fn the_cursor_s_shape_says_which_cell_of_a_tab_it_takes() {
    let rig = Rig::new("shape");
    rig.file("note", b"\tx\n");
    let (mut tui, stub) = over(&rig, Some("note"));
    let shown = view(0, "");
    assert_eq!(press(&mut tui, &stub, Act::Show(shown)), Ok(Step::Changed));
    let normal = frame(&mut tui);
    assert_eq!(normal.cursor, (0, 7), "a block is on the tab's last cell");
    assert_eq!(normal.shape, BLOCK, "and the app draws it as one");

    let mut shown = view(0, "-- INSERT --");
    shown.shape = BAR;
    assert_eq!(press(&mut tui, &stub, Act::Show(shown)), Ok(Step::Changed));
    let inserting = frame(&mut tui);
    assert_eq!(inserting.cursor, (0, 0), "a bar stands before the tab");
    assert_eq!(inserting.shape, BAR);
}

#[test]
fn the_status_row_is_the_tui_s_own() {
    let rig = Rig::new("status");
    rig.file("note", "한글\nx\n".as_bytes());
    let (mut tui, stub) = over(&rig, Some("note"));
    // Nothing is laid out before the first View, so there are no
    // revisions to name; the region is the file it was opened on.
    assert_eq!(frame(&mut tui).status, "note  1:1  r0   ", "before a show");
    let shown = Act::Show(view(8, "-- INSERT --"));
    assert_eq!(press(&mut tui, &stub, shown), Ok(Step::Changed));
    let status = frame(&mut tui).status;
    assert_eq!(status, "note  2:2  r1   -- INSERT --", "the cursor in chars");
    let edit = Act::Edit(0, 0, "y".into());
    assert_eq!(press(&mut tui, &stub, edit), Ok(Step::Changed));
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(9, ""))),
        Ok(Step::Changed)
    );
    assert_eq!(frame(&mut tui).status, "note  2:2  r2[+]   ", "unsaved");
    assert_eq!(press(&mut tui, &stub, Act::Save), Ok(Step::Changed));
    assert_eq!(frame(&mut tui).status, "note  2:2  r2   ", "written");
    assert_eq!(rig.disk("note"), "y한글\nx\n".as_bytes());
}

#[test]
fn a_plugin_that_never_shows_draws_an_empty_frame() {
    let rig = Rig::new("quiet");
    rig.file("note", b"first\n");
    let (mut tui, _) = over(&rig, Some("note"));
    let frame = frame(&mut tui);
    assert_lines(&frame, &[]);
    assert_eq!(frame.cursor, (0, 0));
    assert_eq!(frame.status, "note  1:1  r0   ", "the status row is the tui's");
    assert_eq!(tui.key(Key::Char('x')), Ok(Step::Same));
}

#[test]
fn the_exit_code_is_the_plugin_s() {
    let rig = Rig::new("exit");
    rig.file("note", b"first\n");
    let (mut tui, stub) = over(&rig, Some("note"));
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(0, ""))),
        Ok(Step::Changed)
    );
    assert_eq!(press(&mut tui, &stub, Act::Exit(3)), Ok(Step::Quit(3)));
    assert_eq!(tui.tick(), Ok(Step::Quit(3)), "and it stays gone");
}

#[test]
fn keys_change_the_draft_and_save_reaches_disk() {
    let rig = Rig::new("keys");
    rig.file("note", b"first\n");
    let (mut tui, stub) = over(&rig, Some("note"));
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(0, ""))),
        Ok(Step::Changed)
    );
    let mut other = rig.client();
    let buffer = buffer_of(&mut other, &tui);

    let edit = Act::Edit(0, 0, "x".into());
    assert_eq!(press(&mut tui, &stub, edit), Ok(Step::Changed));
    assert_eq!(other.read_all(buffer).unwrap(), b"xfirst\n");
    assert_eq!(rig.disk("note"), b"first\n", "disk waits for save");
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(1, ""))),
        Ok(Step::Changed)
    );
    assert_lines(&frame(&mut tui), &["xfirst"]);
    assert_eq!(tui.tick(), Ok(Step::Same), "its own edits change nothing");
    assert_eq!(press(&mut tui, &stub, Act::Save), Ok(Step::Changed));
    assert_eq!(rig.disk("note"), b"xfirst\n");
    assert!(frame(&mut tui).status.starts_with("note  1:2  r2   "));
}

#[test]
fn undo_and_redo_walk_the_revisions() {
    let rig = Rig::new("undo");
    rig.file("note", b"first\n");
    let (mut tui, stub) = over(&rig, Some("note"));
    let edit = Act::Edit(0, 0, "x".into());
    assert_eq!(press(&mut tui, &stub, edit), Ok(Step::Same));
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(0, ""))),
        Ok(Step::Changed)
    );
    assert_lines(&frame(&mut tui), &["xfirst"]);
    let undo = Act::Undo(view(0, ""));
    assert_eq!(press(&mut tui, &stub, undo), Ok(Step::Changed));
    let frame = frame(&mut tui);
    assert_lines(&frame, &["first"]);
    assert_eq!(frame.status, "note  1:1  r1   ", "and the revision with it");
}

#[test]
fn a_write_from_another_client_reaches_the_tui_s_own_copy() {
    let rig = Rig::new("modify");
    rig.file("note", b"first\n");
    let (mut tui, stub) = over(&rig, Some("note"));
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(0, ""))),
        Ok(Step::Changed)
    );
    let mut other = rig.client();
    let buffer = buffer_of(&mut other, &tui);

    assert_eq!(tui.tick(), Ok(Step::Same));
    other.write_all(buffer, b"other\nlines".to_vec()).unwrap();
    assert_eq!(tui.tick(), Ok(Step::Changed), "the tui read it again");
    assert_eq!(tui.tick(), Ok(Step::Same));
    let frame = frame(&mut tui);
    assert_lines(&frame, &["other", "lines"]);
    assert!(frame.status.contains("[+]"), "{}", frame.status);
}

#[test]
fn a_tui_behind_a_full_ring_reads_everything_again() {
    let rig =
        Rig::with("overflow", Limits { watch_ring: 2, ..Limits::default() });
    rig.file("note", b"first\n");
    let (mut tui, stub) = over(&rig, Some("note"));
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(0, ""))),
        Ok(Step::Changed)
    );
    let mut other = rig.client();
    let buffer = buffer_of(&mut other, &tui);
    for text in [b"one".as_slice(), b"two", b"three"] {
        other.write_all(buffer, text.to_vec()).unwrap();
    }
    assert_eq!(tui.tick(), Ok(Step::Changed));
    assert_lines(&frame(&mut tui), &["three"]);
    assert!(frame(&mut tui).status.contains("r4[+]"));
}

#[test]
fn a_missing_file_is_a_region_over_nothing_that_keeps_its_name() {
    let rig = Rig::new("missing");
    let (mut tui, stub) = over(&rig, Some("none"));
    // Over nothing, but named: the Plugin is handed the name to make.
    let ask = stub.started();
    assert_eq!((ask.target, ask.name), (NONE, "none".to_string()));
    assert_eq!(frame(&mut tui).status, "none  1:1  r0   ");
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(0, ""))),
        Ok(Step::Changed)
    );
    assert_lines(&frame(&mut tui), &[""]);
    assert!(!rig.dir().join("none").exists(), "nothing on disk yet");

    let edit = Act::Edit(0, 0, "x\n".into());
    assert_eq!(press(&mut tui, &stub, edit), Ok(Step::Changed));
    assert!(!rig.dir().join("none").exists(), "nor after an edit");

    // The Plugin makes the file and its Buffer goes on as that file's:
    // the tui follows the source it took.
    assert_eq!(
        press(&mut tui, &stub, Act::Make("none".into())),
        Ok(Step::Same)
    );
    let named = Act::SaveAs("none".into());
    assert_eq!(press(&mut tui, &stub, named), Ok(Step::Changed));
    assert_eq!(rig.disk("none"), b"x\n");
    assert_eq!(frame(&mut tui).status, "none  1:1  r2   ");
}

#[test]
fn the_tui_names_the_laid_rd_when_it_takes_a_source() {
    let rig = Rig::new("unnamed");
    let (mut tui, stub) = over(&rig, None);
    assert_eq!(frame(&mut tui).status, "[No Name]  1:1  r0   ");
    let ask = stub.started();
    assert_eq!((ask.target, ask.name), (NONE, String::new()), "no rd, no name");
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(0, ""))),
        Ok(Step::Changed)
    );
    let edit = Act::Edit(0, 0, "hi\n".into());
    assert_eq!(press(&mut tui, &stub, edit), Ok(Step::Changed));
    assert_eq!(frame(&mut tui).status, "[No Name]  1:1  r2[+]   ");
    // `:w NAME` is the Plugin's, and the Buffer it saves goes on as
    // that file's: the tui follows it by name.
    assert_eq!(
        press(&mut tui, &stub, Act::Make("note".into())),
        Ok(Step::Same)
    );
    let named = Act::SaveAs("note".into());
    assert_eq!(press(&mut tui, &stub, named), Ok(Step::Changed));
    assert_eq!(rig.disk("note"), b"hi\n");
    assert_eq!(frame(&mut tui).status, "note  1:1  r2   ");
}

#[test]
fn every_key_the_tui_writes_reaches_the_plugin_once_in_order() {
    let rig = Rig::new("presses");
    rig.file("note", b"first\n");
    let (mut tui, stub) = over(&rig, Some("note"));
    let keys = [Key::Char('한'), Key::Ctrl('r'), Key::Esc, Key::Tab];
    for (n, key) in keys.iter().enumerate() {
        stub.will(Act::Show(view(n as u64, "")));
        assert_eq!(tui.key(*key), Ok(Step::Changed), "a show is a draw");
    }
    assert_eq!(stub.pressed(), keys, "every key, and nothing else");
    assert_eq!(tui.key(Key::Char('x')), Ok(Step::Same), "no show, no draw");
}

#[test]
fn the_frame_the_tui_answers_is_what_display_holds() {
    let rig = Rig::new("display");
    rig.file("note", "한글x\n".as_bytes());
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let ctx = host.own();
    let at = cell::resolve(&ctx, ROOT, "/self/dev/display/0/text").unwrap();
    let held = || -> display::Screen {
        decode(&ops::bytes(&ctx, at).unwrap()).unwrap()
    };

    // Nothing is drawn until the app asks for a frame.
    assert_eq!(ops::bytes(&ctx, at), Ok(Vec::new()));
    press(&mut tui, &stub, Act::Show(view(0, "-- INSERT --"))).unwrap();
    let frame = tui.frame(80, 24).unwrap();
    let screen = held();

    // What the terminal was asked for, and the frame it was answered:
    // one `Line` a row the Plugin showed, its text the frame's own,
    // the status apart.
    assert_eq!(screen.rows, 24);
    let info = |name: &str| {
        let path = format!("/self/dev/display/0/info/{name}");
        cell::resolve(&ctx, ROOT, &path).unwrap()
    };
    let fact = |at: Rd| ops::bytes(&ctx, at).unwrap();
    assert_eq!(fact(info("rows")), b"24\n", "the whole terminal");
    assert_eq!(fact(info("cols")), b"80\n");
    let texts: Vec<String> =
        screen.lines.iter().map(|line| line.text.clone()).collect();
    assert_eq!(texts, frame.lines, "the rows the Plugin showed");
    assert_eq!(screen.status, frame.status);

    // The cursor is the frame's own, turned from cells to bytes.
    assert_eq!((screen.row, screen.col), (0, 0));
    assert_eq!((screen.shape, frame.shape), (BLOCK, BLOCK));

    // A frame nobody asked for leaves the display as it was; the one
    // asked for redraws it.
    press(&mut tui, &stub, Act::Show(view(6, ""))).unwrap();
    assert_eq!(held(), screen, "a frame nobody asked for");
    tui.frame(80, 24).unwrap();
    assert_ne!(held(), screen);
    assert_eq!(held().col, 6, "the x, two wide chars along, in bytes");

    // A resize follows in the facts too.
    tui.frame(40, 10).unwrap();
    assert_eq!(fact(info("rows")), b"10\n");
    assert_eq!(fact(info("cols")), b"40\n");
}

#[test]
fn a_selection_and_a_match_reach_the_display_s_runs() {
    let rig = Rig::new("display-runs");
    rig.file("note", "bin  ls\n한글x\n".as_bytes());
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let ctx = host.own();
    let at = cell::resolve(&ctx, ROOT, "/self/dev/display/0/text").unwrap();
    let held = || -> display::Screen {
        decode(&ops::bytes(&ctx, at).unwrap()).unwrap()
    };

    // A selection through the first row's newline and a match on the
    // second row's `x`: neither has anywhere to stand in the record
    // `08.0` replaces, `cells: [u64; 65536]` holding one scalar a cell
    // and no style at all, so this failed before it with nowhere to
    // put a run; here each lands on the right bytes of its own line.
    let mut shown = view(0, "");
    shown.spans = vec![span(0, 8, SELECTION), span(14, 15, MATCH)];
    press(&mut tui, &stub, Act::Show(shown)).unwrap();
    tui.frame(80, 24).unwrap();
    let screen = held();

    assert_eq!(screen.lines[0].text, "bin  ls");
    assert_eq!(
        screen.lines[0].runs,
        [display::Run { from: 0, to: 8, style: sgr::look(SELECTION) }],
        "through the line's own newline, one byte past its text"
    );
    assert_eq!(screen.lines[1].text, "한글x");
    assert_eq!(
        screen.lines[1].runs,
        [display::Run { from: 6, to: 7, style: sgr::look(MATCH) }],
        "the match on `x`, in the bytes of its own line"
    );
}

/// `text` shown with `spans` over it, row 0's runs once drawn: what a
/// later span left over an earlier one, in the bytes of its own line.
fn overlap(
    name: &str,
    text: &str,
    spans: Vec<window::Span>,
) -> Vec<display::Run> {
    let rig = Rig::new(name);
    rig.file("note", format!("{text}\n").as_bytes());
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let ctx = host.own();
    let at = cell::resolve(&ctx, ROOT, "/self/dev/display/0/text").unwrap();
    let mut shown = view(0, "");
    shown.spans = spans;
    press(&mut tui, &stub, Act::Show(shown)).unwrap();
    tui.frame(80, 24).unwrap();
    let screen: display::Screen =
        decode(&ops::bytes(&ctx, at).unwrap()).unwrap();
    assert_eq!(screen.lines[0].text, text);
    screen.lines[0].runs.clone()
}

#[test]
fn a_selection_keeps_an_underlying_match_attribute() {
    let spans = vec![span(0, 3, MATCH), span(1, 7, SELECTION)];
    let runs = overlap("overlap-begins", "bin  ls", spans);
    let combined =
        reovim_sdk::look::over(sgr::look(MATCH), sgr::look(SELECTION));
    let expected = [
        display::Run { from: 0, to: 1, style: sgr::look(MATCH) },
        display::Run { from: 1, to: 3, style: combined },
        display::Run { from: 3, to: 7, style: sgr::look(SELECTION) },
    ];
    assert_eq!(runs, expected);
}

#[test]
fn a_selection_keeps_an_inside_match_attribute() {
    let spans = vec![span(3, 5, MATCH), span(0, 10, SELECTION)];
    let runs = overlap("overlap-inside", "0123456789", spans);
    let combined =
        reovim_sdk::look::over(sgr::look(MATCH), sgr::look(SELECTION));
    let expected = [
        display::Run { from: 0, to: 3, style: sgr::look(SELECTION) },
        display::Run { from: 3, to: 5, style: combined },
        display::Run { from: 5, to: 10, style: sgr::look(SELECTION) },
    ];
    assert_eq!(runs, expected);
}

#[test]
fn partial_overlap_combines_only_the_intersection() {
    let spans = vec![span(0, 6, MATCH), span(4, 10, SELECTION)];
    let runs = overlap("overlap-partial", "0123456789", spans);
    let combined =
        reovim_sdk::look::over(sgr::look(MATCH), sgr::look(SELECTION));
    let expected = [
        display::Run { from: 0, to: 4, style: sgr::look(MATCH) },
        display::Run { from: 4, to: 6, style: combined },
        display::Run { from: 6, to: 10, style: sgr::look(SELECTION) },
    ];
    assert_eq!(runs, expected);
}

#[test]
fn a_later_foreground_wins_and_unset_attributes_show_through() {
    let spans = vec![span(0, 3, BLUE), span(1, 2, GREEN)];
    let runs = overlap("overlap-foreground", "abc", spans);
    let expected = [
        display::Run { from: 0, to: 1, style: sgr::look(BLUE) },
        display::Run {
            from: 1,
            to: 2,
            style: reovim_sdk::look::BOLD | sgr::look(GREEN),
        },
        display::Run { from: 2, to: 3, style: sgr::look(BLUE) },
    ];
    assert_eq!(runs, expected);
}

fn retiring_drafts(name: &str) -> (Rig, Tui, Stub, Rc<Host>, Rd, Rd) {
    let rig = Rig::new(name);
    let (mut tui, stub, host) = hosted(&rig, None);
    let ctx = host.own();
    let old = reovim_client_region::drafted(&ctx, None).unwrap();
    let new = reovim_client_region::drafted(&ctx, None).unwrap();
    ops::put(&ctx, old, b"old".to_vec()).unwrap();
    ops::put(&ctx, new, b"new".to_vec()).unwrap();
    assert_eq!(ops::bytes(&ctx, old).unwrap(), b"old");
    stub.0.script.borrow_mut().shows = Some(old);
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(0, ""))),
        Ok(Step::Changed)
    );
    assert_eq!(tui.over(), Some(old));
    assert_lines(&frame(&mut tui), &["old"]);
    let list = cell::resolve(&ctx, ROOT, "/self/dev/buffers").unwrap();
    ops::call_by_name(&ctx, list, "close", encode(&old)).unwrap();
    assert_eq!(ops::info(&ctx, old), Err(Error::Invalid));
    assert!(!ops::children(&ctx, list).unwrap().contains(&old));
    (rig, tui, stub, host, old, new)
}

#[test]
fn a_new_view_replaces_a_closed_laid_draft() {
    let (_rig, mut tui, stub, _host, _old, new) =
        retiring_drafts("tui-retired-view");
    stub.0.script.borrow_mut().shows = Some(new);
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(0, "new"))),
        Ok(Step::Changed)
    );
    assert_eq!(tui.over(), Some(new));
    assert_lines(&frame(&mut tui), &["new"]);
}

#[test]
fn refusal_while_processing_keys_or_frames_preserves_unsaved_text() {
    let rig = Rig::new("refused-plugin");
    rig.file("note", b"first");
    let (mut tui, stub) = over(&rig, Some("note"));
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    press(&mut tui, &stub, Act::Edit(0, 0, "my ".into())).unwrap();
    assert_lines(&frame(&mut tui), &["my first"]);
    let mut selected = view(2, "");
    selected.spans = vec![span(0, 2, SELECTION)];
    press(&mut tui, &stub, Act::Show(selected)).unwrap();
    let before = frame(&mut tui);
    assert_eq!(
        before.runs[0],
        [display::Run { from: 0, to: 2, style: sgr::look(SELECTION) }]
    );
    press(&mut tui, &stub, Act::Refuse(Error::Denied)).unwrap();
    let refused = frame(&mut tui);
    assert_lines(&refused, &["my first"]);
    assert_eq!(refused.status, "frame window: Denied");
    assert_eq!(refused.runs[0], before.runs[0]);
    assert_eq!(refused.cursor, before.cursor);
    stub.0.script.borrow_mut().frame_error = Some(Error::Gone);
    tui.tick().unwrap();
    let kept = frame(&mut tui);
    assert_lines(&kept, &["my first"]);
    assert!(kept.status.ends_with(": Gone"));
    assert_eq!(tui.tick(), Ok(Step::Same));
    assert_eq!(tui.tick(), Ok(Step::Same));
    stub.0.script.borrow_mut().frame_error = None;
    tui.tick().unwrap();
    let mut other = rig.client();
    let entries = reovim_client::log::tail(&mut other, 0).unwrap();
    assert!(
        entries
            .iter()
            .any(|entry| entry.text().ends_with(": Gone (3 occurrences)"))
    );
    press(&mut tui, &stub, Act::Edit(0, 0, "still ".into())).unwrap();
    assert_lines(&frame(&mut tui), &["still my first"]);
    assert_eq!(rig.disk("note"), b"first");
}

#[test]
fn a_plugin_refusing_a_watched_event_can_process_the_next_key() {
    let rig = Rig::new("plugin-event-refused");
    rig.file("note", b"preserved");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    press(&mut tui, &stub, Act::Edit(0, 0, "unsaved ".into())).unwrap();
    assert_lines(&frame(&mut tui), &["unsaved preserved"]);
    let ctx = host.own();
    let rows =
        cell::resolve(&ctx, ROOT, "/self/dev/display/0/info/rows").unwrap();
    let h = ops::watch(&ctx, rows).unwrap();
    let (_, since) = ops::since(&ctx, 0).unwrap();
    stub.0.script.borrow_mut().event = Some((rows, since));
    ops::put(&ctx, rows, b"25\n".to_vec()).unwrap();
    tui.tick().unwrap();
    let held = frame(&mut tui);
    assert!(held.status.ends_with(": Stale"));
    assert_lines(&held, &["unsaved preserved"]);
    press(&mut tui, &stub, Act::Edit(0, 0, "still ".into())).unwrap();
    assert_lines(&frame(&mut tui), &["still unsaved preserved"]);
    ops::close(&ctx, h).unwrap();
}

#[test]
fn a_retired_resource_event_keeps_the_last_frame() {
    let (_rig, mut tui, _stub, _host, _old, _new) =
        retiring_drafts("tui-current-gone");
    tui.tick().unwrap();
    let held = frame(&mut tui);
    assert_lines(&held, &["old"]);
    assert!(held.status.ends_with(": Gone"));
}

#[test]
fn a_none_view_does_not_hide_current_gone() {
    let (_rig, mut tui, stub, _host, _old, _new) =
        retiring_drafts("tui-none-gone");
    stub.0.script.borrow_mut().shows = Some(NONE);
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    assert!(frame(&mut tui).status.ends_with(": Gone"));
}

/// What a test hands the looks stub and what it recorded: the looks it
/// answers, the byte range each `runs` was asked for, and the errors it
/// answers before any of them.
#[derive(Default)]
struct Served {
    calls: u64,
    scope: Option<Rd>,
    looks: Vec<looks::Look>,
    lines: Vec<looks::Virtual>,
    signs: Vec<looks::Sign>,
    line_queries: Vec<(u64, u64)>,
    asked: Vec<(u64, u64)>,
    refuses: VecDeque<Error>,
    unsettled: bool,
}

/// A second Plugin over the Buffer the region's own shows, serving
/// `looks` for it under `/self/<plugin>/<n>/looks` and nothing else:
/// what a Plugin with a decoration to draw registers.
#[derive(Clone)]
struct Looks {
    module: Option<reovim_kernel_interface::ModuleId>,
    /// The name the rd it serves looks over goes by, which is the name
    /// it registers its own child under.
    over: String,
    /// What it reports at that node: the `looks` declaration, or none,
    /// which makes it a node named `looks` that is no `looks` at all.
    decls: Vec<Decl>,
    served: Rc<RefCell<Served>>,
}

impl Looks {
    /// It serves those looks from now on.
    fn serves(&self, served: Vec<looks::Look>) {
        self.served.borrow_mut().looks = served;
    }

    /// The next `runs` fails with that error, and no other.
    fn refuses(&self, error: Error) {
        self.served.borrow_mut().refuses.push_back(error);
    }

    /// Every byte range it was asked for, in order.
    fn asked(&self) -> Vec<(u64, u64)> {
        self.served.borrow().asked.clone()
    }
}

impl Module for Looks {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let flags = Flags::READ.union(Flags::CONTAINER);
        let over = ctx.register(DriverId(0), home, Some(&self.over))?;
        ctx.report(over, flags, &[])?;
        let node = ctx.register(DriverId(0), over, Some("looks"))?;
        ctx.report(node, Flags::READ, &self.decls)
    }
}

impl Driver for Looks {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api != looks::hash() {
            return Reply::err(Error::Unsupported);
        }
        self.served.borrow_mut().calls += 1;
        looks::dispatch(self, ctx, Rd(h), number, input).into()
    }
}

impl looks::Api for Looks {
    fn signs(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: looks::Range,
    ) -> Result<Vec<looks::Sign>, Error> {
        Ok(self.served.borrow().signs.clone())
    }

    fn lines(
        &self,
        _: &dyn Calls,
        _: Rd,
        range: looks::Range,
    ) -> Result<Vec<looks::Virtual>, Error> {
        let mut served = self.served.borrow_mut();
        served.line_queries.push((range.from, range.to));
        if served.scope.is_some_and(|scope| scope != range.window) {
            return Ok(Vec::new());
        }
        Ok(served.lines.clone())
    }

    fn runs(
        &self,
        _: &dyn Calls,
        _: Rd,
        args: looks::Range,
    ) -> Result<looks::Runs, Error> {
        let mut served = self.served.borrow_mut();
        served.asked.push((args.from, args.to));
        match served.refuses.pop_front() {
            Some(error) => Err(error),
            None => Ok(looks::Runs {
                items: served.looks.clone(),
                settled: !served.unsettled,
            }),
        }
    }
}

/// A Plugin over `over` loaded under `name`, serving looks for that rd
/// by the name the rd goes by, as a Plugin over a Buffer serves them
/// for the draft it follows: `decls` is what it reports at that node.
fn loading(host: &Rc<Host>, name: &str, over: Rd, decls: Vec<Decl>) -> Looks {
    let over = ops::info(&host.own(), over).unwrap().name.unwrap();
    let it =
        Rc::new(Looks { module: None, over, decls, served: Rc::default() });
    let drivers: Vec<Rc<dyn Driver>> = vec![it.clone()];
    let module = host.load(name, it.clone(), drivers).unwrap();
    Looks { module: Some(module), ..it.as_ref().clone() }
}

/// One that declares the api, under `looks-stub`.
fn looking(host: &Rc<Host>, over: Rd) -> Looks {
    loading(host, "looks-stub", over, vec![looks::decl()])
}

/// The log keeps a `debug` entry from now on, which is the level the
/// tui says a looks Driver's trouble at.
fn debugged(host: &Rc<Host>) {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/sys/loglevel").unwrap();
    ops::put(&ctx, rd, b"debug".to_vec()).unwrap();
}

/// What `/sys/log` holds of the tui's own word for a looks Driver.
fn grumbles(host: &Rc<Host>) -> Vec<(u8, String)> {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    log::parse(&ops::bytes(&ctx, rd).unwrap())
        .iter()
        .filter(|entry| entry.text().starts_with("looks rd="))
        .map(|entry| (entry.level, entry.text()))
        .collect()
}

/// One look a Plugin serves over those bytes.
const fn looked(from: u64, to: u64, style: u64, priority: u64) -> looks::Look {
    looks::Look { until: 0, from, to, style, priority }
}

/// The run a meaning draws as, in the bytes of the row it is on.
fn drawn(from: u64, to: u64, meaning: u64) -> display::Run {
    display::Run { from, to, style: sgr::look(meaning) }
}

#[test]
fn a_plugins_look_reaches_the_frame() {
    let rig = Rig::new("looks");
    rig.file("note", b"a bold word\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let looks = looking(&host, stub.buffer());
    looks.serves(vec![looked(2, 6, sgr::STRONG, 0)]);
    assert_eq!(
        press(&mut tui, &stub, Act::Show(view(0, ""))),
        Ok(Step::Changed)
    );
    let frame = frame(&mut tui);
    assert_lines(&frame, &["a bold word"]);
    assert_eq!(frame.runs[0], [drawn(2, 6, sgr::STRONG)]);
}

#[test]
fn an_unsettled_look_retries_until_its_answer_settles() {
    let rig = Rig::new("looks-settlement");
    rig.file("note", b"kept\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let looks = looking(&host, stub.buffer());
    looks.serves(vec![looked(0, 4, sgr::STRONG, 0)]);
    looks.served.borrow_mut().unsettled = true;
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    let provisional = frame(&mut tui);
    assert_eq!(tui.tick(), Ok(Step::Changed));
    looks.served.borrow_mut().unsettled = false;
    let settled = frame(&mut tui);
    assert_eq!(settled.lines, provisional.lines);
    assert_eq!(settled.runs, provisional.runs);
    assert_eq!(tui.tick(), Ok(Step::Same));
}

#[test]
fn looks_priority_selects_foreground_and_retains_lower_attributes() {
    let rig = Rig::new("compose");
    rig.file("note", b"abcdef\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let looks = looking(&host, stub.buffer());
    // The higher priority stands second in the answer and first on the
    // overlap: what is painted is the order of `priority`.
    looks.serves(vec![looked(2, 4, GREEN, 1), looked(0, 6, BLUE, 0)]);
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    let runs = [
        drawn(0, 2, BLUE),
        display::Run {
            from: 2,
            to: 4,
            style: reovim_sdk::look::BOLD | sgr::look(GREEN),
        },
        drawn(4, 6, BLUE),
    ];
    assert_eq!(frame(&mut tui).runs[0], runs);
}

#[test]
fn the_regions_own_spans_stay_on_top() {
    let rig = Rig::new("on-top");
    rig.file("note", b"abcdef\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let looks = looking(&host, stub.buffer());
    looks.serves(vec![looked(0, 6, sgr::STRONG, 9)]);
    let mut shown = view(0, "-- VISUAL --");
    shown.spans = vec![span(2, 4, SELECTION)];
    press(&mut tui, &stub, Act::Show(shown)).unwrap();
    let runs = [
        drawn(0, 2, sgr::STRONG),
        display::Run {
            from: 2,
            to: 4,
            style: sgr::look(sgr::STRONG) | sgr::look(SELECTION),
        },
        drawn(4, 6, sgr::STRONG),
    ];
    assert_eq!(frame(&mut tui).runs[0], runs, "however high the priority");
}

#[test]
fn a_hidden_cell_is_not_drawn_off_the_cursors_row() {
    let rig = Rig::new("hidden");
    rig.file("note", b"**bold**\nplain\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let looks = looking(&host, stub.buffer());
    looks.serves(vec![
        looked(0, 2, sgr::MARKER, 0),
        looked(6, 8, sgr::MARKER, 0),
        looked(2, 6, sgr::STRONG, 1),
    ]);
    // The cursor on the second row: the first closes up over its
    // markers, and the look that is left is in the bytes drawn.
    press(&mut tui, &stub, Act::Show(view(9, ""))).unwrap();
    let off = frame(&mut tui);
    assert_lines(&off, &["bold", "plain"]);
    assert_eq!(off.runs[0], [drawn(0, 4, sgr::STRONG)]);
    assert_eq!(off.cursor, (1, 0), "column 0 of the row it is on");
    let ctx = host.own();
    let layout =
        cell::resolve(&ctx, ROOT, "/self/dev/windows/0/layout").unwrap();
    let h = ctx.open(layout, Rights::READ).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let mut call =
        reovim_client_api::windows::pointer_rows::Call(&mut calls, h);
    let stamp = call.metrics().unwrap().stamp;
    let at = call
        .hit(reovim_client_api::windows::pointer_rows::Hit {
            stamp,
            row: 0,
            col: 0,
        })
        .unwrap();
    assert_eq!(at.cursor, 2, "the concealed marker has no screen cell");
    ops::close(&ctx, h).unwrap();

    // The cursor on that row shows every hidden cell of it, as nvim's
    // `concealcursor` default does; a marker then draws in nothing.
    press(&mut tui, &stub, Act::Show(view(2, ""))).unwrap();
    let on = frame(&mut tui);
    assert_lines(&on, &["**bold**", "plain"]);
    assert_eq!(on.runs[0], [drawn(2, 6, sgr::STRONG)]);
    assert_eq!(on.cursor, (0, 2), "over the `b` it stands on");
}

#[test]
fn a_driver_that_comes_after_lay_on_is_read() {
    let rig = Rig::new("after");
    rig.file("note", b"abcdef\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    assert_eq!(frame(&mut tui).runs[0], Vec::new(), "no Plugin serves one");

    let looks = looking(&host, tui.over().unwrap());
    looks.serves(vec![looked(0, 6, sgr::STRONG, 0)]);
    assert_eq!(tui.tick(), Ok(Step::Changed), "a home came under /self");
    assert_eq!(frame(&mut tui).runs[0], [drawn(0, 6, sgr::STRONG)]);
}

#[test]
fn a_failing_driver_costs_one_frame() {
    let rig = Rig::new("failing");
    rig.file("note", b"abcdef\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let looks = looking(&host, stub.buffer());
    looks.serves(vec![looked(0, 6, sgr::STRONG, 0)]);
    looks.refuses(Error::Busy);
    debugged(&host);
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    assert_eq!(frame(&mut tui).runs[0], Vec::new(), "the frame it refused");
    let said = grumbles(&host);
    assert_eq!(said.len(), 1, "said once, at debug: {said:?}");
    assert_eq!(said[0].0, 7, "a decoration is nobody's emergency");
    let drew = [drawn(0, 6, sgr::STRONG)];
    assert_eq!(frame(&mut tui).runs[0], drew, "and the one after it");
    assert_eq!(grumbles(&host).len(), 1, "and nothing more to say");
}

#[test]
fn a_node_named_looks_that_declares_none_is_passed_over() {
    let rig = Rig::new("undeclared");
    rig.file("note", b"abcdef\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    // A Plugin whose `looks` node declares nothing is a name and not
    // an api: the tui tells one by the declaration the Kernel checked.
    debugged(&host);
    let plain = loading(&host, "plain-stub", stub.buffer(), Vec::new());
    plain.serves(vec![looked(0, 6, sgr::EMPHASIS, 0)]);
    let looks = looking(&host, stub.buffer());
    looks.serves(vec![looked(0, 6, sgr::STRONG, 0)]);
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    assert_eq!(frame(&mut tui).runs[0], [drawn(0, 6, sgr::STRONG)]);
    assert_eq!(plain.asked(), Vec::new(), "it was never asked");
    // Nor opened and asked in vain: a node the walk passes over costs
    // no handle, no call the Kernel refuses and no word in the log.
    assert_eq!(grumbles(&host), Vec::new(), "and nothing was said");
}

#[test]
fn the_viewport_alone_is_asked() {
    let rig = Rig::new("viewport");
    rig.file("note", b"one\ntwo\nthree\nfour\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let looks = looking(&host, stub.buffer());
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    // Three rows of terminal are two of text: the bytes of those two,
    // and of no line below them.
    tui.frame(80, 3).unwrap();
    assert_eq!(looks.asked(), [(0, 7)]);
}

#[test]
fn a_script_overlay_draws_and_restores_the_buffer() {
    let rig = Rig::new("tui-overlay");
    rig.file("note", b"kept\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    let original = frame(&mut tui);
    let buffer = tui.over();
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/windows/0").unwrap();
    let api = window::decl();
    let call = |number: usize, input| {
        ops::call(&ctx, rd, api.hash(), &api.methods[number], input).unwrap()
    };
    call(0, encode(&String::from("one\ntwo\nthree")));
    tui.tick().unwrap();
    assert_eq!(frame(&mut tui).lines[..3], ["one", "two", "three"]);
    call(0, encode(&String::from("next")));
    tui.key(Key::Char('h')).unwrap();
    assert_eq!(frame(&mut tui).lines[0], "next");
    assert_eq!(stub.pressed().last(), Some(&Key::Char('h')));
    assert_lines(&tui.frame(3, 2).unwrap(), &["nex"]);
    call(1, Vec::new());
    tui.tick().unwrap();
    assert_eq!(tui.over(), buffer);
    assert_eq!(frame(&mut tui), original);
}

fn virtual_line(at: u64, text: &str, style: u64) -> looks::Virtual {
    looks::Virtual {
        column: 0,
        until: 0,
        placement: looks::Virtual::BELOW,
        at,
        priority: 0,
        text: text.into(),
        style,
    }
}

#[test]
fn virtual_rows_clip_and_keep_source_cursor_visible() {
    let rig = Rig::new("virtual-cursor");
    rig.file("note", b"one\ntwo\nthree\nfour\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let looks = looking(&host, stub.buffer());
    looks.served.borrow_mut().lines = vec![
        virtual_line(3, "answer\ttoo wide", sgr::GREEN),
        virtual_line(3, "second", sgr::RED),
    ];
    looks
        .served
        .borrow_mut()
        .lines
        .extend((0..8).map(|_| virtual_line(3, "clipped", sgr::GREEN)));
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    let frame = tui.frame(6, 4).unwrap();
    assert_lines(&frame, &["one", "answe›", "second"]);
    assert_eq!(frame.cursor, (0, 0));
    assert_eq!(frame.runs[1], [drawn(0, 5, sgr::GREEN), drawn(5, 8, sgr::DIM)]);
    let ctx = host.own();
    let layout =
        cell::resolve(&ctx, ROOT, "/self/dev/windows/0/layout").unwrap();
    let h = ctx.open(layout, Rights::READ).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let mut call =
        reovim_client_api::windows::pointer_rows::Call(&mut calls, h);
    let metrics = call.metrics().unwrap();
    assert_eq!((metrics.top, metrics.visible, metrics.total), (0, 1, 4));
    assert_eq!(
        call.hit(reovim_client_api::windows::pointer_rows::Hit {
            stamp: metrics.stamp,
            row: 1,
            col: 0,
        }),
        Err(Error::Invalid),
        "a virtual row has no source byte"
    );
    ops::close(&ctx, h).unwrap();
    press(&mut tui, &stub, Act::Show(view(4, ""))).unwrap();
    let frame = tui.frame(6, 4).unwrap();
    assert_lines(&frame, &["two", "three", "four"]);
    assert_eq!(frame.cursor, (0, 0));
    assert_eq!(
        ops::bytes(&host.own(), stub.buffer()).unwrap(),
        b"one\ntwo\nthree\nfour\n"
    );
}

#[test]
fn virtual_rows_order_owners_validate_text_and_include_eof() {
    let rig = Rig::new("virtual-validation");
    rig.file("note", "한\n".as_bytes());
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let first = looking(&host, stub.buffer());
    let second =
        loading(&host, "second-looks", stub.buffer(), vec![looks::decl()]);
    let mut later = virtual_line(4, "later", sgr::RED);
    later.priority = 9;
    first.served.borrow_mut().lines = vec![
        later,
        virtual_line(4, "first", sgr::GREEN),
        virtual_line(1, "bad boundary", sgr::RED),
        virtual_line(4, "bad\x1b[31m", sgr::RED),
        virtual_line(4, "bad\nline", sgr::RED),
        virtual_line(99, "bad anchor", sgr::RED),
    ];
    second.served.borrow_mut().lines =
        vec![virtual_line(4, "second", sgr::DIM)];
    debugged(&host);
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    let frame = tui.frame(12, 6).unwrap();
    assert_lines(&frame, &["한", "first", "second", "later"]);
    assert_eq!(first.served.borrow().line_queries, [(0, 4)]);
    assert_eq!(grumbles(&host).len(), 1);
    host.unload("looks-stub").unwrap();
    assert_lines(&tui.frame(12, 6).unwrap(), &["한", "second"]);
}

#[test]
fn unloading_a_looks_plugin_requests_redraw() {
    let rig = Rig::new("looks-unload");
    rig.file("note", b"kept\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let looks = looking(&host, stub.buffer());
    looks.serves(vec![looked(0, 4, sgr::STRONG, 0)]);
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    assert_eq!(frame(&mut tui).runs[0], [drawn(0, 4, sgr::STRONG)]);
    host.unload("looks-stub").unwrap();
    assert_eq!(tui.tick(), Ok(Step::Changed));
    assert_eq!(frame(&mut tui).runs[0], []);
}

struct ThemeBar {
    role: &'static str,
    surface: Surface,
    draft: std::cell::OnceCell<Rd>,
}

impl Module for ThemeBar {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.surface.attach(ctx, home, self.role, &[])?;
        let draft = reovim_client_region::drafted(ctx, None)?;
        let h = ctx.open(draft, Rights::READ.union(Rights::WRITE))?;
        let mut caller = ctx;
        let result = text::Call(&mut caller, h).replace(text::Edit {
            at: 0,
            len: 0,
            text: "panel".into(),
        });
        ops::close(ctx, h)?;
        result?;
        self.draft.set(draft).map_err(|_| Error::Busy)
    }
}

impl Driver for ThemeBar {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        _: &dyn Calls,
        _: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.surface.read(at, len, || {
            Ok(encode(&window::View {
                over: *self.draft.get().ok_or(Error::Closed)?,
                top: 0,
                cursor: 0,
                shape: BLOCK,
                spans: Vec::new(),
                status: String::new(),
            }))
        })
    }
}

fn recoloured_region(role: &'static str) {
    use reovim_client_api::chrome::theme;
    use reovim_sdk::look;

    let rig = Rig::new(role);
    rig.file("note", b"source\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    frame(&mut tui); // A notice is looked for in the turn after it.
    if role != "normal" {
        let bar = Rc::new(ThemeBar {
            role,
            surface: Surface::default(),
            draft: std::cell::OnceCell::new(),
        });
        host.load(role, bar.clone(), vec![bar]).unwrap();
    }
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    let before = frame(&mut tui);
    let ctx = host.own();
    let at = cell::resolve(&ctx, ROOT, "/self/dev/theme").unwrap();
    let h = ctx.open(at, Rights::WRITE).unwrap();
    let mut caller: &dyn Calls = &ctx;
    let style = look::fg(look::palette(1)) | look::bg(look::palette(2));
    theme::Call(&mut caller, h)
        .set(theme::Theme {
            name: "region".into(),
            meanings: vec![theme::Entry { name: role.into(), style }],
            captures: Vec::new(),
        })
        .unwrap();
    ops::close(&ctx, h).unwrap();
    assert_eq!(tui.tick().unwrap(), Step::Changed, "{role}");
    let after = frame(&mut tui);
    assert_eq!(after.cursor, before.cursor, "{role}");
    assert_eq!(after.shape, before.shape, "{role}");
    let text = |f: &Frame| -> Vec<String> {
        f.lines.iter().map(|line| line.trim_end().into()).collect()
    };
    assert_eq!(text(&after), text(&before), "{role}");
    let word = if role == "normal" { "source" } else { "panel" };
    let row =
        after.lines.iter().position(|line| line.trim_end() == word).unwrap();
    assert!(
        after.runs[row].iter().any(|run| run.from == 0 && run.style == style),
        "{role}"
    );
    assert_ne!(after.runs[row], before.runs[row], "{role}");
    let tuples: Vec<_> = after.runs[row]
        .iter()
        .map(|run| (run.from, run.to, run.style))
        .collect();
    let rendered = look::painted(&after.lines[row], &tuples);
    assert_eq!(
        sgr::plain(rendered.as_bytes()),
        after.lines[row].as_bytes(),
        "{role}"
    );

    assert_eq!(ops::bytes(&ctx, stub.buffer()).unwrap(), b"source\n");
    assert_eq!(tui.tick().unwrap(), Step::Same, "{role}");
}

#[test]
fn theme_changes_recolour_every_visible_region_in_one_frame() {
    for role in [
        "normal",
        "bufferline",
        "statusline",
        "minibuffer",
        "notification",
        "picker",
        "whichkey",
    ] {
        recoloured_region(role);
    }
}

#[test]
fn gutter_signs_compose_by_priority_without_touching_source() {
    let rig = Rig::new("sign-gutter");
    rig.file("note", b"one\ntwo\nthree\n");
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let first = looking(&host, stub.buffer());
    let second =
        loading(&host, "other-signs", stub.buffer(), vec![looks::decl()]);
    first.served.borrow_mut().signs = vec![looks::Sign {
        until: 0,
        line: 0,
        glyph: "+".into(),
        look: sgr::GREEN,
        priority: 1,
    }];
    second.served.borrow_mut().signs = vec![looks::Sign {
        until: 0,
        line: 0,
        glyph: "~".into(),
        look: sgr::YELLOW,
        priority: 2,
    }];
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    let frame = tui.frame(8, 5).unwrap();
    assert_lines(&frame, &["~one", " two", " three"]);
    assert_eq!(frame.cursor, (0, 1));
    assert_eq!(frame.runs[0][0], drawn(0, 1, sgr::YELLOW));
    assert_eq!(
        ops::bytes(&host.own(), stub.buffer()).unwrap(),
        b"one\ntwo\nthree\n"
    );
    host.unload("looks-stub").unwrap();
    host.unload("other-signs").unwrap();
    tui.tick().unwrap();
    assert_lines(&tui.frame(8, 5).unwrap(), &["one", "two", "three"]);
}

fn virtual_item(at: u64, placement: u8, text: &str) -> looks::Virtual {
    looks::Virtual {
        column: 0,
        until: 0,
        at,
        placement,
        text: text.into(),
        priority: 0,
        style: sgr::GREEN,
    }
}

#[test]
fn virtual_placements_share_source_cursor_geometry_and_priority() {
    use looks::Virtual as V;
    let rig = Rig::new("virtual-placements");
    rig.file("note", "a界z\nnext\n".as_bytes());
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let first = looking(&host, stub.buffer());
    let other =
        loading(&host, "more-virtuals", stub.buffer(), vec![looks::decl()]);
    let mut later = virtual_item(1, V::COL, "!");
    later.priority = 10;
    first.served.borrow_mut().lines = vec![
        virtual_item(0, V::ABOVE, "上\tA"),
        virtual_item(1, V::COL, "한\t"),
        later,
        virtual_item(1, V::EOL, "tail"),
        virtual_item(1, V::BELOW, "下\tB"),
    ];
    other.served.borrow_mut().lines = vec![virtual_item(1, V::COL, "?")];
    press(&mut tui, &stub, Act::Show(view(1, ""))).unwrap();
    let shown = tui.frame(24, 8).unwrap();
    assert_lines(
        &shown,
        &["上      A", "a한     ?!界z tail", "下      B", "next"],
    );
    assert_eq!(shown.cursor, (1, 10));
    assert_eq!(
        ops::bytes(&host.own(), stub.buffer()).unwrap(),
        "a界z\nnext\n".as_bytes()
    );
    host.unload("looks-stub").unwrap();
    host.unload("more-virtuals").unwrap();
    assert_lines(&tui.frame(24, 8).unwrap(), &["a界z", "next"]);
}

#[test]
fn virtual_placements_accept_eof_and_reject_bad_tags_anchors_and_controls() {
    use looks::Virtual as V;
    let rig = Rig::new("virtual-eof");
    rig.file("note", "한\n".as_bytes());
    let (mut tui, stub, host) = hosted(&rig, Some("note"));
    let provider = looking(&host, stub.buffer());
    provider.served.borrow_mut().lines = vec![
        virtual_item(4, V::ABOVE, "A"),
        virtual_item(4, V::COL, "C"),
        virtual_item(4, V::EOL, "E"),
        virtual_item(4, V::BELOW, "B"),
        virtual_item(1, V::COL, "bad byte"),
        virtual_item(4, 99, "bad tag"),
        virtual_item(4, V::EOL, "bad\x1b"),
    ];
    debugged(&host);
    press(&mut tui, &stub, Act::Show(view(4, ""))).unwrap();
    let shown = tui.frame(12, 8).unwrap();
    assert_lines(&shown, &["A", "한C E", "B"]);
    assert_eq!(shown.cursor, (1, 3));
    assert!(grumbles(&host).iter().any(|line| line.1.contains("Invalid")));
}

#[test]
fn every_virtual_placement_orders_eof_items_and_retires_both_providers() {
    use looks::Virtual as V;
    for placement in [V::BELOW, V::COL, V::EOL, V::ABOVE] {
        let rig = Rig::new(&format!("virtual-matrix-{placement}"));
        rig.file("note", "한\n".as_bytes());
        let (mut tui, stub, host) = hosted(&rig, Some("note"));
        let first = looking(&host, stub.buffer());
        let second = loading(
            &host,
            "other-virtuals",
            stub.buffer(),
            vec![looks::decl()],
        );
        let mut later = virtual_item(4, placement, "3");
        later.priority = 9;
        first.served.borrow_mut().lines = vec![
            later,
            virtual_item(4, placement, "1"),
            virtual_item(1, placement, "bad byte"),
            virtual_item(4, placement, "bad\r"),
            virtual_item(99, placement, "bad range"),
        ];
        second.served.borrow_mut().lines =
            vec![virtual_item(4, placement, "2")];
        debugged(&host);
        press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
        let expected: &[&str] = match placement {
            V::BELOW => &["한", "1", "2", "3"],
            V::ABOVE => &["1", "2", "3", "한"],
            V::COL => &["한123"],
            _ => &["한 1 2 3"],
        };
        assert_lines(&tui.frame(16, 8).unwrap(), expected);
        assert!(grumbles(&host).iter().any(|line| line.1.contains("Invalid")));
        assert_eq!(
            ops::bytes(&host.own(), stub.buffer()).unwrap(),
            "한\n".as_bytes()
        );
        host.unload("looks-stub").unwrap();
        host.unload("other-virtuals").unwrap();
        tui.tick().unwrap();
        assert_lines(&tui.frame(16, 8).unwrap(), &["한"]);
    }
}

#[path = "tui/expiry.rs"]
mod expiry;

#[test]
fn concealed_view_spans_do_not_reserve_cells_at_the_right_edge() {
    let rig = Rig::new("concealed-view-width");
    rig.file("note", b"plain\n**bold** tail\n");
    let (mut tui, stub) = over(&rig, Some("note"));
    let mut shown = view(0, "");
    shown.spans = vec![span(6, 8, sgr::MARKER), span(12, 14, sgr::MARKER)];
    press(&mut tui, &stub, Act::Show(shown)).unwrap();
    assert_eq!(tui.frame(9, 8).unwrap().lines[1], "bold tail");
    assert_eq!(tui.frame(8, 8).unwrap().lines[1], "bold ta›");
}

#[path = "tui/token_order.rs"]
mod token_order;

#[test]
fn only_a_new_refusal_requests_a_redraw() {
    let rig = Rig::new("refusal-redraw");
    let (mut tui, _) = over(&rig, None);
    frame(&mut tui);
    assert_eq!(tui.tick(), Ok(Step::Same));
    tui.service("resize side windows", Err::<(), _>(Error::Denied));
    assert_eq!(tui.tick(), Ok(Step::Changed));
    assert_eq!(frame(&mut tui).status, "resize side windows: Denied");
    tui.service("resize side windows", Err::<(), _>(Error::Denied));
    assert_eq!(tui.tick(), Ok(Step::Same));
    assert_eq!(tui.key(Key::Char('j')), Ok(Step::Changed));
    tui.service("resize side windows", Err::<(), _>(Error::Denied));
    assert!(!frame(&mut tui).status.contains("Denied"));
}

#[test]
fn a_failed_view_keeps_the_tile_from_before_a_concurrent_edit() {
    let rig = Rig::new("refused-tile");
    rig.file("note", b"old");
    let (mut tui, stub) = over(&rig, Some("note"));
    press(&mut tui, &stub, Act::Show(view(0, ""))).unwrap();
    assert_lines(&frame(&mut tui), &["old"]);
    stub.0.script.borrow_mut().frame_error = Some(Error::Denied);
    press(&mut tui, &stub, Act::Edit(0, 3, "new".into())).unwrap();
    assert_lines(&frame(&mut tui), &["old"]);
    stub.0.script.borrow_mut().frame_error = None;
    tui.tick().unwrap();
    assert_lines(&frame(&mut tui), &["new"]);
}

fn broken_link(
    name: &str,
    reply: Result<Vec<u8>, reovim_client::Fault>,
) -> Tui {
    use reovim_kernel_interface::Op;
    let rig = Rig::new(name);
    let (mut tui, _, host) = hosted(&rig, None);
    frame(&mut tui);
    let lost = reply == Err(reovim_client::Fault::Carrier);
    rig.replace_owned_reply(reply);
    let id = host.wire().submit_owned(Op::Info { rd: ROOT }).unwrap();
    for _ in 0..8 {
        host.poll_owned();
    }
    let receipt = host.wire().take_completion(id).unwrap();
    assert_eq!(receipt.result.is_err(), lost);
    assert_eq!(host.wire().server_lost(), lost);
    tui
}

#[test]
fn a_malformed_owned_reply_does_not_mean_the_server_is_gone() {
    let mut tui = broken_link("malformed-reply", Ok(Vec::new()));
    assert!(tui.tick().is_ok());
}

#[test]
fn a_lost_server_stops_frames() {
    let mut tui = broken_link("lost-frame", Err(reovim_client::Fault::Carrier));
    assert!(matches!(tui.frame(80, 24), Err(Error::Gone)));
}

#[test]
fn a_lost_server_stops_input() {
    let mut tui = broken_link("lost-input", Err(reovim_client::Fault::Carrier));
    assert_eq!(tui.key(Key::Char('i')), Err(Error::Gone));
}
