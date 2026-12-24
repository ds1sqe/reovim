//! Real Plugins over the public region and draft contracts.

use std::rc::Rc;

use reovim_client::Host;
use reovim_client::dev::{self, Clip, Table, Want};
use reovim_client_api::{Key, NONE, window};
use reovim_client_region::drafted;
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Error, Kind, Rd, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, typed};
use reovim_sdk::{cell, decode, encode, ops, walk::ROOT};

fn scene(name: &str, text: &[u8]) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    over(name, "one", text)
}

fn over(
    name: &str,
    file: &str,
    text: &[u8],
) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    let rig = Rig::new(name);
    rig.file(file, text);
    rig.file("two", b"second\n");
    let host = rig.searching(None);
    let editor = Editor::new();
    let one = editor.clone();
    let table: Table = Box::new(move |want| match want {
        Want::Named("cli") => Some(("cli".into(), reovim_plugin_cli::boot())),
        _ => Some(("vim".into(), one.booted())),
    });
    let dev = dev::boot(&host, table, Clip::none(), "", Some(file), None, "")
        .unwrap();
    for (name, plugin) in [
        ("minibuffer", reovim_plugin_minibuffer::boot()),
        ("statusline", reovim_plugin_statusline::boot()),
        ("bufferline", reovim_plugin_bufferline::boot()),
        ("notebook", reovim_plugin_notebook::boot()),
    ] {
        host.load(name, plugin.module, plugin.drivers).unwrap();
    }
    let tui = Tui::open(host.clone(), dev).unwrap();
    (rig, host, editor, tui)
}

fn at(ctx: &dyn Calls, path: &str) -> Rd {
    cell::resolve(ctx, ROOT, path).unwrap()
}

#[test]
fn plugins_own_the_row_and_current_buffer_mark() {
    let (_rig, host, _editor, mut tui) = scene("chrome-bars", b"first\n");
    let first = frame(&mut tui);
    assert_eq!(first.lines[0].trim_end(), "*one");
    assert_eq!(first.lines[1], "first");
    assert_eq!(first.cursor, (1, 0));
    assert_eq!(first.status, "one  1:1  r1 All   ");
    typed(&mut tui, "iX");
    let inserted = frame(&mut tui);
    assert!(inserted.status.contains("[+]"), "{}", inserted.status);
    assert!(inserted.status.contains("-- INSERT --"));
    typed(&mut tui, "<Esc>qaq");
    typed(&mut tui, "qA");
    assert!(frame(&mut tui).status.contains("recording @a"));
    typed(&mut tui, "q:e! two<CR>");
    assert_eq!(frame(&mut tui).lines[0].trim_end(), "one  *two");
    typed(&mut tui, ":bn<CR>");
    assert_eq!(frame(&mut tui).lines[0].trim_end(), "*one  two");
    let ctx = host.own();
    let bar = at(&ctx, "/self/dev/regions/statusline/view");
    let view: window::View = decode(&ops::bytes(&ctx, bar).unwrap()).unwrap();
    let own = String::from_utf8(ops::bytes(&ctx, view.over).unwrap()).unwrap();
    assert_eq!(
        frame(&mut tui).status,
        own,
        "the attached Plugin supplies the full row, bypassing fallback"
    );
}

/// The key that ends a wait stays on the row, and the name gives way.
#[test]
fn a_long_name_gives_way_to_the_words_of_a_wait() {
    let (_rig, _host, editor, mut tui) = scene("chrome-wait", b"first\n");
    typed(&mut tui, ":e quarterly_summary_of_the_reports_für_日本.txt<CR>l");
    editor.keys_dropped();
    tui.tick().unwrap();
    let words = "Refused, keys are dropped until Esc";
    for (cols, before) in [
        (120, "quarterly_summary_of_the_reports_für_日本.txt  1:1  r1 All   "),
        (80, "…_of_the_reports_für_日本.txt  1:1  r1 All   "),
        (60, "…日本.txt  1:1  r1 All   "),
        (40, "…l   "),
        (35, ""),
    ] {
        let status = tui.frame(cols, 24).unwrap().status;
        assert!(status.contains(words), "{cols}: {status}");
        assert_eq!(status, format!("{before}{words}"), "{cols}");
    }
    typed(&mut tui, "<Esc>");
    let status = tui.frame(80, 24).unwrap().status;
    assert!(status.starts_with("quarterly"), "{status}");
}

