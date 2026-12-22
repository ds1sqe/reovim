use reovim_client::dev::{Clip, Table};
use reovim_kernel_interface::{Calls, Driver, Error, Module, Rd, Reply};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened};
use std::rc::Rc;

struct Refusal;

impl Module for Refusal {
    fn start(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        Ok(())
    }
}

impl Driver for Refusal {
    fn lookup(&self, _: &dyn Calls, _: Rd, _: &str) -> Reply<Rd> {
        Reply::err(Error::Denied)
    }
}

#[test]
fn terminal_tick_reports_a_refused_diagnostic_lookup() {
    let rig = Rig::new("diagnostic-lookup");
    rig.file("note", b"still here\n");
    let host = rig.utilities();
    let vim = Editor::new();
    let editor = vim.clone();
    let table: Table = Box::new(move |_| Some(("vim".into(), editor.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("note"), None).unwrap();
    frame(&mut tui);
    assert_eq!(vim.take_diagnostic_lookup(), Some(Ok(())));
    host.load("diagnostics", Rc::new(Refusal), vec![Rc::new(Refusal)]).unwrap();
    super::terminal_step(
        &mut tui,
        None,
        &mut super::Ahead::new(),
        &mut None,
        &vim,
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let shown = frame(&mut tui);
    assert_eq!(shown.status, "lookup diagnostics: Denied");
    assert_eq!(shown.lines[0], "still here");
}
