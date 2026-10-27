//! Generic mount commands through the same Client and TUI as normal editing.
mod common;

use std::rc::Rc;

use common::{completed, one};
use reovim_client::Host;
use reovim_client_api::draft;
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
        let rig = Rig::new(name);
        rig.load("hex", hex).unwrap();
        rig.file("f", &[0, 255, 65, 46]);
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