#[test]
fn tiny_heights_keep_the_editing_row_before_passive_bars() {
    let (_rig, host, _editor, mut tui) = scene("chrome-tiny", b"first\n");
    let one = tui.frame(20, 1).unwrap();
    assert_eq!(one.lines[0], "first");
    assert_eq!(one.cursor, (0, 0));
    assert_eq!(one.status, "");
    let captured = reovim_rig::bins::line(
        &host.own(),
        "/self/term",
        "capture /self/dev/display/0/text",
    )
    .unwrap();
    assert_eq!(captured.output, b"first\ncursor 0 0 block\n");
    let two = tui.frame(20, 2).unwrap();
    assert_eq!(two.lines[0], "first");
    assert!(two.status.starts_with("one  1:1"));
    let three = tui.frame(20, 3).unwrap();
    let body: Vec<_> =
        three.lines[..2].iter().map(|line| line.trim_end()).collect();
    assert_eq!(body, ["*one", "first"]);
    assert!(three.lines[2].trim_end().starts_with("one  1:1"));
    assert_eq!(three.cursor, (1, 0));
}

#[test]
fn statusline_repaints_read_only_the_completed_view() {
    let (rig, host, editor, mut tui) = scene("chrome-snapshot", b"abc\n");
    frame(&mut tui);
    let resolved = editor.resolved_keys();
    let ctx = host.own();
    let keyboard = at(&ctx, "/self/dev/input/keyboard");
    ops::put(&ctx, keyboard, Key::Char('x').code().to_le_bytes().to_vec())
        .unwrap();
    let bar = at(&ctx, "/self/dev/regions/statusline/view");
    let wire = rig.sent();
    for _ in 0..4 {
        ops::bytes(&ctx, bar).unwrap();
    }
    assert_eq!(rig.sent(), wire, "local subscriptions do not poll the wire");
    assert_eq!(editor.resolved_keys(), resolved, "no queued key executed");
    assert_eq!(editor.text(), "abc\n");
    tui.tick().unwrap();
    assert_eq!(editor.text(), "bc\n");
}

#[test]
fn ownership_is_write_once_and_owner_unload_closes_the_scratch() {
    let (rig, host, _editor, mut tui) = scene("chrome-owner", b"abc\n");
    let plugin = reovim_sdk::env::surface();
    host.load("owner", plugin.module, plugin.drivers).unwrap();
    let ctx = host.own();
    let draft = drafted(&ctx, None).unwrap();
    let owner = at(&ctx, "/self/owner");
    let cell = ops::lookup(&ctx, draft, "owner").unwrap();
    assert_eq!(decode::<Rd>(&ops::bytes(&ctx, cell).unwrap()), Ok(NONE));
    ops::put(&ctx, cell, encode(&owner)).unwrap();
    assert_eq!(ops::put(&ctx, cell, encode(&owner)), Err(Error::Busy));
    assert_eq!(ops::put(&ctx, cell, encode(&NONE)), Err(Error::Busy));
    let target = at(&ctx, "/module/fs/root/two");
    let h = ctx.open(draft, Rights::READ.union(Rights::WRITE)).unwrap();
    let mut calls: &dyn Calls = &ctx;
    assert_eq!(
        reovim_text_api::publish::Call(&mut calls, h).save_as(target),
        Err(Error::Unsupported),
    );
    ops::close(&ctx, h).unwrap();
    assert_eq!(
        rig.disk("two"),
        b"second\n",
        "disposal cannot erase a saved file"
    );
    host.unload("owner").unwrap();
    assert!(ops::info(&ctx, draft).is_err(), "owned draft retired");
    tui.tick().unwrap();
    assert_eq!(frame(&mut tui).lines[0].trim_end(), "*one");
}

