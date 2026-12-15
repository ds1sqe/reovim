//! Generic mount commands through the same Client and TUI as normal editing.
mod common;

use std::rc::Rc;

use common::{completed, one};
use reovim_client::Host;
use reovim_client_api::{draft, windows::windows};
use reovim_client_tui::{Step, Tui};
use reovim_kernel_interface::{
    Booted, Calls, Driver, Error, Hash, Module, Rd, Reply, Rights,
};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened};
use reovim_sdk::{cell, decode, ops, walk::ROOT};

struct Scene {
    rig: Rig,
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
}

impl Scene {
    fn new(name: &str) -> Self {
        Self::with_hex(name, reovim_module_hex::boot(""))
    }

    fn with_hex(name: &str, hex: Booted) -> Self {
        Self::with_bytes(name, hex, &[0, 255, 65, 46])
    }

    fn text(name: &str) -> Self {
        Self::with_bytes(name, reovim_module_hex::boot(""), b"you\n")
    }

    fn with_bytes(name: &str, hex: Booted, bytes: &[u8]) -> Self {
        let rig = Rig::new(name);
        rig.load("hex", hex).unwrap();
        rig.file("f", bytes);
        rig.file("other", b"other\n");
        let host = rig.utilities();
        let editor = Editor::new();
        let mut tui = opened(
            &host,
            one(editor.clone()),
            rig.clipping(),
            "",
            Some("f"),
            None,
        )
        .unwrap();
        tui.frame(80, 24).unwrap();
        Self { rig, host, editor, tui }
    }

    fn go(&mut self, keys: &str) -> Step {
        completed(&self.host, &mut self.tui, keys)
    }

    fn rd(&self, path: &str) -> Rd {
        cell::resolve(&self.host.own(), ROOT, path).unwrap()
    }

    fn view(&self) -> Rd {
        let ctx = self.host.own();
        let draft = self.tui.over().unwrap();
        let pointer = ops::lookup(&ctx, draft, "over").unwrap();
        decode(&ops::bytes(&ctx, pointer).unwrap()).unwrap()
    }
}

#[test]
fn mount_r_replace_repeat_undo_save_and_umount_keep_one_source() {
    let mut scene = Scene::new("vim-hex");
    let original = scene.tui.over().unwrap();
    scene.go(":mount hex<Enter>");
    let view = scene.view();
    assert!(
        scene.editor.text().starts_with("00000000: 00ff 412e"),
        "text={:?}, message={:?}",
        scene.editor.text(),
        scene.editor.message()
    );
    scene.go("10lrA");
    assert!(scene.editor.text().starts_with("00000000: a0ff 412e"));
    scene.go("l.");
    assert!(scene.editor.text().starts_with("00000000: aaff 412e"));
    scene.go("u");
    assert!(scene.editor.text().starts_with("00000000: a0ff 412e"));
    scene.go("<C-r>");
    assert!(scene.editor.text().starts_with("00000000: aaff 412e"));
    scene.go("010lR41<Esc>");
    assert!(scene.editor.text().starts_with("00000000: 41ff 412e"));
    assert_eq!(scene.editor.text().as_bytes()[51], b'A');
    scene.go(":w<Enter>");
    assert_eq!(scene.rig.disk("f"), [65, 255, 65, 46]);
    scene.go(":umount<Enter>");
    assert_eq!(scene.tui.over(), Some(original));
    assert!(ops::info(&scene.host.own(), view).is_err());
    let ctx = scene.host.own();
    assert_eq!(ops::bytes(&ctx, original).unwrap(), [65, 255, 65, 46]);
    scene.go("<C-^>");
    assert_eq!(scene.editor.message(), "E23: No alternate file");
    assert_eq!(scene.tui.over(), Some(original));
}

#[test]
fn invalid_cells_and_length_changes_are_not_fatal_and_do_not_save_a_dump() {
    let mut scene = Scene::new("vim-hex-refused");
    scene.go(":mount hex<Enter>");
    let canonical = scene.editor.text();
    scene.go("rF");
    assert_eq!(scene.editor.text(), canonical);
    assert!(scene.editor.message().contains("refused"));
    scene.go("10lx");
    assert_eq!(scene.editor.text(), canonical);
    scene.go("iZ<Esc>");
    assert_eq!(scene.editor.text(), canonical);
    scene.go("051lr.");
    scene.go(":w<Enter>");
    assert_eq!(scene.rig.disk("f"), [46, 255, 65, 46]);
}

#[test]
fn replacing_the_context_releases_the_mounted_draft_and_root() {
    let mut scene = Scene::new("vim-hex-retire");
    scene.go(":mount hex<Enter>");
    scene.go("10lrA");
    let view = scene.view();
    let mounted = scene.tui.over().unwrap();
    scene.go(":e other<Enter>");
    assert!(ops::info(&scene.host.own(), mounted).is_err());
    assert!(ops::info(&scene.host.own(), view).is_err());
    assert_eq!(scene.editor.text(), "other\n");
    let original = scene.rd("/self/dev/buffers/0");
    assert_eq!(
        ops::bytes(&scene.host.own(), original).unwrap(),
        [160, 255, 65, 46]
    );
}

#[test]
fn ordinary_direct_text_flush_keeps_content_generation() {
    let scene = Scene::new("vim-direct-text-generation");
    let ctx = scene.host.own();
    let mut calls = &ctx as &dyn Calls;
    let file = scene.rd("/module/fs/root/other");
    let opener = scene.rd("/module/text/open");
    let h = ctx.open(opener, Rights::WRITE).unwrap();
    let source = reovim_text_api::open::Call(&mut calls, h).open(file).unwrap();
    ops::close(&ctx, h).unwrap();
    let direct = reovim_client_region::drafted(&ctx, Some(source)).unwrap();
    let h = ctx.open(direct, Rights::READ | Rights::WRITE).unwrap();
    reovim_text_api::text::Call(&mut calls, h)
        .replace(reovim_text_api::text::Edit {
            at: 0,
            len: 1,
            text: "O".into(),
        })
        .unwrap();
    let before = draft::Call(&mut calls, h).generation().unwrap();
    draft::Call(&mut calls, h).sync().unwrap();
    assert_eq!(draft::Call(&mut calls, h).generation().unwrap(), before);
    assert_eq!(ops::bytes(&ctx, direct).unwrap(), b"Other\n");
    let pointer = ops::lookup(&ctx, direct, "over").unwrap();
    assert_eq!(decode::<Rd>(&ops::bytes(&ctx, pointer).unwrap()), Ok(source));
}

