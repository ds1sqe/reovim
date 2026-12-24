//! Long commands go on for a slice of each frame and can be stopped.

mod common;

use std::rc::Rc;

use common::one;
use reovim_client::dev::Clip;
use reovim_client::{Host, SELF};
use reovim_client_api::{NONE, windows::pointer};
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Rights};
use reovim_plugin_vim::notation::keys;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, said, status, typed};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, ops};
use reovim_text_api::text;

/// Pairs of lines, one of each with a match.
const PAIRS: usize = 20;

struct Scene {
    rig: Rig,
    host: Rc<Host>,
    vim: Rc<Editor>,
    tui: Tui,
}

/// An editor in which every look at the clock ends the frame.
fn scene(name: &str, content: &str) -> Scene {
    lasting(name, content, 0)
}

fn lasting(name: &str, content: &str, nanos: u64) -> Scene {
    let rig = Rig::new(name);
    rig.file("note", content.as_bytes());
    let host = rig.searching(None);
    let vim = Editor::new();
    vim.slice_after(nanos);
    vim.poll_writes(true);
    let clip = Clip::none();
    let table = one(vim.clone());
    let mut tui = opened(&host, table, clip, "", Some("note"), None).unwrap();
    tui.frame(80, 24).unwrap();
    Scene { rig, host, vim, tui }
}

/// Lines without a `b`, one with it after each: `changed` of these are
/// an `x` already.
fn pairs(changed: usize) -> String {
    "a\nx\n".repeat(changed) + &"a\nab\n".repeat(PAIRS - changed)
}

impl Scene {
    /// Keys that arrive with no frame between them.
    fn together(&self, text: &str) {
        let ctx = self.host.own();
        let keyboard = cell::resolve(&ctx, SELF, "dev/input/keyboard").unwrap();
        let codes = keys(text).unwrap().into_iter();
        let codes = codes.flat_map(|key| key.code().to_le_bytes()).collect();
        ops::put(&ctx, keyboard, codes).unwrap();
    }

    /// Frames until nothing waits, and how many. Those of a running save
    /// are the disk's to end, however many they are.
    fn ended(&mut self) -> usize {
        let (mut frames, mut working) = (0, 0);
        let end = std::time::Instant::now() + reovim_rig::DISK_WAIT;
        while self.vim.waiting()
            && working < 20_000
            && std::time::Instant::now() < end
        {
            let state = reovim_rig::save_state(&self.host).unwrap();
            self.tui.tick().unwrap();
            frames += 1;
            working += usize::from(state.phase != "running");
        }
        assert!(!self.vim.waiting(), "never: {}", status(&mut self.tui));
        frames
    }

    /// What `/self/vim/{name}` reads as.
    fn cell(&self, name: &str) -> String {
        let ctx = self.host.own();
        let path = format!("/self/vim/{name}");
        let rd = cell::resolve(&ctx, ROOT, &path).unwrap();
        String::from_utf8_lossy(&ops::bytes(&ctx, rd).unwrap()).into_owned()
    }

    /// The terminal's mouse, at the third row and the first column.
    /// The mouse in every frame of the work, each of which draws the
    /// text it has.
    fn mouse_all_along(&mut self, action: u8, down: i64) {
        while self.vim.waiting() {
            self.tui.frame(80, 24).unwrap();
            self.mouse(action, down);
        }
    }

    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            self.tui.tick().unwrap();
        }
    }

    fn mouse(&mut self, action: u8, down: i64) {
        self.tui
            .pointer(pointer::Event {
                seq: 0,
                when: 0,
                source: NONE,
                window: NONE,
                mapping: 0,
                row: 2,
                col: 0,
                action,
                button: u8::from(action == 1),
                modifiers: 0,
                dy: down,
                dx: 0,
                host_momentum: false,
            })
            .unwrap();
        self.tui.tick().unwrap();
    }

    fn undone(&mut self, text: &str) {
        typed(&mut self.tui, "u");
        self.ended();
        assert!(self.vim.text() == text, "one `u` takes all of it back");
    }

    /// How many lines are `line`.
    fn count(&self, line: &str) -> usize {
        self.vim.text().lines().filter(|have| *have == line).count()
    }
}

