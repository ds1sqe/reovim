//! Diagnostics are read through their public API by the display and commands.

use reovim_client::dev::{Clip, Table};
use reovim_client::jobs::Work;
use reovim_client_api::{analysis, diagnostics};
use reovim_kernel_interface::{Calls, Driver, Error, Module, Rd, Reply};
use reovim_plugin_diagnostics::{Diagnostics, Producer};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, typed};
use reovim_sdk::{decode, encode, look};
use std::rc::Rc;

struct Ready(Option<Vec<u8>>);

impl Work for Ready {
    fn poll(&mut self) -> Option<Result<Vec<u8>, Error>> {
        self.0.take().map(Ok)
    }
}

#[test]
fn diagnostic_commands_wrap_without_borrowing_the_editor_twice() {
    let rig = Rig::new("diagnostics-vim-commands");
    rig.file("demo.fipe", b"alpha = 1\nbeta = 2\n");
    let host = rig.utilities();
    host.bind_jobs(Box::new(|_, bytes| {
        let input: analysis::Input = decode(&bytes)?;
        let records = [0, 10].map(|from| diagnostics::Diagnostic {
            source: "test".into(),
            from,
            to: from + 4,
            code: vec![],
            severity: 1,
            message: "type error on this line".into(),
            related: vec![],
        });
        assert_eq!(input.text, "alpha = 1\nbeta = 2\n");
        let output = analysis::Output {
            records: records.into(),
            needed: vec![],
            used: vec![],
            accepted: true,
            error: String::new(),
        };
        Ok(Box::new(Ready(Some(encode(&output)))))
    }))
    .unwrap();
    let service = Diagnostics::new(vec![Producer {
        name: "test",
        suffix: ".fipe",
        options: "/self/fipe/interfaces",
        snapshots: &[],
    }]);
    let boot = service.booted();
    let module = host.load("diagnostics", boot.module, boot.drivers).unwrap();
    let vim = Editor::new();
    let editor = vim.clone();
    let table: Table = Box::new(move |_| Some(("vim".into(), editor.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("demo.fipe"), None)
            .unwrap();
    frame(&mut tui);
    service.tick(&host.calls(module), 0).unwrap();
    service.tick(&host.calls(module), 150_000_000).unwrap();
    service.tick(&host.calls(module), 151_000_000).unwrap();
    typed(&mut tui, "0");
    let shown = frame(&mut tui);
    assert!(shown.status.contains("type error on this line"), "{shown:?}");
    assert!(shown.runs[0].iter().any(|run| run.style & look::UNDERLINE != 0));
    typed(&mut tui, "]d");
    assert_eq!(vim.position(), (1, 0));
    typed(&mut tui, "]d");
    assert_eq!(vim.position(), (0, 0));
    typed(&mut tui, "[d");
    assert_eq!(vim.position(), (1, 0));
}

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
fn a_refused_diagnostic_lookup_reports_without_losing_the_view() {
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
    tui.tick().unwrap();
    let lookup = vim.take_diagnostic_lookup().unwrap();
    assert_eq!(lookup, Err(Error::Denied));
    tui.service("lookup diagnostics", lookup);
    let shown = frame(&mut tui);
    assert_eq!(shown.status, "lookup diagnostics: Denied");
    assert_eq!(shown.lines[0], "still here");
}
