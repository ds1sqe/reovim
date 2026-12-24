//! Notebook Faults and checks share one current publication and navigation.

use std::{cell::RefCell, rc::Rc};

use reovim_client::{
    Host,
    dev::{Clip, Table},
    jobs::Work,
};
use reovim_client_api::{analysis, diagnostics, notebook};
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Error, ModuleId, Rights};
use reovim_plugin_diagnostics::{Diagnostics, Producer, SnapshotSource};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, typed};
use reovim_sdk::{cell, decode, encode, look, ops, walk::ROOT};

const RUNTIME: &[SnapshotSource] =
    &[SnapshotSource { name: "fipe.run", root: "/self/notebook" }];

struct Ready(Option<Vec<u8>>);

impl Work for Ready {
    fn poll(&mut self) -> Option<Result<Vec<u8>, Error>> {
        self.0.take().map(Ok)
    }
}

struct Case {
    rig: Rig,
    host: Rc<Host>,
    service: Rc<Diagnostics>,
    module: ModuleId,
    checker: Rc<RefCell<Vec<diagnostics::Diagnostic>>>,
    vim: Rc<Editor>,
    tui: Tui,
}

fn check_record(message: &str) -> diagnostics::Diagnostic {
    diagnostics::Diagnostic {
        source: "test".into(),
        from: 0,
        to: 1,
        code: vec![],
        severity: 1,
        message: message.into(),
        related: vec![],
    }
}