#[test]
fn canonical_corrections_use_client_generation_tokens() {
    use reovim_text_api::{readback, text};
    let mut scene = Scene::new("hex-readback-generation");
    scene.go(":mount hex<Enter>");
    let ctx = scene.host.own();
    let mut calls = &ctx as &dyn Calls;
    let h = ctx
        .open(scene.tui.over().unwrap(), Rights::READ | Rights::WRITE)
        .unwrap();
    text::Call(&mut calls, h)
        .replace(text::Edit { at: 10, len: 1, text: "A".into() })
        .unwrap();
    let before = draft::Call(&mut calls, h).generation().unwrap();
    draft::Call(&mut calls, h).sync().unwrap();
    let after = draft::Call(&mut calls, h).generation().unwrap();
    assert!(after > before);
    let change = readback::Call(&mut calls, h).changed(before).unwrap();
    assert_eq!(change.revision, after);
    assert_eq!(change.edits[0].at, 0);
    assert!(change.edits[0].text.starts_with("00000000: a0ff"));
    assert_eq!(
        readback::Call(&mut calls, h).changed(after),
        Err(reovim_kernel_interface::Error::Stale)
    );
}

#[test]
fn mounted_views_live_until_the_last_window_leaves_them() {
    use reovim_client_api::windows::windows;
    use reovim_client_api::{NONE, open};
    let mut scene = Scene::new("vim-hex-window-lease");
    let original = scene.tui.over().unwrap();
    scene.go(":mount hex<Enter>");
    let mounted = scene.tui.over().unwrap();
    let view = scene.view();
    let host = scene.host.clone();
    let ctx = host.own();
    let manager = scene.rd("/self/dev/windows");
    let h = ctx.open(manager, Rights::READ | Rights::WRITE).unwrap();
    let mut caller: &dyn Calls = &ctx;
    let mut call = windows::Call(&mut caller, h);
    let first = call.current().unwrap().window;
    call.split(windows::Split {
        window: NONE,
        ask: open::Ask {
            target: NONE,
            plugin: String::new(),
            name: String::new(),
            line: 0,
            locator: String::new(),
        },
        axis: 1,
        before: false,
        size: 0,
    })
    .unwrap();
    scene.tui.tick().unwrap();
    scene.tui.frame(80, 24).unwrap();
    scene.go("10lrA");
    scene.go(":e other<Enter>");
    assert_eq!(scene.editor.text(), "other\n");
    assert!(ops::info(&ctx, mounted).is_ok());
    assert!(ops::info(&ctx, view).is_ok());
    call.close(first).unwrap();
    ops::close(&ctx, h).unwrap();
    scene.tui.tick().unwrap();
    scene.tui.frame(80, 24).unwrap();
    assert!(ops::info(&ctx, mounted).is_err());
    assert!(ops::info(&ctx, view).is_err());
    assert_eq!(ops::bytes(&ctx, original).unwrap(), [160, 255, 65, 46]);
    assert_eq!(scene.editor.text(), "other\n");
}

impl Scene {
    fn large(name: &str) -> Self {
        Self::large_source(name, false)
    }

    fn large_source(name: &str, linked: bool) -> Self {
        let rig = Rig::new(name);
        rig.load("hex", reovim_module_hex::boot("")).unwrap();
        std::fs::File::create(rig.dir().join("f"))
            .unwrap()
            .set_len(100_000_000)
            .unwrap();
        if linked {
            std::fs::hard_link(rig.dir().join("f"), rig.dir().join("alias"))
                .unwrap();
        }
        let host = rig.utilities();
        let editor = Editor::new();
        let mut tui = opened(
            &host,
            one(editor.clone()),
            rig.clipping(),
            "",
            Some("f"),
            None,
        )
        .unwrap();
        tui.frame(80, 24).unwrap();
        Self { rig, host, editor, tui }
    }

    fn source_byte(&self, at: u64) -> u8 {
        let ctx = self.host.own();
        let mut calls: &dyn Calls = &ctx;
        let original = self.rd("/self/dev/buffers/0");
        let over = ops::lookup(&ctx, original, "over").unwrap();
        let source: Rd = decode(&ops::bytes(&ctx, over).unwrap()).unwrap();
        let h = ctx.open(source, Rights::READ).unwrap();
        Self::read_source(&mut calls, h, at)
    }

    fn read_source(
        calls: &mut &dyn Calls,
        h: reovim_kernel_interface::Handle,
        at: u64,
    ) -> u8 {
        use reovim_text_api::bytes;
        let shape = bytes::Call(calls, h).snapshot().unwrap();
        let data = bytes::Call(calls, h)
            .read(bytes::Read { expected: shape.revision, at, len: 1 })
            .unwrap();
        ops::close(*calls, h).unwrap();
        data[0]
    }
}

#[test]
fn large_fixed_rows_keep_global_motions_edits_history_and_viewport() {
    let mut scene = Scene::large("vim-large-hex");
    assert_eq!(
        scene.editor.text(),
        "100000000 bytes; mount a view to inspect\n"
    );
    let original = scene.tui.over().unwrap();
    scene.go(":mount hex<CR>");
    assert!(scene.editor.text().starts_with("00000000: 0000"));
    scene.go("3125001G10lrA");
    assert!(
        scene.editor.text().contains("02faf080: a000 0000"),
        "text={:?}, message={:?}",
        scene.editor.text(),
        scene.editor.message()
    );
    assert_eq!(scene.source_byte(50_000_000), 160);
    let frame = scene.tui.frame(80, 24).unwrap();
    assert!(frame.status.contains("3125001:11"), "{}", frame.status);
    scene.go("G0r0");
    assert!(scene.editor.message().contains("refused"));
    scene.go("10lrB");
    assert_eq!(scene.source_byte(99_999_984), 176);
    scene.go("u");
    assert_eq!(scene.source_byte(99_999_984), 0);
    scene.go("<C-r>");
    assert_eq!(scene.source_byte(99_999_984), 176);
    scene.go("gg");
    assert!(scene.tui.frame(80, 24).unwrap().lines[0].contains("00000000:"));
    scene.go("300j");
    assert!(scene.tui.frame(80, 24).unwrap().status.contains("301:11"));
    scene.go(":set number<CR>");
    let frame = scene.tui.frame(100, 40).unwrap();
    assert!(frame.lines.iter().any(|line| line.contains("301 ")));
    scene.go("/");
    assert!(scene.editor.message().contains("Unsupported"));
    scene.go(":%s/0/1/g<CR>");
    assert!(scene.editor.message().contains("Unsupported"));
    scene.go(":umount<CR>");
    assert_eq!(scene.tui.over(), Some(original));
    assert_eq!(
        scene.editor.text(),
        "100000000 bytes; mount a view to inspect\n"
    );
}

