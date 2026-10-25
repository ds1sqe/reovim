//! Read-only Container mounting keeps the root lease across child navigation.
mod common;

use common::{completed, one};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened};
use reovim_sdk::{cell, ops, walk::ROOT};

#[test]
fn readonly_mount_children_refusals_umount_and_replacement_own_one_lease() {
    let rig = Rig::new("vim-elf");
    rig.load("elf", reovim_module_elf::boot("")).unwrap();
    rig.file(
        "object",
        include_bytes!("../../../../modules/elf/tests/fixtures/x86_64.o"),
    );
    rig.file("other", b"ordinary\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let mut tui = opened(
        &host,
        one(editor.clone()),
        rig.clipping(),
        "",
        Some("object"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    let original = tui.over().unwrap();
    completed(&host, &mut tui, ":mount elf<CR>");
    assert!(editor.text().starts_with("ELF64 little-endian"));
    assert!(tui.frame(80, 24).unwrap().status.contains("[readonly]"));
    assert!(editor.text().contains(".text"));
    let own = host.own();
    let ctx = &own as &dyn Calls;
    let root = cell::resolve(ctx, ROOT, "/module/elf/1").unwrap();
    for child in ["sections", "symbols", "header", "sections"] {
        completed(&host, &mut tui, &format!(":e rd:{}/{child}<CR>", root.0));
        assert!(ops::info(ctx, root).is_ok(), "child swap retains root");
        assert_ne!(editor.text(), "");
        let before = editor.text();
        completed(&host, &mut tui, "x");
        assert_eq!(
            editor.message(),
            "E21: Cannot make changes, 'modifiable' is off"
        );
        assert_eq!(editor.text(), before);
        completed(&host, &mut tui, ":w<CR>");
        assert!(editor.message().starts_with("E21:"));
    }
    completed(&host, &mut tui, ":umount<CR>");
    assert_eq!(tui.over(), Some(original));
    assert!(ops::info(ctx, root).is_err());
    assert_eq!(
        rig.disk("object"),
        include_bytes!("../../../../modules/elf/tests/fixtures/x86_64.o")
    );
    completed(&host, &mut tui, ":mount elf<CR>");
    let root = cell::resolve(ctx, ROOT, "/module/elf/2").unwrap();
    let child = ops::lookup(ctx, root, "symbols").unwrap();
    let reader = ctx.open(child, Rights::READ).unwrap();
    completed(&host, &mut tui, &format!(":e rd:{}<CR>", child.0));
    completed(&host, &mut tui, ":e other<CR>");
    assert_eq!(editor.text(), "ordinary\n");
    assert!(ops::info(ctx, root).is_err());
    assert_eq!(ops::whole(ctx, reader), Err(Error::Gone));
    ops::close(ctx, reader).unwrap();
}