#[test]
fn a_long_substitute_goes_on_for_frames_and_is_one_change() {
    let before = pairs(0);
    let mut scene = scene("slices-substitute", &before);
    typed(&mut scene.tui, ":%s/ab/x/<CR>");
    assert!(scene.vim.waiting(), "it is not over in its first frame");
    assert_eq!(scene.vim.text(), before, "nothing changes until the end");
    let row = status(&mut scene.tui);
    assert!(row.contains(":s  ") && row.contains('%'), "{row}");
    assert!(scene.ended() > PAIRS, "a line in each frame");
    assert_eq!(scene.vim.text(), pairs(PAIRS));
    assert_eq!(scene.vim.position(), (2 * PAIRS - 1, 0));
    scene.undone(&before);
}

#[test]
fn a_short_command_ends_in_the_frame_it_was_typed_in() {
    let hour = 3_600_000_000_000;
    let mut scene = lasting("slices-short", "a\nb\na\n", hour);
    for (line, after) in [
        (":%s/a/x/<CR>", "x\nb\nx\n"),
        (":g/x/s/x/y/<CR>", "y\nb\ny\n"),
        (":g/y/.s/y/z/<CR>", "z\nb\nz\n"),
        (":g/b/d<CR>", "z\nz\n"),
        (":g/z/nohlsearch<CR>", "z\nz\n"),
        (":%s//w/<CR>", "w\nw\n"),
    ] {
        typed(&mut scene.tui, line);
        assert!(!scene.vim.waiting(), "{line}");
        assert_eq!(scene.vim.text(), after, "{line}");
    }
    typed(&mut scene.tui, ":%s/none/x/<CR>");
    assert_eq!(said(&mut scene.tui), "E486: Pattern not found: none");
}

/// What stops with `<C-c>` and keeps what it did, and the frames after
/// which it is at it: a `:g` chooses its lines first.
const STOPPED: [(&str, usize); 2] =
    [("%s/ab/x/", 6), ("g/a/s/ab/x/", 2 * PAIRS + 6)];

#[test]
fn ctrl_c_keeps_the_lines_done_so_far_as_one_change() {
    let before = pairs(0);
    for (line, frames) in STOPPED {
        let mut scene = scene("slices-stopped", &before);
        typed(&mut scene.tui, &format!(":{line}<CR>"));
        for _ in 0..frames {
            scene.tui.tick().unwrap();
        }
        assert!(scene.vim.waiting(), "{line}");
        scene.together("jj<C-c>");
        scene.tui.tick().unwrap();
        assert!(!scene.vim.waiting(), "{line}");
        assert_eq!(said(&mut scene.tui), "Interrupted", "{line}");
        let done = scene.count("x");
        assert!(done > 0 && done < PAIRS, "{line}: {done} lines");
        assert_eq!(scene.vim.text(), pairs(done), "{line}: from the top on");
        // A `:g` ends on the last line it went over, changed or not.
        let at = scene.vim.position().0;
        assert!((2 * done - 1..=2 * done).contains(&at), "{line}: {at}");
        scene.undone(&before);
    }
}

/// A `:g` whose command goes on for frames itself, on all its lines at
/// once or on many for each, goes on to its last line and is over.
#[test]
fn a_global_goes_on_through_its_commands() {
    let before = pairs(0);
    for (line, after) in [
        ("g/a/s/ab/x/", pairs(PAIRS)),
        ("2,4g/b/%s/a/c/", before.replace('a', "c")),
    ] {
        let mut scene = scene("slices-through", &before);
        typed(&mut scene.tui, &format!(":{line}<CR>"));
        assert!(scene.ended() > PAIRS, "{line}");
        assert_eq!(scene.vim.text(), after, "{line}");
        scene.undone(&before);
        typed(&mut scene.tui, ":g/a/d<CR>");
        scene.ended();
        assert_eq!(scene.vim.text(), "", "{line}: and another may");
    }
}