#[test]
fn large_hex_writes_source_bytes_while_later_edits_remain_modified() {
    use reovim_rig::{save_state, typed};
    use reovim_text_api::history;
    use std::os::unix::fs::FileExt;
    let mut scene = Scene::large("vim-large-save");
    scene.go(":mount hex<CR>3125001G10lrA");
    let sequence = save_state(&scene.host).unwrap().sequence;
    typed(&mut scene.tui, ":w<CR>");
    assert_eq!(save_state(&scene.host).unwrap().phase, "running");
    typed(&mut scene.tui, "jrB");
    assert_eq!(scene.source_byte(50_000_016), 176);
    reovim_rig::finish_write_since(&scene.host, &mut scene.tui, sequence);
    assert_eq!(save_state(&scene.host).unwrap().phase, "done");
    let file = std::fs::File::open(scene.rig.dir().join("f")).unwrap();
    let mut saved = [0; 17];
    file.read_exact_at(&mut saved, 50_000_000).unwrap();
    assert_eq!(saved[0], 160);
    assert_eq!(saved[16], 0, "later edit is not in the captured save");
    let ctx = scene.host.own();
    let mut calls: &dyn Calls = &ctx;
    let h = ctx.open(scene.tui.over().unwrap(), Rights::READ).unwrap();
    let tree = history::Call(&mut calls, h).tree().unwrap();
    assert_ne!(tree.head, tree.published);
    ops::close(&ctx, h).unwrap();
    scene.go(":w<CR>");
    let file = std::fs::File::open(scene.rig.dir().join("f")).unwrap();
    file.read_exact_at(&mut saved, 50_000_000).unwrap();
    assert_eq!(saved[16], 176);
    scene.go("u");
    assert_eq!(scene.source_byte(50_000_016), 0);
    scene.go("<C-r>");
    assert_eq!(scene.source_byte(50_000_016), 176);
}

#[test]
fn large_hex_names_refusal_of_link_preserving_in_place_save() {
    use std::os::unix::fs::FileExt;
    let mut scene = Scene::large_source("vim-large-linked-save", true);
    scene.go(":mount hex<CR>10lrA:w<CR>");
    let expected = format!(
        "E212: Can't open file for writing: {} has other names and is too \
         large to be written over in place. Use :w OTHERNAME to save \
         under another name",
        scene.rig.dir().join("f").display()
    );
    assert_eq!(scene.editor.message(), expected);
    scene.go(":q<CR>");
    assert!(scene.editor.message().starts_with("E37:"));
    assert_eq!(scene.source_byte(0), 160);
    let mut byte = [0];
    let alias = scene.rig.dir().join("alias");
    let file = std::fs::File::open(alias).unwrap();
    file.read_exact_at(&mut byte, 0).unwrap();
    assert_eq!(byte, [0]);
}

#[test]
fn distant_splits_keep_both_global_views_while_distant_window_is_focused() {
    let mut scene = Scene::large("vim-large-splits");
    let host = scene.host.clone();
    scene.go(":mount hex<CR>");
    let ctx = host.own();
    scene.go("1001G");
    let manager = scene.rd("/self/dev/windows");
    let h = ctx.open(manager, Rights::READ | Rights::WRITE).unwrap();
    let mut calls = &ctx as &dyn Calls;
    let mut windows = reovim_client_api::windows::windows::Call(&mut calls, h);
    let first = windows.current().unwrap().window;
    let original_view: reovim_client_api::window::View = decode(
        &ops::bytes(&ctx, cell::resolve(&ctx, first, "view").unwrap()).unwrap(),
    )
    .unwrap();
    let second = split(&mut windows);
    scene.go("3125001G2");
    let before = windows.current().unwrap();
    assert_eq!(before.window, second);
    assert_ne!(first, second);
    let pending = scene.editor.state();
    assert_eq!(pending.showcmd, "2");
    let view = |window| {
        let rd = cell::resolve(&ctx, window, "view").unwrap();
        decode::<reovim_client_api::window::View>(
            &ops::bytes(&ctx, rd).unwrap(),
        )
        .unwrap()
    };
    let first_view = view(first);
    let second_view = view(second);
    assert_eq!(first_view.cursor, 1000 * 68);
    assert_eq!(first_view.top, original_view.top);
    assert_eq!(first_view.over, second_view.over);
    assert_eq!(second_view.cursor, 3_125_000 * 68);
    assert!(second_view.top <= second_view.cursor);

    let frame = scene.tui.frame(160, 24).unwrap();
    assert!(frame.lines.iter().any(|line| line.contains("00003e80:")));
    assert!(frame.lines.iter().any(|line| line.contains("02faf080:")));
    assert_eq!(scene.editor.state(), pending);
    assert_eq!(windows.current().unwrap(), before);
    assert_eq!(view(first), first_view);
    assert_eq!(view(second), second_view);
    windows
        .focus(reovim_client_api::windows::windows::Focus {
            window: first,
            direction: String::new(),
        })
        .unwrap();
    assert_eq!(scene.editor.position(), (1000, 0));
    let frame = scene.tui.frame(160, 24).unwrap();
    assert!(frame.lines.iter().any(|line| line.contains("00003e80:")));
    assert!(frame.lines.iter().any(|line| line.contains("02faf080:")));
    scene.go("10lrA");
    assert_eq!(scene.source_byte(16_000), 160);
    scene.go("<C-w>w");
    assert_eq!(windows.current().unwrap().window, second);
    assert_eq!(scene.editor.position(), (3_125_000, 0));
    scene.go("u");
    assert_eq!(scene.source_byte(16_000), 0);
    scene.go("<C-r>");
    assert_eq!(scene.source_byte(16_000), 160);
    scene.go("3125001G<C-w>w");
    assert_eq!(windows.current().unwrap().window, first);
    scene.go("3");
    let focused = windows.current().unwrap();
    let pending = scene.editor.state();
    assert_eq!(pending.showcmd, "3");
    std::fs::OpenOptions::new()
        .write(true)
        .open(scene.rig.dir().join("f"))
        .unwrap()
        .set_len(0)
        .unwrap();
    assert!(
        windows
            .focus(reovim_client_api::windows::windows::Focus {
                window: second,
                direction: String::new(),
            })
            .is_err()
    );
    assert_eq!(windows.current().unwrap(), focused);
    assert_eq!(scene.editor.state(), pending);
    assert_eq!(scene.editor.position().0, 1000);
    ops::close(&ctx, h).unwrap();
}

fn split(call: &mut windows::Call<'_, &dyn Calls>) -> Rd {
    call.split(windows::Split {
        window: reovim_client_api::NONE,
        ask: reovim_client_api::open::Ask {
            target: reovim_client_api::NONE,
            plugin: String::new(),
            name: String::new(),
            line: 0,
            locator: String::new(),
        },
        axis: 1,
        before: false,
        size: 0,
    })
    .unwrap()
}