#[test]
fn a_readonly_local_source_can_be_claimed_only_for_its_own_plugin() {
    let (_rig, host, _editor, _tui) = scene("chrome-owner-source", b"a\n");
    let ctx = host.own();
    let source = at(&ctx, "/self/minibuffer/text");
    let draft = drafted(&ctx, Some(source)).unwrap();
    let cell = ops::lookup(&ctx, draft, "owner").unwrap();
    let listed =
        || reovim_client_region::bufferlist::listed(&ctx, draft).unwrap();
    assert!(listed());
    let other = at(&ctx, "/self/vim");
    assert_eq!(ops::put(&ctx, cell, encode(&other)), Err(Error::Denied));
    assert!(listed());
    let owner = at(&ctx, "/self/minibuffer");
    ops::put(&ctx, cell, encode(&owner)).unwrap();
    assert!(!listed());
    assert_eq!(ops::put(&ctx, cell, encode(&owner)), Err(Error::Busy));
    host.unload("minibuffer").unwrap();
    assert!(ops::info(&ctx, draft).is_err());
}

#[test]
fn only_the_focused_named_transcript_appears_in_the_bufferline() {
    let (_rig, _host, _editor, mut tui) = scene("chrome-transcripts", b"abc\n");
    typed(&mut tui, ":cli<CR>");
    assert_eq!(frame(&mut tui).lines[0].trim_end(), "one");
    typed(&mut tui, "<C-d>");
    assert_eq!(frame(&mut tui).lines[0].trim_end(), "*one");
    typed(&mut tui, ":FipeRepl<CR>");
    let shown = frame(&mut tui);
    let (name, _) = shown.status.split_once("  ").unwrap();
    assert!(name.starts_with("[Fipe REPL "));
    assert_eq!(shown.lines[0].trim_end(), format!("one  *{name}"));
    typed(&mut tui, "<Esc>:e one<CR>");
    assert_eq!(frame(&mut tui).lines[0].trim_end(), "*one");
}

#[test]
fn an_unloaded_bar_releases_its_attachment_and_draft() {
    let (_rig, host, _editor, mut tui) = scene("chrome-unload", b"abc\n");
    frame(&mut tui);
    let ctx = host.own();
    let node = at(&ctx, "/self/dev/regions/bufferline");
    let watching = ops::watch(&ctx, node).unwrap();
    let cursor = ops::since(&ctx, 0).unwrap().1;
    host.unload("bufferline").unwrap();
    assert!(cell::resolve(&ctx, ROOT, "/self/dev/regions/bufferline").is_err());
    let events = ops::since(&ctx, cursor).unwrap().0;
    assert!(
        events.iter().any(|event| event.rd == node && event.kind == Kind::Gone)
    );
    ops::shut(&ctx, &[watching]);
    tui.tick().unwrap();
    assert_eq!(frame(&mut tui).lines[0].trim_end(), "abc");
}