#[test]
fn a_choice_stopped_by_ctrl_c_changes_nothing() {
    let before = pairs(0);
    let mut scene = scene("slices-choice", &before);
    typed(&mut scene.tui, ":g/ab/d<CR>");
    assert!(scene.vim.waiting());
    let row = status(&mut scene.tui);
    assert!(row.contains(":g  ") && row.contains('%'), "{row}");
    scene.together("<C-c>");
    scene.tui.tick().unwrap();
    assert!(!scene.vim.waiting());
    assert_eq!(scene.vim.text(), before);
    // Nothing of it is left over: another one runs, to its end.
    typed(&mut scene.tui, ":g/ab/d<CR>");
    scene.ended();
    assert_eq!(scene.vim.text(), "a\n".repeat(PAIRS));
    scene.undone(&before);
}

#[test]
fn a_global_line_by_line_stops_between_two_lines() {
    let before = "ab\n".repeat(30);
    let mut scene = scene("slices-lines", &before);
    typed(&mut scene.tui, ":g/a/.s/a/x/<CR>");
    while !status(&mut scene.tui).contains("lines left") {
        assert!(scene.vim.waiting());
        scene.tui.tick().unwrap();
    }
    let done = scene.count("xb");
    scene.tui.tick().unwrap();
    let more = scene.count("xb");
    assert!(done > 0 && more > done, "{done} and then {more}");
    scene.together("<C-c>");
    scene.tui.tick().unwrap();
    assert!(!scene.vim.waiting());
    assert_eq!(scene.count("xb"), more, "what it did stays");
    assert_eq!(said(&mut scene.tui), "Interrupted");
    typed(&mut scene.tui, ":g/a/s/a/y/<CR>");
    scene.ended();
    assert_eq!(scene.count("yb"), 30 - more, "the next one runs");
}

#[test]
fn keys_typed_meanwhile_run_after_it_in_order() {
    let mut scene = scene("slices-queued", &pairs(0));
    typed(&mut scene.tui, ":%s/ab/x/<CR>");
    typed(&mut scene.tui, "<Esc>ggAy<Esc>");
    assert!(scene.vim.waiting(), "an Esc does not stop it");
    scene.ended();
    let after = pairs(PAIRS).replacen("a\n", "ay\n", 1);
    assert_eq!(scene.vim.text(), after);
}

#[test]
fn a_macro_gives_the_frame_back_and_stays_one_change() {
    let before = format!("A.\n{}", "ab\n".repeat(200));
    let mut scene = scene("slices-macro", &before);
    typed(&mut scene.tui, "qajA.<Esc>q");
    typed(&mut scene.tui, "u");
    let whole = scene.vim.text();
    typed(&mut scene.tui, "15@a");
    assert!(scene.vim.waiting(), "a key in each frame");
    scene.ended();
    assert_eq!(scene.count("ab."), 15);
    scene.undone(&whole);
}

/// Its long lines too, the last of them ended by `<C-c>` or not.
#[test]
fn a_macro_of_long_lines_is_one_change() {
    let before = "b\n".repeat(20);
    for cut in [false, true] {
        let mut scene = scene("slices-lined", &before);
        typed(&mut scene.tui, "qa:%s/b/bb/<CR>");
        scene.ended();
        typed(&mut scene.tui, "q");
        let whole = scene.vim.text();
        typed(&mut scene.tui, "3@a");
        while cut && scene.vim.text().len() < 4 * whole.len() / 3 {
            scene.tui.tick().unwrap();
        }
        while cut && !status(&mut scene.tui).contains(":s  40") {
            scene.tui.tick().unwrap();
        }
        if cut {
            scene.together("<C-c>");
        }
        scene.ended();
        let long = scene.count(if cut { "bbbb" } else { "bbbbb" });
        assert!(long == 20 || cut && (1..20).contains(&long), "{long}");
        scene.undone(&whole);
    }
}

/// A `<C-c>` in a macro is a key of its own: it stops nothing before it.
#[test]
fn a_fed_ctrl_c_waits_for_the_work_before_it() {
    let before = pairs(0);
    let mut scene = scene("slices-fed", &before);
    typed(&mut scene.tui, "qa:%s/ab/x/<CR>");
    scene.ended();
    typed(&mut scene.tui, "<C-c>q");
    scene.undone(&before);
    typed(&mut scene.tui, "@a");
    assert!(scene.vim.waiting());
    scene.ended();
    assert_eq!(scene.vim.text(), pairs(PAIRS));
}