#[test]
fn paged_folds_are_explicitly_unsupported() {
    let mut scene = Scene::large("vim-paged-fold-capability");
    let host = scene.host.clone();
    scene.go(":mount hex<CR>");
    let ctx = host.own();
    let window = scene.rd("/self/dev/windows/0");
    let context: reovim_client_api::chrome::regions::Context = decode(
        &ops::bytes(&ctx, cell::resolve(&ctx, window, "context").unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(context.folds, reovim_client_api::NONE);
    scene.go(":set fdm=indent<CR>");
    assert!(scene.editor.message().contains("Unsupported folds"));
    scene.go("zc");
    assert!(scene.editor.message().contains("Unsupported folds"));
    scene.go("1001G<C-w>v3125001G");
    let frame = scene.tui.frame(160, 24).unwrap();
    assert!(frame.lines.iter().any(|line| line.contains("00003e80:")));
    assert!(frame.lines.iter().any(|line| line.contains("02faf080:")));
    let view_rd = cell::resolve(&ctx, window, "view").unwrap();
    let before: reovim_client_api::window::View =
        decode(&ops::bytes(&ctx, view_rd).unwrap()).unwrap();
    let active = scene.editor.position();
    let mut wheel = reovim_client_api::windows::pointer::Event {
        seq: 0,
        when: 0,
        source: ROOT,
        window: ROOT,
        mapping: 0,
        row: 1,
        col: 82,
        action: 3,
        button: 0,
        modifiers: 0,
        dy: 3,
        dx: 0,
        host_momentum: false,
    };
    scene.tui.pointer(wheel.clone()).unwrap();
    scene.tui.tick().unwrap();
    let after: reovim_client_api::window::View =
        decode(&ops::bytes(&ctx, view_rd).unwrap()).unwrap();
    assert_eq!(after.top, before.top + 3 * 68);
    assert_eq!(scene.editor.position(), active);
    scene.tui.frame(160, 24).unwrap();
    wheel.dy = -4000;
    scene.tui.pointer(wheel).unwrap();
    scene.tui.tick().unwrap();
    let refused: reovim_client_api::window::View =
        decode(&ops::bytes(&ctx, view_rd).unwrap()).unwrap();
    assert_eq!((refused.top, refused.cursor), (after.top, after.cursor));
    assert_eq!(scene.editor.position(), active);
    scene.tui.frame(100, 40).unwrap();
}

#[test]
fn pending_replacement_preserves_global_page_admission_and_history() {
    use reovim_kernel_interface::Error;
    use reovim_text_api::history;
    let mut scene = Scene::large("pending-global-page");
    let host = scene.host.clone();
    let ctx = host.own();
    let original = scene.tui.over().unwrap();
    let h = ctx.open(original, Rights::READ | Rights::WRITE).unwrap();
    let mut calls = &ctx as &dyn Calls;
    let generation = draft::Call(&mut calls, h).generation().unwrap();
    let edit = draft::PendingEdit {
        expected_generation: generation,
        at: 0,
        len: 1,
        text: "A".into(),
    };
    assert_eq!(
        draft::Call(&mut calls, h).replace_pending(edit),
        Err(Error::Denied)
    );
    assert_eq!(draft::Call(&mut calls, h).generation().unwrap(), generation);
    ops::close(&ctx, h).unwrap();
    scene.go(":mount hex<CR>1001G");
    let rd = scene.tui.over().unwrap();
    let h = ctx.open(rd, Rights::READ | Rights::WRITE).unwrap();
    let generation = draft::Call(&mut calls, h).generation().unwrap();
    for (at, len, text) in [(1000 * 68 + 67, 1, "!"), (1000 * 68 + 10, 0, "A")]
    {
        assert_eq!(
            draft::Call(&mut calls, h).replace_pending(draft::PendingEdit {
                expected_generation: generation,
                at,
                len,
                text: text.into(),
            }),
            Err(Error::Invalid)
        );
    }
    assert_eq!(draft::Call(&mut calls, h).generation().unwrap(), generation);
    draft::Call(&mut calls, h)
        .replace_pending(draft::PendingEdit {
            expected_generation: generation,
            at: 1000 * 68 + 10,
            len: 1,
            text: "A".into(),
        })
        .unwrap();
    draft::Call(&mut calls, h).sync().unwrap();
    assert_eq!(scene.source_byte(16_000), 160);
    history::Call(&mut calls, h).undo().unwrap();
    assert_eq!(scene.source_byte(16_000), 0);
    history::Call(&mut calls, h).redo().unwrap();
    assert_eq!(scene.source_byte(16_000), 160);
    ops::close(&ctx, h).unwrap();
}

#[test]
fn history_poll_does_not_install_a_canonical_flush_before_result_consumption() {
    use reovim_kernel_interface::{Op, Reply};
    use reovim_text_api::{history, text};
    let mut scene = Scene::new("hex-owned-history-canonical");
    scene.go(":mount hex<Enter>");
    let ctx = scene.host.own();
    let h = ctx
        .open(scene.tui.over().unwrap(), Rights::READ | Rights::WRITE)
        .unwrap();
    let _frame = scene.host.wire().frame_scope();
    let mut calls = &ctx as &dyn Calls;
    let original = ops::whole(&ctx, h).unwrap();
    text::Call(&mut calls, h)
        .replace(text::Edit { at: 10, len: 1, text: "A".into() })
        .unwrap();
    let before = draft::Call(&mut calls, h).generation().unwrap();
    let bytes = ops::whole(&ctx, h).unwrap();
    let reply = ctx.submit(Op::Call {
        h,
        api: history::hash(),
        method: 2,
        input: Vec::new(),
    });
    let Reply::Pending(token) = reply else { panic!("history: {reply:?}") };
    for _ in 0..512 {
        scene.host.poll_owned();
        scene.host.serve();
    }
    assert_eq!(draft::Call(&mut calls, h).generation().unwrap(), before);
    assert_eq!(ops::whole(&ctx, h).unwrap(), bytes);
    assert_eq!(
        ctx.submit(Op::Ask { token }),
        Reply::ok(reovim_kernel_interface::Out::Bytes(reovim_sdk::encode(&())))
    );
    assert_eq!(ops::whole(&ctx, h).unwrap(), original);
}

struct Oldest {
    module: Rc<dyn Module>,
    driver: Rc<dyn Driver>,
    undo_calls: std::cell::Cell<usize>,
}

impl Module for Oldest {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.module.start(ctx, home)
    }
}

impl Driver for Oldest {
    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        self.driver.open(ctx, rd, rights)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.driver.read(ctx, h, at, len)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == reovim_text_api::history::hash() && method == 2 {
            self.undo_calls.set(self.undo_calls.get() + 1);
            return Reply::err(Error::Invalid);
        }
        self.driver.call(ctx, h, api, method, input)
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        self.driver.close(ctx, h)
    }
}

#[test]
fn oldest_reports_its_error_after_adopting_the_canonical_model() {
    let hex = reovim_module_hex::boot("");
    let oldest = Rc::new(Oldest {
        module: hex.module,
        driver: hex.drivers[0].clone(),
        undo_calls: std::cell::Cell::new(0),
    });
    let boot = Booted { module: oldest.clone(), drivers: vec![oldest.clone()] };
    let mut scene = Scene::with_hex("hex-owned-oldest-canonical", boot);
    scene.go(":mount hex<Enter>");
    let _frame = scene.host.wire().frame_scope();
    reovim_rig::typed(&mut scene.tui, "10lrAu");
    assert!(scene.editor.waiting());
    for _ in 0..512 {
        scene.host.poll_owned();
        scene.host.serve();
        scene.tui.tick().unwrap();
        scene.tui.frame(80, 24).unwrap();
        if !scene.editor.waiting() {
            break;
        }
    }
    assert!(!scene.editor.waiting());
    assert!(scene.editor.message().contains("oldest"));
    assert_eq!(oldest.undo_calls.get(), 1, "the method is never retried");
    assert!(scene.editor.text().starts_with("00000000: a0ff 412e"));
    let ctx = scene.host.own();
    assert_eq!(
        ops::bytes(&ctx, scene.tui.over().unwrap()).unwrap(),
        scene.editor.text().as_bytes()
    );
}

