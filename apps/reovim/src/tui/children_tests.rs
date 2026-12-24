//! Walk the server and the editor's own containers after the first frame.

use super::{
    Editor, Kernel, Local, ROOT, Rc, Sink, Tui, clip, dev, git_service,
    plugins, table,
};
use crate::{client, server};
use reovim_kernel_interface::Flags;
use reovim_sdk::{cell, ops};

#[test]
fn every_container_in_the_started_editor_lists_its_children() {
    lists("started-tree", |_, _| {});
}

/// What the app itself writes to the log at start, and reads from it for
/// `--log`, opens no session: nobody would answer for one.
#[test]
fn a_start_warning_and_a_log_file_leave_no_session() {
    lists("told-tree", |kernel, dir| {
        let module = dir.join("syntax.rvm");
        std::fs::write(&module, b"not a module").unwrap();
        let before = callers(kernel);
        crate::syntax::load_path(kernel, &module, None);
        assert_eq!(callers(kernel), before, "the warning's is still there");
        let path = dir.join("log");
        let mut sink = Sink::open(kernel, path.to_str().unwrap())
            .unwrap_or_else(|error| panic!("{error}"));
        sink.step().unwrap_or_else(|error| panic!("{error}"));
        let text = std::fs::read_to_string(&path).unwrap();
        let said = format!("syntax: module {}", module.display());
        assert_eq!(text.matches(&said).count(), 1, "{text}");
        sink
    });
}

/// How many callers the Kernel's core names.
fn callers(kernel: &Kernel) -> usize {
    let core = kernel.core().unwrap();
    let core = String::from_utf8_lossy(&core);
    core.lines().filter(|line| line.starts_with("caller ")).count()
}

/// `before` runs ahead of the editor; what it answers lives as long.
fn lists<T>(
    name: &str,
    before: impl FnOnce(&Rc<Kernel>, &std::path::Path) -> T,
) {
    let rig = reovim_rig::Rig::new(name);
    rig.file("note.md", b"# heading\n");
    let (kernel, _modules) =
        server::boot(rig.dir().to_str().unwrap(), &[], None)
            .unwrap_or_else(|error| panic!("{error}"));
    let _alive = before(&kernel, rig.dir());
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
    // Before the walk, which a session nobody answers for would stop.
    let sessions = cell::resolve(ctx, ROOT, "/session").unwrap();
    assert_eq!(ops::children(ctx, sessions).unwrap().len(), 1);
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