#[test]
fn ctrl_c_drops_the_rest_of_a_macro() {
    let mut scene = scene("slices-dropped", &"ab\n".repeat(100));
    typed(&mut scene.tui, "qaA...<Esc>jq");
    typed(&mut scene.tui, "500@a");
    assert!(scene.vim.waiting());
    assert!(scene.vim.input_room(), "a key that stops it can come in");
    // It stops in the middle of what it types, which leaves Insert mode.
    while scene.count("ab..") == 0 {
        assert!(scene.vim.waiting());
        scene.tui.tick().unwrap();
    }
    scene.together("<C-c>");
    scene.tui.tick().unwrap();
    assert!(!scene.vim.waiting());
    assert_eq!(said(&mut scene.tui), "Interrupted");
    assert_eq!((scene.count("ab.."), scene.count("ab")), (1, 98));
    let length = scene.vim.text().len();
    typed(&mut scene.tui, "ggx");
    assert_eq!(scene.vim.text().len(), length - 1, "normal, and no key left");
}

/// The buffer changed elsewhere, so the end of the work is refused as
/// any edit of an older text is: the peer's text stands whole, and this
/// one keeps its own with a warning.
#[test]
fn a_peers_edit_meanwhile_is_kept_and_nothing_is_torn() {
    let before = pairs(0);
    let mut scene = scene("slices-peer", &before);
    typed(&mut scene.tui, ":%s/ab/x/<CR>");
    assert!(scene.vim.waiting());
    let host = scene.host.clone();
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let source = cell::resolve(ctx, ROOT, "/module/fs/root/note").unwrap();
    let buffer = reovim_rig::buffer_over(ctx, Some(source)).unwrap();
    let h = ctx.open(buffer, Rights::READ | Rights::WRITE).unwrap();
    let edit = text::Edit { at: 0, len: 0, text: String::from("peer\n") };
    text::Call(&mut ctx, h).replace(edit).unwrap();
    scene.ended();
    let kept = ops::whole(ctx, h).unwrap();
    ops::close(ctx, h).unwrap();
    assert_eq!(kept, format!("peer\n{before}").into_bytes());
    assert_eq!(scene.vim.text(), pairs(PAIRS), "what this one shows");
    let row = status(&mut scene.tui);
    assert!(row.contains("W12"), "{row}");
}

/// A `:g` from elsewhere has its caller waiting and is done in the call.
#[test]
fn a_call_from_elsewhere_is_whole() {
    let scene = scene("slices-whole", &pairs(0));
    let ctx = scene.host.own();
    let spec = reovim_sdk::dynamic::Value::Utf8("/a/s/ab/x/".into());
    common::command(&ctx, "global", vec![("spec", spec)]);
    assert!(!scene.vim.waiting());
    assert_eq!(scene.vim.text(), pairs(PAIRS));
}

/// A command from elsewhere changes the text under the work, which ends.
#[test]
fn a_call_from_elsewhere_ends_the_work() {
    let mut scene = scene("slices-called", &pairs(0));
    typed(&mut scene.tui, ":g/a/s/ab/x/<CR>");
    while !status(&mut scene.tui).contains(":s  ") {
        assert!(scene.vim.waiting());
        scene.tui.tick().unwrap();
    }
    let host = scene.host.clone();
    let ctx = host.own();
    let home = cell::resolve(&ctx, ROOT, "/self/vim").unwrap();
    let level = reovim_sdk::env::Level::Surface;
    reovim_sdk::env::set(&ctx, home, level, "range", "1").unwrap();
    let spec = reovim_sdk::dynamic::Value::Utf8("/a/z/".into());
    common::command(&ctx, "substitute", vec![("spec", spec)]);
    assert!(!scene.vim.waiting(), "its own line is done at once");
    assert!(scene.vim.text().starts_with("z\nab\na\n"), "and no other");
    for _ in 0..3 {
        scene.tui.tick().unwrap();
    }
    assert_eq!(scene.count("x"), 0);
    typed(&mut scene.tui, ":g/z/d<CR>");
    scene.ended();
    assert!(!scene.vim.text().contains('z'), "a `:g` may begin again");
}