#[test]
fn held_far_window_flush_keeps_global_edits_through_focus_and_save() {
    use reovim_client_api::windows::windows;
    use reovim_rig::typed;
    use reovim_text_api::bytes;
    use std::os::unix::fs::FileExt;

    let mut scene = Scene::large("held-far-window-union");
    let source = scene.view();
    let mut oracle = scene.rig.client();
    let source_h = oracle.open(source, Rights::READ).unwrap();
    scene.go(":mount hex<CR>1001G");
    let host = scene.host.clone();
    let ctx = host.own();
    let manager = scene.rd("/self/dev/windows");
    let h = ctx.open(manager, Rights::READ | Rights::WRITE).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let mut windows = windows::Call(&mut calls, h);
    let first = windows.current().unwrap().window;
    let second = split(&mut windows);
    scene.go("3125001G");
    scene.rig.hold_flush(true);
    typed(&mut scene.tui, "10lrA");
    let mut executed = false;
    for _ in 0..64 {
        assert!(host.poll_owned().is_none());
        let shape = bytes::Call(oracle.tree(), source_h).snapshot().unwrap();
        let found = bytes::Call(oracle.tree(), source_h)
            .read(bytes::Read {
                expected: shape.revision,
                at: 50_000_000,
                len: 1,
            })
            .unwrap();
        if found == [160] {
            executed = true;
            break;
        }
    }
    assert!(executed, "the real provider executed the held write");
    assert_eq!(windows.current().unwrap().window, second);
    assert!(
        scene
            .tui
            .frame(160, 24)
            .unwrap()
            .lines
            .iter()
            .any(|line| { line.contains("02faf080: a000") })
    );
    windows
        .focus(windows::Focus { window: first, direction: String::new() })
        .unwrap();
    scene.rig.hold_flush(false);
    for _ in 0..128 {
        host.poll_owned();
        host.serve();
    }
    typed(&mut scene.tui, "10lrB:w<CR>");
    let mut quiet = false;
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        assert!(host.poll_owned().is_none());
        host.serve();
        let step = scene.tui.tick().unwrap();
        scene.tui.frame(160, 24).unwrap();
        let state = reovim_rig::save_state(&host).unwrap();
        if state.phase == "done" && step == Step::Same {
            assert_eq!(state.error, "");
            quiet = true;
            break;
        }
    }
    assert!(
        quiet,
        "confirmed save reaches a quiet painted frame: {:?}",
        reovim_rig::save_state(&host)
    );
    let over = scene.tui.over().unwrap();
    let dh = ctx.open(over, Rights::READ).unwrap();
    let state = draft::Call(&mut (&ctx as &dyn Calls), dh).status().unwrap();
    assert!(!state.pending && !state.uncertain && !state.held);
    assert_eq!(state.error, "");
    ops::close(&ctx, dh).unwrap();

    let file = std::fs::File::open(scene.rig.dir().join("f")).unwrap();
    let mut value = [0];
    file.read_exact_at(&mut value, 16_000).unwrap();
    assert_eq!(value, [176]);
    file.read_exact_at(&mut value, 50_000_000).unwrap();
    assert_eq!(value, [160]);
    assert_eq!(windows.current().unwrap().window, first);
    idle_far_windows(&mut scene, &ctx, h, first, second);
    ops::close(&ctx, h).unwrap();
    oracle.close(source_h).unwrap();
}

fn idle_far_windows(
    scene: &mut Scene,
    ctx: &dyn Calls,
    h: reovim_kernel_interface::Handle,
    first: Rd,
    second: Rd,
) {
    let mut windows = windows::Call(&mut &*ctx, h);
    assert_eq!(windows.current().unwrap().window, first);
    for _ in 0..8 {
        assert_eq!(scene.tui.tick().unwrap(), Step::Same);
        scene.tui.frame(160, 24).unwrap();
    }
    assert_eq!(reovim_rig::typed(&mut scene.tui, "j"), Step::Changed);
    let first_paint = scene.tui.frame(160, 24).unwrap();
    assert!(
        first_paint.lines.iter().any(|line| line.contains("00003e80: b000"))
    );
    windows
        .focus(windows::Focus { window: second, direction: String::new() })
        .unwrap();
    assert_eq!(scene.tui.tick().unwrap(), Step::Changed);
    assert_eq!(reovim_rig::typed(&mut scene.tui, "j"), Step::Changed);
    let second_paint = scene.tui.frame(160, 24).unwrap();
    assert!(
        second_paint.lines.iter().any(|line| line.contains("02faf080: a000"))
    );
}

#[test]
fn horizontal_commands_on_a_distant_page_use_global_source_bytes() {
    let mut scene = Scene::large("sideways-paged");
    scene.go(":mount hex<CR>:set siso=0<CR>1500G0");
    scene.tui.frame(20, 6).unwrap();
    scene.go("5zl");
    let frame = scene.tui.frame(20, 6).unwrap();
    assert_eq!(scene.editor.position(), (1499, 6));
    let line = &frame.lines[usize::from(frame.cursor.0)];
    assert!(line.starts_with('‹') && line.ends_with('›'), "{frame:?}");
}

#[test]
fn screen_rows_and_alignment_on_a_distant_page_use_global_positions() {
    let mut scene = Scene::large("paged-screen-rows");
    scene.go(":mount hex<CR>:set wrap showbreak= nobri noscrollbar<CR>1500G0");
    scene.tui.frame(20, 8).unwrap();
    scene.go("gj");
    assert_eq!(scene.editor.position(), (1499, 20));
    scene.go("gk");
    assert_eq!(scene.editor.position(), (1499, 0));
    scene.go("zt");
    let aligned = scene.tui.frame(20, 8).unwrap();
    assert_eq!(aligned.cursor, (0, 0));
    assert!(aligned.lines[0].starts_with("00005db0:"));
    scene.go("<C-e>");
    assert_eq!(scene.editor.position(), (1499, 20));
    let scrolled = scene.tui.frame(20, 8).unwrap();
    assert_eq!(scrolled.cursor, (0, 0), "{scrolled:?}");
    assert_eq!(scrolled.lines[0], aligned.lines[1]);
    scene.go("<C-y>");
    let back = scene.tui.frame(20, 8).unwrap();
    assert_eq!(back.lines[0], aligned.lines[0], "{back:?}");
    assert_eq!(back.cursor, (1, 0));
    scene.go("gkzz");
    assert_eq!(scene.tui.frame(20, 8).unwrap().cursor, (3, 0));
    scene.go("zb");
    assert_eq!(scene.tui.frame(20, 8).unwrap().cursor, (6, 0));
    scene.go(":set nowrap<CR>500gj");
    assert_eq!(scene.editor.position(), (1999, 0));
    scene.go("500gk");
    assert_eq!(scene.editor.position(), (1499, 0));
    scene.go(":set wrap<CR>");
    for keys in ["1zt", "4000gk", "4000<C-y>"] {
        scene.tui.frame(20, 8).unwrap();
        scene.go(keys);
        assert_eq!(scene.editor.position(), (1499, 0), "{keys}");
        assert_eq!(
            scene.editor.message(),
            "Screen-row target is outside the resident page",
            "{keys}"
        );
    }
}

