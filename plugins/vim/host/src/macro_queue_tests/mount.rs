//! A view that is told of a save which did not begin in it.

extern crate std;

use super::*;
use crate::mount::all_sent;
use reovim_client_region::messages;
use reovim_rig::{Rig, typed};
use reovim_text_api::{SAVE_STATUS_BYTES, publish};

/// Over 64 MiB, so the text and the view are paged.
const PAGED: usize = 68_000_000;

struct Mounted {
    rig: Rig,
    editor: Rc<Editor>,
    host: Rc<reovim_client::Host>,
    /// The editor as a module of the Client.
    module: reovim_kernel_interface::ModuleId,
    tui: reovim_client_tui::Tui,
    file: Rd,
    view: Rd,
}

/// `big` changed in Hex, then shown again as a new view of the change.
fn mounted(name: &str, bytes: &[u8]) -> Mounted {
    mounted_in(Rig::new(name), bytes)
}

fn mounted_in(rig: Rig, bytes: &[u8]) -> Mounted {
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    rig.file("big", bytes);
    let host = rig.utilities();
    let editor = Editor::new();
    let plugin = editor.clone();
    let dev = reovim_client::dev::boot(
        &host,
        alloc::boxed::Box::new(move |_| Some(("vim".into(), plugin.booted()))),
        rig.clipping(),
        "",
        None,
        None,
        "",
    )
    .unwrap();
    let boot = editor.booted();
    let module = host.load("vim", boot.module, boot.drivers).unwrap();
    let mini = reovim_plugin_minibuffer::boot();
    host.load("minibuffer", mini.module, mini.drivers).unwrap();
    let mut tui = reovim_client_tui::Tui::open(host.clone(), dev).unwrap();
    tui.frame(80, 24).unwrap();
    typed(&mut tui, ":e big<CR>:mount hex<CR>10lr4:umount<CR>");
    let file = editor.vim.borrow().buffer().unwrap();
    typed(&mut tui, ":mount hex<CR>");
    let view = editor.view_of(file).unwrap();
    assert!(editor.text().starts_with("00000000"));
    Mounted { rig, editor, host, module, tui, file, view }
}

/// The file is saved, and the editor not told.
fn saved(host: &reovim_client::Host, draft: Rd) {
    let ctx = host.own();
    let h = ctx.open(draft, Rights::WRITE).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let job = publish::Call(&mut calls, h).start_save(0).unwrap();
    ops::close(&ctx, h).unwrap();
    let held = ops::watch(&ctx, job).unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        assert!(std::time::Instant::now() < end);
        host.poll_owned();
        host.serve();
        let status = ops::read(&ctx, held, 0, SAVE_STATUS_BYTES).unwrap();
        let status: publish::Status = decode(&status).unwrap();
        assert_eq!(status.error, "");
        if status.done {
            break;
        }
        std::thread::yield_now();
    }
    ops::close(&ctx, held).unwrap();
}

fn changed(ctx: &dyn Calls, draft: Rd) -> bool {
    let now = changes(ctx, draft).unwrap();
    now.head != now.published
}

#[test]
fn a_paged_view_reads_that_its_file_is_saved() {
    let Mounted { rig, editor, host, mut tui, file, view, .. } =
        mounted("paged-landing", &alloc::vec![b'0'; PAGED]);
    let ctx = host.own();
    saved(&host, file);
    assert_eq!(rig.disk("big")[..2], *b"@0");
    // The save of another file is none of this one.
    for (landed, change) in [(view, true), (file, false)] {
        editor.view_landed(Some(landed));
        typed(&mut tui, "l");
        assert_eq!(changed(&ctx, view), change);
    }
    // What is typed there later is a change again, and is kept.
    let first = || editor.text().lines().next().map(String::from);
    let saved = first();
    typed(&mut tui, "011lr5");
    let edited = first();
    assert_ne!(edited, saved);
    editor.view_landed(Some(file));
    typed(&mut tui, "l");
    assert!(changed(&ctx, view));
    assert_eq!(first(), edited);
}

/// The view can be read again only when the server has all of it.
#[test]
fn a_change_on_its_way_when_the_save_lands_is_kept() {
    let Mounted { rig, editor, host, mut tui, file, view, .. } =
        mounted("unsent-landing", b"00\n");
    let ctx = host.own();
    saved(&host, file);
    let frame = host.wire().frame_scope();
    rig.hold_flush(true);
    // The first is on the wire, and the second waits for it.
    typed(&mut tui, "011lr5");
    typed(&mut tui, "2lr6");
    assert_eq!(all_sent(&ctx, view), Ok(false));
    editor.view_landed(Some(file));
    tui.tick().unwrap();
    assert_eq!(editor.message(), "", "it is not read yet");
    // What the server answers is taken outside a frame.
    drop(frame);
    rig.hold_flush(false);
    for _ in 0..512 {
        host.poll_owned();
        host.serve();
        typed(&mut tui, "l");
    }
    assert!(editor.text().starts_with("00000000: 4536"));
    assert!(changed(&ctx, view));
}

fn insert(ctx: &dyn Calls, draft: Rd, text: String) {
    let h = ctx.open(draft, Rights::READ | Rights::WRITE).unwrap();
    let edit = text::Edit { at: 0, len: 0, text };
    text::Call(&mut &*ctx, h).replace(edit).unwrap();
    ops::close(ctx, h).unwrap();
}

/// A quit reads the state of the Buffer below a view, which does not have
/// what is still on its way from the text.
#[test]
fn a_text_below_a_view_on_its_way_is_unsaved() {
    let Mounted { rig, editor, host, tui: _tui, file, .. } =
        mounted("unsent-below", b"00\n");
    let ctx = host.own();
    saved(&host, file);
    assert_eq!(editor.unsaved_draft(&ctx, file), Ok(false));
    let frame = host.wire().frame_scope();
    rig.hold_flush(true);
    insert(&ctx, file, "x".into());
    assert_eq!(editor.unsaved_draft(&ctx, file), Ok(true));
    drop(frame);
    rig.hold_flush(false);
}

#[test]
fn a_text_below_a_view_that_is_refused_is_unsaved() {
    let Mounted { rig: _rig, editor, host, tui: _tui, file, .. } =
        mounted_in(Rig::holding("refused-below", 64), b"00\n");
    let ctx = host.own();
    saved(&host, file);
    insert(&ctx, file, "x".repeat(200));
    assert_eq!(all_sent(&ctx, file), Ok(true), "only the refusal tells");
    assert_eq!(editor.unsaved_draft(&ctx, file), Ok(true));
}

#[test]
fn a_view_that_cannot_be_read_after_a_save_says_so_once() {
    let Mounted { rig: _rig, editor, host, module, tui: _tui, file, view } =
        mounted("unread-landing", b"00\n");
    let ctx = host.own();
    saved(&host, file);
    editor.view_landed(Some(file));
    let own = host.calls(module);
    let refused =
        Refused { calls: &own, info: None, opening: Some(view), lookup: None };
    let told = || {
        let rd = cell::resolve(&ctx, ROOT, "/self/vim/messages").unwrap();
        let all = messages::parse(&ops::bytes(&ctx, rd).unwrap()).unwrap();
        let word = "Saved, but the view was not read: Denied";
        all.iter().filter(|message| message.text == word).count()
    };
    for _ in 0..2 {
        editor.poll_save(&refused).unwrap();
        assert_eq!(told(), 1);
    }
    assert!(changed(&ctx, view));
}