#[test]
fn progress_moves_and_disappears_without_work_on_bar_reads() {
    let mut source = b"abc\n".repeat(250_000);
    source.extend_from_slice(b"needle\n");
    let (_rig, host, editor, mut tui) = scene("chrome-progress", &source);
    frame(&mut tui);
    typed(&mut tui, "/needle");
    let prompt = frame(&mut tui).lines.pop().unwrap();
    assert_eq!(prompt, "/needle");
    typed(&mut tui, "<CR>");
    let word = frame(&mut tui).status;
    assert!(word.contains("SEARCHING "), "{word}");
    assert!(word.contains('%'), "{word}");
    let ctx = host.own();
    let source = at(&ctx, "/self/vim/search");
    let view: Rd = decode(&ops::bytes(&ctx, source).unwrap()).unwrap();
    let progress = ops::lookup(&ctx, view, "progress").unwrap();
    let before = reovim_sdk::progress::read(&ctx, progress).unwrap();
    let bar = at(&ctx, "/self/dev/regions/statusline/view");
    for _ in 0..4 {
        ops::bytes(&ctx, bar).unwrap();
    }
    assert_eq!(reovim_sdk::progress::read(&ctx, progress), Ok(before));
    let mut turns = 0;
    while editor.waiting() {
        tui.tick().unwrap();
        turns += 1;
        assert!(turns < 1000, "bounded search completes");
    }
    let word = frame(&mut tui).status;
    assert!(!word.contains("SEARCHING"), "{word}");
    assert!(word.contains("[1/1]"), "{word}");
    typed(&mut tui, "gg/absent<CR>");
    assert!(frame(&mut tui).status.contains("SEARCHING"));
    typed(&mut tui, "<C-c>");
    let cancelled = frame(&mut tui).status;
    assert!(!cancelled.contains('%'), "{cancelled}");
}

#[test]
fn a_non_buffer_overlay_keeps_the_editor_usable() {
    let (_rig, host, editor, mut tui) = scene("chrome-overlay", b"abc\n");
    frame(&mut tui);
    let ctx = host.own();
    let root = at(&ctx, "/self/dev/windows/0");
    let h = ctx.open(root, Rights::WRITE).unwrap();
    let mut calls: &dyn Calls = &ctx;
    window::Call(&mut calls, h).paint("TETROMINO\n|board|".into()).unwrap();
    tui.tick().unwrap();
    let painted = frame(&mut tui);
    assert_eq!(painted.lines[1], "TETROMINO");
    assert_eq!(editor.text(), "abc\n");
    window::Call(&mut calls, h).clear().unwrap();
    ops::close(&ctx, h).unwrap();
    tui.tick().unwrap();
    assert_eq!(frame(&mut tui).lines[1], "abc");
}

#[test]
fn fallback_runs_only_after_passive_bars_are_detached() {
    let (_rig, host, _editor, mut tui) = scene("chrome-fallback", b"abc\n");
    frame(&mut tui);
    host.unload("statusline").unwrap();
    tui.tick().unwrap();
    let without_status = frame(&mut tui);
    assert_eq!(without_status.lines[0].trim_end(), "*one");
    assert_eq!(without_status.status, "", "remaining chrome owns presentation");
    host.unload("bufferline").unwrap();
    tui.tick().unwrap();
    assert_eq!(frame(&mut tui).status, "one  1:1  r1   ");
}

#[test]
fn replace_mode_is_presented_by_its_own_name() {
    let (_rig, _host, editor, mut tui) = scene("chrome-replace", b"first\n");
    frame(&mut tui);
    typed(&mut tui, "RX");
    assert!(frame(&mut tui).status.contains("-- REPLACE --"));
    assert_eq!(editor.text(), "Xirst\n");
    typed(&mut tui, "<Esc>");
    assert!(!frame(&mut tui).status.contains("-- REPLACE --"));
}

#[test]
fn bars_follow_focused_window_and_retire_the_closed_context() {
    let (_rig, host, _editor, mut tui) =
        scene("chrome-window-focus", b"first\nsecond\nthird\n");
    frame(&mut tui);
    typed(&mut tui, "<C-w>vjj");
    assert!(frame(&mut tui).status.starts_with("one  3:1"));
    typed(&mut tui, "<C-w>w");
    assert!(frame(&mut tui).status.starts_with("one  1:1"));
    typed(&mut tui, ":vnew<CR>");
    let opened = frame(&mut tui);
    assert!(opened.lines[0].contains("*[No Name]"));
    assert!(opened.status.starts_with("[No Name]  1:1"), "{}", opened.status);
    typed(&mut tui, "<C-w>c");
    let closed = frame(&mut tui);
    assert!(closed.lines[0].contains("*one"));
    assert!(closed.status.starts_with("one  "));
    let ctx = host.own();
    let current = at(&ctx, "/self/dev/regions/statusline/view");
    let view: window::View =
        decode(&ops::bytes(&ctx, current).unwrap()).unwrap();
    assert_ne!(view.over, NONE);
    typed(&mut tui, ":1only<CR>");
    assert!(frame(&mut tui).status.starts_with("one  3:1"));
}