/// By the clock: a pattern that tries a long line in many ways, for
/// nothing, takes its time in more than one frame.
#[test]
fn a_costly_pattern_gives_the_frame_back_in_time() {
    let content = format!("{}\n", "a".repeat(40)).repeat(600);
    let mut scene = lasting("slices-costly", &content, 8_000_000);
    typed(&mut scene.tui, ":%s/a*a*a*c/x/<CR>");
    assert!(scene.vim.waiting());
    let frames = scene.ended();
    assert!(frames > 1 && frames < 300, "{frames} frames");
    assert_eq!(said(&mut scene.tui), "E486: Pattern not found: a*a*a*c");
}

#[test]
fn the_mouse_waits_for_the_work_to_end() {
    let before = "ab\n".repeat(100);
    for (keys, last, done) in [
        ("qaA.<Esc>jq", "60@a", 61),
        ("qa/b<CR>A.<Esc>q", "60@a", 61),
        ("", ":%s/ab/ab./<CR>", 100),
        ("", ":g/a/.s/ab/ab./<CR>", 100),
    ] {
        for (action, down) in [(1, 0), (3, 3)] {
            let mut scene = scene("slices-mouse", &before);
            typed(&mut scene.tui, keys);
            scene.ended();
            typed(&mut scene.tui, last);
            assert!(scene.vim.waiting(), "{last}");
            scene.mouse_all_along(action, down);
            assert_eq!(scene.count("ab."), done, "{keys}{last}: {action}");
        }
    }
}

/// Whatever a macro has open when `<C-c>` comes is closed: half a `:`
/// line, an operator, an insert. A recording none begins: `q` is no key
/// of a macro.
#[test]
fn ctrl_c_ends_what_the_macro_had_open() {
    let odd = "d".repeat(60) + "\n";
    let rows = "abcd efgh ".repeat(9) + "\n";
    for (keys, first) in
        [("qa:s/ab/abc/<CR>jq9@a", ""), ("0\"ay$j@a", odd.as_str())]
    {
        for frames in 3..22 {
            let text = format!("{first}{}", rows.repeat(30));
            let mut scene = scene("slices-open", &text);
            typed(&mut scene.tui, keys);
            scene.frames(frames);
            assert!(scene.vim.waiting(), "{keys}: {frames}");
            scene.together("<C-c>");
            scene.tui.tick().unwrap();
            assert!(!scene.vim.waiting(), "{keys}: {frames}");
            assert_eq!(said(&mut scene.tui), "Interrupted", "{keys}: {frames}");
            let length = scene.vim.text().len();
            typed(&mut scene.tui, "Gx");
            assert_eq!(scene.vim.text().len(), length - 1, "{keys}: {frames}");
        }
    }
}

/// A line of a `:g` that is a `:w` waits for the disk between frames.
#[test]
fn a_global_that_writes_goes_on_in_a_macro_and_is_over() {
    let mut scene = scene("slices-writes", "ab\na\nab\na\n");
    typed(&mut scene.tui, "qa:g/ab/w<CR>");
    scene.ended();
    typed(&mut scene.tui, "jkq");
    typed(&mut scene.tui, "x3@a");
    scene.ended();
    assert_eq!(scene.rig.disk("note"), scene.vim.text().as_bytes());
    typed(&mut scene.tui, ":g/a/d<CR>");
    scene.ended();
    assert!(!scene.vim.text().contains('a'), "{}", said(&mut scene.tui));
}

#[test]
fn ctrl_c_stops_a_global_that_writes() {
    let mut scene = scene("slices-written", &"ab\n".repeat(400));
    typed(&mut scene.tui, ":g/ab/w<CR>");
    while scene.vim.position().0 < 3 {
        assert!(scene.vim.waiting());
        scene.tui.tick().unwrap();
    }
    scene.together("<C-c>");
    scene.ended();
    let at = scene.vim.position().0;
    assert!(at < 100, "it went on to line {at}");
    typed(&mut scene.tui, ":g/ab/s/a/x/<CR>");
    scene.ended();
    assert_eq!(scene.count("xb"), 400, "the next one runs");
}

