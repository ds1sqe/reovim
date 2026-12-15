//! Walk the server and the editor's own containers after the first frame.

use super::{Editor, Local, ROOT, Tui, clip, dev, git_service, plugins, table};
use crate::{client, server};
use reovim_kernel_interface::Flags;
use reovim_sdk::{cell, ops};

#[test]
fn every_container_in_the_started_editor_lists_its_children() {
    let rig = reovim_rig::Rig::new("started-tree");
    rig.file("note.md", b"# heading\n");
    let (kernel, _modules) =
        server::boot(rig.dir().to_str().unwrap(), &[], None)
            .unwrap_or_else(|error| panic!("{error}"));
    let host = client::over(Local::client(&kernel, None).unwrap())
        .unwrap_or_else(|error| panic!("{error}"));
    let _git = git_service(&host).unwrap();
    let producer = reovim_plugin_fipe::analysis::producer();
    let diagnostics =
        reovim_plugin_diagnostics::Diagnostics::new(vec![producer]);
    for (name, service) in [
        ("mesh", reovim_module_mesh::boot("")),
        ("diagnostics", diagnostics.booted()),
        ("fipe", reovim_plugin_fipe::boot()),
        ("directories", reovim_plugin_explorer::provider()),
    ] {
        host.load(name, service.module, service.drivers).unwrap();
    }
    let ctx = &host.own();
    let editor = Editor::new();
    let service = cell::resolve(ctx, ROOT, "/self/directories/list").unwrap();
    editor.directory_provider(service, None);
    let dev =
        dev::boot(&host, table(editor), clip(), "", Some("note.md"), None, "")
            .unwrap();
    plugins(&host).unwrap();
    let mut tui = Tui::open(host.clone(), dev).unwrap();
    tui.frame(80, 24).unwrap();

    let mut pending = vec![ROOT];
    let mut visited = std::collections::BTreeSet::new();
    let mut refused = Vec::new();
    while let Some(rd) = pending.pop() {
        if !visited.insert(rd) {
            continue;
        }
        let info = ops::info(ctx, rd).unwrap();
        if !info.flags.contains(Flags::CONTAINER) {
            continue;
        }
        match ops::children(ctx, rd) {
            Ok(children) => pending.extend(children),
            Err(error) => refused.push((ops::where_is(ctx, rd), error)),
        }
    }
    assert!(refused.is_empty(), "{refused:?}");
    for path in ["/module/fs/root/note.md", "/self/dev/buffers"] {
        assert!(visited.contains(&cell::resolve(ctx, ROOT, path).unwrap()));
    }
}