#[test]
fn fixed_row_status_uses_global_positions_with_chrome_and_resize() {
    let (rig, _host, _editor, mut tui) = scene("chrome-paged", b"small\n");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    std::fs::File::create(rig.dir().join("large"))
        .unwrap()
        .set_len(100_000_000)
        .unwrap();
    typed(&mut tui, ":e large<CR>:mount hex<CR>3125001G10l");
    let middle = frame(&mut tui);
    assert!(middle.status.contains("3125001:11"), "{}", middle.status);
    typed(&mut tui, "G");
    let last = tui.frame(100, 40).unwrap();
    assert!(last.status.contains("6250000:11"), "{}", last.status);
    typed(&mut tui, ":set number<CR>gg");
    let first = frame(&mut tui);
    assert!(first.lines.iter().any(|line| line.contains("00000000:")));
}

#[test]
fn ruler_counts_source_lines_above_and_below_the_painted_window() {
    let text = "twenty columns exactly and more\n".repeat(8);
    let (_rig, _, _, mut tui) = scene("ruler-boundaries", text.as_bytes());
    for (keys, height, ruler) in
        [("", 10, "All"), ("", 8, "Top"), ("2Gzt", 8, "50%"), ("G", 8, "Bot")]
    {
        typed(&mut tui, keys);
        let f = tui.frame(20, height).unwrap();
        assert!(
            f.status.split_whitespace().any(|w| w == ruler),
            "{keys} {height}: {:?}",
            f.status
        );
    }
    typed(&mut tui, "gg:set wrap<CR>");
    let f = tui.frame(20, 10).unwrap();
    assert!(f.status.contains("Top"), "{:?}", f.status);
}

/// Every control character a text and a name can hold, in the text, the
/// tab lines and the status row, and none of them in the frame.
#[test]
fn control_characters_are_shown_wherever_they_are_drawn() {
    let all = || ('\u{1}'..='\u{9f}').filter(|c| c.is_control());
    let named = all().fold(String::from("\x1b]2;T\x07"), |name, c| {
        name + c.encode_utf8(&mut [0; 4])
    });
    let line = all().filter(|c| *c != '\n').collect::<String>();
    let text = format!("\0{line}|\n");
    let (_rig, _host, _editor, mut tui) =
        over("chrome-controls", &named, text.as_bytes());
    let shown = reovim_client_api::one_line(&named);
    let first = plain(&mut tui);
    assert!(first.lines[0].contains(&*shown), "{:?}", first.lines[0]);
    assert!(first.status.contains(&*shown), "{:?}", first.status);
    let row = first.lines[1].trim_end();
    assert!(row.starts_with("^@^A^B^C^D^E^F^G^H      ^K^L"), "{row:?}");
    assert!(row.contains("^[^\\^]^^^_^?<80><81>"), "{row:?}");
    assert!(row.ends_with("<9e><9f>|"), "{row:?}");
    typed(&mut tui, "$");
    assert_eq!(usize::from(plain(&mut tui).cursor.1), row.len() - 1);
    // The line of the tabs has the name too.
    typed(&mut tui, ":tabnew<CR>");
    plain(&mut tui);
}

/// The next frame, which holds no control character.
fn plain(tui: &mut Tui) -> reovim_client_tui::Frame {
    let frame = tui.frame(320, 10).unwrap();
    for row in frame.lines.iter().chain([&frame.status]) {
        assert!(!row.contains(char::is_control), "{row:?}");
    }
    frame
}
