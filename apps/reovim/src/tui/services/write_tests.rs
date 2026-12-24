//! The socket Client needs short waits only until the result arrives.

use reovim_rig::{Rig, finish_write, opened, save_state, typed};

#[test]
fn a_remote_editor_polls_until_the_write_ends() {
    let rig = Rig::new("remote-write-poll");
    rig.file("note", b"old\n");
    let host = rig.utilities();
    let editor = super::editor(None, None, None);
    editor.hold_init(false);
    let mut tui = opened(
        &host,
        super::super::table(editor.clone()),
        rig.clipping(),
        "",
        Some("note"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    typed(&mut tui, "A text<Esc>:w<CR>");
    assert_eq!(save_state(&host).unwrap().phase, "running");
    assert!(editor.waiting());
    finish_write(&host, &mut tui);
    assert_eq!(save_state(&host).unwrap().phase, "done");
    assert_eq!(rig.disk("note"), b"old text\n");
    assert!(!editor.waiting());
}

fn services(host: &reovim_client::Host) -> super::Services {
    let (git, git_module) =
        super::super::git_service(host).unwrap_or_else(|_| panic!("git"));
    let diagnostics = reovim_plugin_diagnostics::Diagnostics::new(Vec::new());
    let service = diagnostics.booted();
    let diagnostic_module =
        host.load("diagnostics", service.module, service.drivers).unwrap();
    let nobody = reovim_kernel_interface::ModuleId(0);
    super::Services {
        git,
        git_module,
        diagnostics,
        diagnostic_module,
        fipe: reovim_plugin_fipe::Fipe::new(),
        fipe_module: nobody,
        notebook: reovim_plugin_notebook::Notebook::new(),
        notebook_module: nobody,
    }
}

/// An edit on its way takes the link as each question of a save does.
#[test]
fn background_services_wait_for_the_link_and_say_nothing() {
    let mut app = super::super::history_tests::editor_rig("link-taken");
    let services = services(&app.host);
    services.background(&mut app.tui, &app.host);
    app.rig.hold_flush(true);
    let frame = app.host.wire().frame_scope();
    typed(&mut app.tui, "A after<Esc>");
    for _ in 0..8 {
        app.host.poll_owned();
    }
    drop(frame);
    assert!(app.host.wire().owned_waiting());
    services.background(&mut app.tui, &app.host);
    app.tui.tick().unwrap();
    let row = reovim_rig::frame(&mut app.tui).status;
    assert!(!row.contains("Busy"), "{row}");
}