impl Case {
    fn new(name: &str, snapshots: &'static [SnapshotSource]) -> Self {
        let rig = Rig::new(name);
        rig.file("demo.fipe", b"40\n# %%\ncat /module/fs/root/target\n");
        let host = rig.utilities();
        let boot = reovim_plugin_notebook::boot();
        host.load("notebook", boot.module, boot.drivers).unwrap();
        let checker = Rc::new(RefCell::new(vec![check_record("check error")]));
        let records = checker.clone();
        host.bind_jobs(Box::new(move |_, bytes| {
            let _: analysis::Input = decode(&bytes)?;
            let output = analysis::Output {
                records: records.borrow().clone(),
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
            snapshots,
        }]);
        let boot = service.booted();
        let module =
            host.load("diagnostics", boot.module, boot.drivers).unwrap();
        let vim = Editor::new();
        let editor = vim.clone();
        let table: Table =
            Box::new(move |_| Some(("vim".into(), editor.booted())));
        let mut tui =
            opened(&host, table, Clip::none(), "", Some("demo.fipe"), None)
                .unwrap();
        frame(&mut tui);
        let case = Self { rig, host, service, module, checker, vim, tui };
        for now in [0, 150_000_000, 151_000_000] {
            case.tick(now);
        }
        case
    }

    fn tick(&self, now: u64) {
        self.service.tick(&self.host.calls(self.module), now).unwrap();
    }

    fn snapshot(&self) -> Result<diagnostics::Snapshot, Error> {
        let mut ctx: &dyn Calls = &self.host.own();
        let rd = cell::resolve(ctx, ROOT, "/self/diagnostics/0")?;
        let h = ctx.open(rd, Rights::READ)?;
        let result = diagnostics::Call(&mut ctx, h).snapshot();
        ops::close(ctx, h)?;
        result
    }

    fn run(&self) -> notebook::Run {
        let mut ctx: &dyn Calls = &self.host.own();
        let rd = cell::resolve(ctx, ROOT, "/self/notebook/0").unwrap();
        let h = ctx.open(rd, Rights::WRITE).unwrap();
        let reply = notebook::Call(&mut ctx, h).run(1).unwrap();
        let run = decode(&ops::bytes(ctx, reply).unwrap()).unwrap();
        ops::close(ctx, h).unwrap();
        run
    }

    fn reset(&self) {
        let mut ctx: &dyn Calls = &self.host.own();
        let rd = cell::resolve(ctx, ROOT, "/self/notebook/0").unwrap();
        let h = ctx.open(rd, Rights::WRITE).unwrap();
        notebook::Call(&mut ctx, h).restart().unwrap();
        ops::close(ctx, h).unwrap();
    }

    fn options(&self, text: &str) {
        let ctx = self.host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/fipe/interfaces").unwrap();
        ops::put(&ctx, rd, text.as_bytes().to_vec()).unwrap();
    }
}

/// The next diagnostic is where a selection ends, and it stays one.
#[test]
fn a_selection_goes_on_to_the_next_diagnostic() {
    let mut case = Case::new("runtime-select", RUNTIME);
    assert_eq!(case.run().result.tier, 2);
    case.tick(152_000_000);
    for (keys, at, mode) in [
        ("v]d", (2, 0), "visual\n"),
        ("<Esc>V[d", (0, 0), "visual line\n"),
        ("<Esc><C-v>]d", (2, 0), "visual block\n"),
    ] {
        typed(&mut case.tui, keys);
        assert_eq!(case.vim.position(), at, "{keys}");
        let ctx = case.host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/vim/mode").unwrap();
        assert_eq!(ops::bytes(&ctx, rd).unwrap(), mode.as_bytes(), "{keys}");
    }
}

#[test]
fn runtime_faults_merge_survive_recheck_navigate_and_clear() {
    let mut case = Case::new("runtime-merge", RUNTIME);
    assert_eq!(case.run().result.tier, 2);
    assert_eq!(case.snapshot(), Err(Error::Busy));
    case.tick(152_000_000);
    let snapshot = case.snapshot().unwrap();
    assert_eq!(snapshot.records[0].source, "test");
    assert_eq!(snapshot.records[1].source, "fipe.run");
    typed(&mut case.tui, "]d");
    assert_eq!(case.vim.position(), (2, 0));
    let shown = frame(&mut case.tui);
    assert!(shown.status.contains("target is missing"), "{shown:?}");
    assert!(shown.runs[2].iter().any(|r| r.style & look::UNDERLINE != 0));
    typed(&mut case.tui, "]d");
    assert_eq!(case.vim.position(), (0, 0));
    typed(&mut case.tui, "[d");
    assert_eq!(case.vim.position(), (2, 0));
    case.checker.replace(vec![check_record("replacement check")]);
    case.options("changed");
    for now in [160_000_000, 310_000_000, 311_000_000] {
        case.tick(now);
    }
    let fresh = case.snapshot().unwrap();
    assert_eq!(fresh.records[0].message, "replacement check");
    assert_eq!(fresh.records[1], snapshot.records[1]);
    case.reset();
    assert_eq!(case.snapshot(), Err(Error::Busy));
    case.tick(312_000_000);
    assert_eq!(
        case.snapshot().unwrap().records,
        [check_record("replacement check")]
    );
    assert_eq!(case.run().result.tier, 2);
    case.tick(313_000_000);
    case.rig.file("target", b"loaded\n");
    assert_eq!(case.run().result.tier, 0);
    case.tick(314_000_000);
    assert_eq!(
        case.snapshot().unwrap().records,
        [check_record("replacement check")]
    );
}

#[test]
fn the_combined_protocol_bound_fails_without_a_partial_clean_result() {
    let case = Case::new("runtime-bound", RUNTIME);
    assert_eq!(case.run().result.tier, 2);
    case.tick(152_000_000);
    case.checker.replace(vec![check_record("full check"); 64]);
    case.options("changed");
    for now in [160_000_000, 310_000_000, 311_000_000] {
        case.tick(now);
    }
    assert_eq!(case.snapshot(), Err(Error::Invalid));
    case.reset();
    case.tick(312_000_000);
    let current = case.snapshot().unwrap();
    assert_eq!(current.records, vec![check_record("full check"); 64]);
}

#[test]
fn a_wrong_source_label_is_an_error_and_reset_recovers_the_contribution() {
    let case = Case::new(
        "runtime-source",
        &[SnapshotSource { name: "wrong", root: "/self/notebook" }],
    );
    assert_eq!(case.run().result.tier, 2);
    case.tick(152_000_000);
    assert_eq!(case.snapshot(), Err(Error::Invalid));
    case.reset();
    case.tick(153_000_000);
    assert_eq!(case.snapshot().unwrap().records, [check_record("check error")]);
}