#[test]
fn a_float_over_a_distant_page_observes_a_pending_near_edit() {
    let mut scene = Scene::large("float-far-page");
    scene.go(":mount hex<CR>1001G");
    let host = scene.host.clone();
    let ctx = host.own();
    let h = ctx
        .open(scene.rd("/self/dev/windows"), Rights::READ | Rights::WRITE)
        .unwrap();
    let mut calls: &dyn Calls = &ctx;
    let mut manager = windows::Call(&mut calls, h);
    let near = manager.current().unwrap().window;
    let far = split(&mut manager);
    scene.go("3125001G");
    manager
        .floating(windows::Float {
            window: far,
            anchor: near,
            at: 0,
            corner: 0,
            row: 4,
            col: 3,
            width: 50,
            height: 7,
            z: 50,
            focusable: true,
            mouse: true,
        })
        .unwrap();
    manager
        .focus(windows::Focus { window: near, direction: String::new() })
        .unwrap();
    scene.tui.tick().unwrap();
    let frame = scene.tui.frame(160, 24).unwrap();
    assert!(frame.lines.iter().any(|row| row.contains("02faf080:")));
    let h_draft = ctx
        .open(scene.tui.over().unwrap(), Rights::READ | Rights::WRITE)
        .unwrap();
    let mut draft = draft::Call(&mut calls, h_draft);
    let generation = draft.generation().unwrap();
    draft
        .replace_pending(draft::PendingEdit {
            expected_generation: generation,
            at: 68_010,
            len: 1,
            text: "D".into(),
        })
        .unwrap();
    // This provider explicitly refuses a different page during a local edit.
    let kept = scene.tui.frame(160, 24).unwrap();
    assert!(kept.status.ends_with(": Busy"), "{}", kept.status);
    assert!(kept.lines.iter().any(|row| row.contains("02faf080:")));
    ops::close(&ctx, h_draft).unwrap();
    ops::close(&ctx, h).unwrap();
}

#[test]
fn leaving_a_paged_view_accepts_force_keys_and_aliases() {
    let mut scene = Scene::large("leave-paged");
    scene.go(":mount hex<CR><C-w>v:hid<CR>");
    assert_eq!(scene.go("ZQ"), Step::Quit(0));
}

fn edited_mount(scene: &mut Scene, prefix: &str) {
    scene.go(&format!("{prefix}:mount hex<CR>10lrA"));
    assert!(scene.editor.text().starts_with("00000000: a0"));
    assert_eq!(scene.source_byte(0), 0xa0);
}

#[test]
fn leaving_a_changed_view_follows_a_hidden_edit() {
    for key in [":q!<CR>", "ZQ"] {
        let mut scene = Scene::large("leave-hex-hidden");
        scene.rig.file("other", b"other\n");
        edited_mount(&mut scene, ":e other<CR>x:e f<CR>");
        scene.go(key);
        assert_eq!(scene.editor.text(), "ther\n");
        assert_eq!(scene.source_byte(0), 0);
        assert_eq!(scene.go(key), Step::Quit(0));
        assert_eq!(scene.rig.disk("other"), b"other\n");
    }
}

#[test]
fn leaving_a_changed_view_with_bdelete_restores_the_file() {
    for key in [":bd!<CR>", ":bdelete!<CR>"] {
        let mut scene = Scene::large("leave-hex-delete");
        edited_mount(&mut scene, "");
        scene.go(key);
        assert_eq!(scene.source_byte(0), 0);
        scene.go(":e f<CR>:mount hex<CR>");
        assert!(scene.editor.text().starts_with("00000000: 00"));
        assert_eq!(scene.go(":wqa<CR>"), Step::Quit(0));
        let mut data = [1];
        let mut file = std::fs::File::open(scene.rig.dir().join("f")).unwrap();
        std::io::Read::read_exact(&mut file, &mut data).unwrap();
        assert_eq!(data, [0]);
    }
}

#[test]
fn leaving_a_changed_view_in_a_split_restores_the_file() {
    for key in [":close!<CR>", "ZQ"] {
        let mut scene = Scene::new("leave-hex-split");
        edited_mount(&mut scene, ":e other<CR>:vs f<CR>");
        scene.go(key);
        assert_eq!(scene.editor.text(), "other\n");
        assert_eq!(scene.source_byte(0), 0);
    }
}

#[test]
fn leaving_a_changed_view_with_quit_all_restores_the_file() {
    let mut scene = Scene::large("leave-hex-all");
    edited_mount(&mut scene, "");
    assert_eq!(scene.go(":qa!<CR>"), Step::Quit(0));
    assert_eq!(scene.source_byte(0), 0);
}

#[test]
fn leaving_one_of_two_windows_on_a_changed_view_keeps_the_edit() {
    let mut scene = Scene::new("leave-hex-shared");
    scene.go(":mount hex<CR>10lrA<C-w>v");
    scene.go(":q!<CR>");
    assert!(scene.editor.text().starts_with("00000000: a0"));
    assert_eq!(scene.go(":q!<CR>"), Step::Quit(0));
    assert_eq!(scene.rig.disk("f"), [0, 255, 65, 46]);
}