/// However many keys of a macro wait behind a `:g` that writes.
#[test]
fn ctrl_c_finds_room_while_a_line_is_saved() {
    let mut scene = scene("slices-room", &"ab\n".repeat(40));
    typed(&mut scene.tui, "qa:g/ab/w<CR>");
    scene.ended();
    typed(&mut scene.tui, &("jk".repeat(600) + "q"));
    typed(&mut scene.tui, "gg@a");
    while scene.vim.position().0 < 20 {
        assert!(scene.vim.waiting() && scene.vim.input_room());
        scene.tui.tick().unwrap();
    }
    scene.together("<C-c>");
    scene.ended();
    let at = scene.vim.position().0;
    assert!(at < 39, "it went on to line {at}");
}

/// A sliced line, and the keys typed behind it, do and say what they do
/// when the line is done in the frame it was typed in.
#[test]
fn a_sliced_line_does_and_says_what_a_whole_one_does() {
    let hour = 3_600_000_000_000;
    for (before, line, behind) in [
        ("/a<CR>", ":%s/^/ab/<CR>", "nx"),
        ("", ":%s/a/x/<CR>", ":e! note<CR>"),
        ("", ":%s/none/x/<CR>", "j"),
        ("", ":g/none/d<CR>", "j"),
        ("", ":g/b/.s/a/x/<CR>", ":%s//Q/<CR>"),
        ("", ":g/b/nosuch<CR>", "j"),
        ("qa:g/none/d<CR>jq", "@a", ""),
        ("", ":g/b/jumps<CR>", ""),
        ("", ":vglobal/b/d<CR>", "p"),
        ("Gmagg/c<CR>:s/c/y/<CR>:jumps<CR>", ":%s/a/bb/<CR>", "@:"),
    ] {
        let run = |nanos| {
            let text = " a\nb ab\nc\n\nab\nbab\n";
            let mut scene = lasting("slices-same", text, nanos);
            typed(&mut scene.tui, before);
            typed(&mut scene.tui, line);
            assert_eq!(scene.vim.waiting(), nanos == 0, "{line}");
            typed(&mut scene.tui, behind);
            scene.ended();
            scene.tui.tick().unwrap();
            let lines = scene.tui.frame(80, 24).unwrap().lines;
            let at = (scene.vim.position(), scene.vim.state().mode);
            (scene.vim.text(), at, scene.cell("messages"), lines)
        };
        assert_eq!(run(0), run(hour), "{before}{line}{behind}");
    }
}

/// What is said of the folds in a frame between two lines of a `:g`
/// waits for its end, or the next line would take it away unread.
#[test]
fn folds_left_out_in_the_middle_of_a_global_are_told_of() {
    let more = "z\nb }}}\n".repeat(4);
    let text = "a {{{\nb }}}\n".repeat(4096) + &more;
    let mut scene = scene("slices-folds", &text);
    typed(&mut scene.tui, ":g/z/.s/$/ {{{/<CR>");
    scene.ended();
    scene.tui.tick().unwrap();
    assert_eq!(scene.count("z {{{"), 4);
    let said = scene.cell("messages");
    assert!(said.contains("No folds: the text is too large"), "{said}");
}

#[test]
fn a_choice_shows_how_far_it_has_come() {
    let mut scene = scene("slices-share", &pairs(0));
    typed(&mut scene.tui, ":g/ab/d<CR>");
    let mut shown = Vec::new();
    while let row = status(&mut scene.tui)
        && row.contains('%')
    {
        let share = row.split('%').next().unwrap();
        let share = share.rsplit(' ').next().unwrap().parse::<f64>().unwrap();
        shown.push(share);
        scene.tui.tick().unwrap();
    }
    assert!(shown.is_sorted() && shown.last() > Some(&90.0), "{shown:?}");
}