fn peer_edit(scene: &Scene) -> (Rc<Host>, Tui) {
    let host = scene.rig.utilities();
    let mut tui = opened(
        &host,
        one(Editor::new()),
        scene.rig.clipping(),
        "",
        Some("f"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    completed(&host, &mut tui, ":mount hex<CR>11lrB");
    (host, tui)
}

#[test]
fn leaving_a_changed_view_keeps_a_later_peer_edit() {
    let mut scene = Scene::new("leave-hex-peer-after");
    edited_mount(&mut scene, "");
    let (host, mut tui) = peer_edit(&scene);
    assert_eq!(scene.source_byte(0), 0xab);
    assert_eq!(scene.go(":q!<CR>"), Step::Quit(0));
    assert_eq!(scene.source_byte(0), 0xab);
    completed(&host, &mut tui, ":w<CR>");
    assert_eq!(scene.rig.disk("f"), [0xab, 255, 65, 46]);
}

#[test]
fn leaving_a_changed_view_keeps_an_earlier_peer_edit() {
    let mut scene = Scene::new("leave-hex-peer-before");
    let (host, mut tui) = peer_edit(&scene);
    assert_eq!(scene.source_byte(0), 0x0b);
    scene.go(":mount hex<CR>10lrA");
    assert_eq!(scene.source_byte(0), 0xab);
    assert_eq!(scene.go(":q!<CR>"), Step::Quit(0));
    assert_eq!(scene.source_byte(0), 0x0b);
    completed(&host, &mut tui, ":w<CR>");
    assert_eq!(scene.rig.disk("f"), [0x0b, 255, 65, 46]);
}

fn select_first_tab(scene: &mut Scene) {
    use reovim_client_api::windows::tabs;
    let ctx = scene.host.own();
    let mut calls = &ctx as &dyn Calls;
    let manager = scene.rd("/self/dev/tabs");
    let first = ops::children(&ctx, manager).unwrap()[0];
    let h = ctx.open(manager, Rights::WRITE).unwrap();
    tabs::Call(&mut calls, h).select(first).unwrap();
    ops::close(&ctx, h).unwrap();
    scene.tui.tick().unwrap();
    assert_eq!(scene.editor.text(), "other\n");
}

fn mounted_exit(mut scene: Scene, setup: &str, keys: &str, keep: bool) {
    if !scene.rig.dir().join("other").exists() {
        scene.rig.file("other", b"other\n");
    }
    let before = scene.source_byte(0);
    let after = 0xa0 | (before & 15);
    scene.go(&format!("{setup}:mount hex<CR>10lrA"));
    assert_eq!(scene.source_byte(0), after);
    let original = scene.rd("/self/dev/buffers/0");
    let host = scene.host.clone();
    let ctx = host.own();
    let pointer = ops::lookup(&ctx, original, "over").unwrap();
    let source = decode(&ops::bytes(&ctx, pointer).unwrap()).unwrap();
    let held = ctx.open(source, Rights::READ).unwrap();
    let view = scene.tui.over().unwrap();
    if setup.contains("tabnew") && keys.starts_with(":bd!") {
        select_first_tab(&mut scene);
    }
    scene.go(keys);
    let frame = scene.tui.frame(100, 24).unwrap();
    let mut calls = &ctx as &dyn Calls;
    let expected = if keep { after } else { before };
    assert_eq!(
        Scene::read_source(&mut calls, held, 0),
        expected,
        "{keys}: {}",
        frame.status
    );
    let listed = reovim_client_region::bufferlist::listed;
    let modified = reovim_client_region::bufferlist::modified;
    if keep {
        assert_eq!(scene.tui.over(), Some(original));
        assert!(listed(&ctx, original).unwrap());
        assert!(modified(&ctx, original).unwrap());
        assert!(frame.status.contains("[+]"), "{}", frame.status);
    } else if keys.contains("bd!") {
        assert!(ops::info(&ctx, original).is_err(), "{keys}: {}", frame.status);
    } else {
        assert!(!modified(&ctx, original).unwrap());
    }
    assert!(ops::info(&ctx, view).is_err(), "{keys}");
    assert_eq!(
        scene.go(":wqa<CR>"),
        Step::Quit(0),
        "{keys}: {}",
        scene.editor.message()
    );
    let mut file = std::fs::File::open(scene.rig.dir().join("f")).unwrap();
    let mut data = [1];
    std::io::Read::read_exact(&mut file, &mut data).unwrap();
    assert_eq!(data, [expected], "{keys}");
    assert_eq!(scene.rig.disk("other"), b"other\n");
}

macro_rules! mounted_exits {
    ($name:ident, $make:ident) => {
        mod $name {
            use super::{Scene, Step, mounted_exit};

            #[test]
            fn forced_tab_close() {
                let scene = Scene::$make(concat!(stringify!($name), "-tab"));
                mounted_exit(
                    scene,
                    ":e other<CR>:tabnew f<CR>",
                    ":tabclose!<CR>",
                    false,
                );
            }

            #[test]
            fn forced_edit() {
                let scene = Scene::$make(concat!(stringify!($name), "-edit"));
                mounted_exit(scene, "", ":e! other<CR>", false);
            }

            #[test]
            fn delete_source_from_split() {
                let scene = Scene::$make(concat!(stringify!($name), "-bd"));
                mounted_exit(
                    scene,
                    ":e other<CR>:vs f<CR>",
                    "<C-w>w:bd! f<CR>",
                    false,
                );
            }

            #[test]
            fn delete_source_in_another_tab() {
                let scene = Scene::$make(concat!(stringify!($name), "-remote"));
                mounted_exit(
                    scene,
                    ":e other<CR>:tabnew f<CR>",
                    ":bd! f<CR>",
                    false,
                );
            }

            #[test]
            fn delete_original_number() {
                let scene = Scene::$make(concat!(stringify!($name), "-num"));
                mounted_exit(scene, "", ":bd! 0<CR>", false);
            }

            #[test]
            fn unmount_then_forced_quit_discards() {
                let mut scene =
                    Scene::$make(concat!(stringify!($name), "-quit"));
                let before = scene.source_byte(0);
                scene.go(":mount hex<CR>10lrA:umount<CR>");
                assert_ne!(scene.source_byte(0), before);
                assert!(
                    scene.tui.frame(80, 24).unwrap().status.contains("[+]")
                );
                assert_eq!(scene.go(":q!<CR>"), Step::Quit(0));
                assert_eq!(scene.source_byte(0), before);
            }

            #[test]
            fn unmount_keeps_a_visible_edit() {
                let scene = Scene::$make(concat!(stringify!($name), "-keep"));
                mounted_exit(scene, "", ":umount<CR>", true);
            }
        }
    };
}

mounted_exits!(mounted_hex, text);
mounted_exits!(mounted_paged, large);

fn retain_mounted_edit(mut scene: Scene, keys: &str) {
    scene.rig.file("other", b"other\n");
    scene.go(":e other<CR>:vs f<CR>");
    let source = scene.tui.over().unwrap();
    scene.go(":mount hex<CR>10lrA");
    let view = scene.tui.over().unwrap();
    assert!(scene.tui.frame(100, 24).unwrap().status.contains("[+]"));
    scene.go(keys);
    let ctx = scene.host.own();
    assert_eq!(scene.editor.text(), "other\n");
    assert!(ops::info(&ctx, view).is_err());
    assert!(reovim_client_region::bufferlist::listed(&ctx, source).unwrap());
    assert!(reovim_client_region::bufferlist::modified(&ctx, source).unwrap());
    assert_ne!(scene.go(":q<CR>"), Step::Quit(0));
    assert!(
        scene.editor.message().starts_with("E162:"),
        "{}",
        scene.editor.message()
    );
    assert_eq!(scene.tui.over(), Some(source));
    assert!(scene.tui.frame(100, 24).unwrap().status.contains("[+]"));
}

macro_rules! retain_on_close {
    ($name:ident, $keys:literal) => {
        mod $name {
            #[test]
            fn hex() {
                let scene =
                    super::Scene::text(concat!(stringify!($name), "-hx"));
                super::retain_mounted_edit(scene, $keys);
            }
            #[test]
            fn paged() {
                let scene =
                    super::Scene::large(concat!(stringify!($name), "-pg"));
                super::retain_mounted_edit(scene, $keys);
            }
        }
    };
}

retain_on_close!(retain_quit, ":q<CR>");
retain_on_close!(retain_close, ":close<CR>");
retain_on_close!(retain_hide, ":hide<CR>");
retain_on_close!(retain_hide_bang, ":hide!<CR>");
retain_on_close!(retain_only, "<C-w>w:only<CR>");
retain_on_close!(retain_key, "<C-w>c");

#[test]
fn forced_exit_queues_paged_quit_behind_a_write() {
    for keys in ["ZQ", "ZZ"] {
        let mut scene = Scene::large("paged-write-quit");
        edited_mount(&mut scene, "");
        reovim_rig::typed(&mut scene.tui, ":w<CR>");
        assert_eq!(
            reovim_rig::save_state(&scene.host).unwrap().phase,
            "running"
        );
        assert_eq!(scene.go(keys), Step::Quit(0), "{}", scene.editor.message());
        let disk = scene.rig.disk("f");
        assert_eq!(disk[0], 0xa0);
        assert_eq!(disk.get(99_999_999), Some(&0));
        assert!(disk[1..].iter().all(|&byte| byte == 0));
    }
}

#[test]
fn forced_exit_bindings_wait_for_the_paged_write() {
    for (command, code) in [("q!", 0), ("qa!", 0), ("cq", 1)] {
        let mut scene = Scene::large("paged-bound-quit");
        let bind = format!(":bind <lt>Leader>k {command}<CR>");
        edited_mount(&mut scene, &bind);
        let step = reovim_rig::typed(&mut scene.tui, ":w<CR><Space>k");
        assert!(!matches!(step, Step::Quit(_)), "{command}");
        assert_eq!(
            reovim_rig::save_state(&scene.host).unwrap().phase,
            "running"
        );
        assert_eq!(
            reovim_rig::finish_write(&scene.host, &mut scene.tui),
            Step::Quit(code),
            "{command}"
        );
        let disk = scene.rig.disk("f");
        assert_eq!(disk[0], 0xa0);
        assert_eq!(disk.get(99_999_999), Some(&0));
        assert!(disk[1..].iter().all(|&byte| byte == 0));
    }
}

#[test]
fn hex_address_edit_explains_the_refusal() {
    let mut scene = Scene::text("hex-address");
    scene.go(":mount hex<CR>rA");
    assert_eq!(
        scene.editor.message(),
        "Edit refused: cannot change this part of the view"
    );
    assert_eq!(scene.source_byte(0), b'y');
}

#[test]
fn mounted_delete_checks_both_windows_before_release() {
    let mut scene = Scene::text("hex-delete-pending");
    scene.go(":mount hex<CR>");
    let manager = scene.rd("/self/dev/windows");
    let host = scene.host.clone();
    let ctx = host.own();
    let h = ctx.open(manager, Rights::READ).unwrap();
    let mut caller: &dyn Calls = &ctx;
    let mut windows = windows::Call(&mut caller, h);
    let first = windows.current().unwrap().window;
    let view = scene.tui.over().unwrap();
    scene.go("<C-w>v");
    let second = windows.current().unwrap().window;
    assert_ne!(first, second);
    let scope = host.wire().frame_scope();
    scene.rig.hold_flush(true);
    reovim_rig::typed(&mut scene.tui, "10lrA:bd!<CR>");
    assert_eq!(
        scene.editor.message(),
        "Cannot discard while a flush or save is pending"
    );
    assert_eq!(windows.current().unwrap().window, second);
    assert_eq!(windows.inspect(first).unwrap().over, view);
    assert_eq!(windows.inspect(second).unwrap().over, view);
    ops::close(&ctx, h).unwrap();
    drop(scope);
    scene.rig.hold_flush(false);
}

#[test]
fn clean_mount_follows_a_hidden_change_without_restoring() {
    for setup in ["", "10lrAu", "10lrA:w<CR>"] {
        let mut scene = Scene::text("clean-mount-follow");
        scene.go(":e other<CR>x:e f<CR>:mount hex<CR>");
        scene.go(setup);
        no_restore(&scene);
        assert_ne!(scene.go(":q!<CR>"), Step::Quit(0));
        assert_eq!(scene.editor.text(), "ther\n");
        assert!(scene.editor.message().contains("E162:"));
    }
}

#[test]
fn clean_mount_deletes_without_restoring() {
    let mut scene = Scene::text("clean-mount-delete");
    scene.go(":mount hex<CR>");
    no_restore(&scene);
    scene.go(":bd!<CR>");
    assert_eq!(scene.editor.text(), "you\n");
}

#[test]
fn clean_mount_closes_a_split_without_restoring() {
    let mut scene = Scene::text("clean-mount-split");
    scene.go(":e other<CR>:vs f<CR>:mount hex<CR>");
    no_restore(&scene);
    assert_ne!(scene.go(":q!<CR>"), Step::Quit(0));
    assert_eq!(scene.editor.text(), "other\n");
    assert_eq!(scene.go(":q<CR>"), Step::Quit(0));
}

fn no_restore(scene: &Scene) {
    use reovim_kernel_interface::Op;
    scene.rig.observe(|op| {
        assert!(
            !matches!(op, Op::Call { api, method: 2, .. }
            if *api == reovim_text_api::recovery::hash()),
            "clean view attempted to restore the source"
        );
    });
}

fn stale_view(scene: &mut Scene, warning: &str) -> (Rc<Host>, Tui) {
    scene.go(":mount hex<CR>");
    let peer = peer_edit(scene);
    assert_eq!(scene.source_byte(0), 0x0b);
    for keys in ["10lrA", ":w<CR>", ":w!<CR>"] {
        scene.go(keys);
        assert_eq!(scene.editor.message(), warning, "{keys}");
        assert_eq!(scene.source_byte(0), 0x0b);
    }
    peer
}

#[test]
fn stale_hex_offers_only_reload() {
    let mut scene = Scene::new("stale-hex");
    let _peer = stale_view(
        &mut scene,
        "W12: changed in another Client. :e! takes theirs",
    );
    scene.go(":e!<CR>");
    assert!(scene.editor.text().starts_with("00000000: 0b"));
}

#[test]
fn stale_paged_view_offers_only_quit() {
    let mut scene = Scene::large("stale-paged");
    let _peer = stale_view(
        &mut scene,
        "W12: changed in another Client. :q! quits without saving",
    );
    assert_eq!(scene.go(":q!<CR>"), Step::Quit(0));
    assert_eq!(scene.source_byte(0), 0x0b);
}

#[test]
fn rescue_stale_view_never_creates_a_file() {
    refuse_copy(Scene::new("rescue-hex"), ":e! takes theirs");
}

#[test]
fn rescue_stale_paged_view_never_creates_a_file() {
    refuse_copy(Scene::large("rescue-paged"), ":q! quits without saving");
}

fn refuse_copy(mut scene: Scene, advice: &str) {
    scene.rig.file("other", b"other\n");
    let warning = format!("W12: changed in another Client. {advice}");
    let _peer = stale_view(&mut scene, &warning);
    for write in [":w copy<CR>", ":w! copy<CR>", ":w! other<CR>"] {
        scene.go(write);
        assert!(!scene.rig.dir().join("copy").exists());
        assert_eq!(scene.rig.disk("other"), b"other\n");
        assert_eq!(scene.source_byte(0), 0x0b);
    }
}
