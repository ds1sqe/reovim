//! Version fencing, failed checks and granted input collection through Calls.

use std::{cell::RefCell, rc::Rc};

use reovim_client::{Host, dev, jobs::Work};
use reovim_client_api::{analysis, buffers, diagnostics, looks};
use reovim_kernel_interface::{Error, Rd};
use reovim_plugin_diagnostics::{Diagnostics, Producer};
use reovim_rig::Rig;
use reovim_sdk::{cell, decode, encode, ops, walk::ROOT};

type Completion = Rc<RefCell<Option<Result<Vec<u8>, Error>>>>;

struct Pending(Completion);

impl Work for Pending {
    fn poll(&mut self) -> Option<Result<Vec<u8>, Error>> {
        self.0.borrow_mut().take()
    }
}

struct Test {
    rig: Rig,
    host: Rc<Host>,
    service: Rc<Diagnostics>,
    draft: Rd,
    module: reovim_kernel_interface::ModuleId,
    completions: Rc<RefCell<Vec<(analysis::Input, Completion)>>>,
}

impl Test {
    fn new(name: &str) -> Self {
        let rig = Rig::new(name);
        rig.file("demo.fipe", b"value = 1\n");
        rig.file("options", b"");
        let host = rig.host();
        dev::boot(
            &host,
            Box::new(|_| None),
            reovim_client::Clip::none(),
            "",
            None,
            None,
            "",
        )
        .unwrap();
        let completions = Rc::new(RefCell::new(Vec::new()));
        let received = completions.clone();
        host.bind_jobs(Box::new(move |producer, bytes| {
            assert_eq!(producer, "test");
            let completion = Completion::default();
            received
                .borrow_mut()
                .push((decode(&bytes).unwrap(), completion.clone()));
            Ok(Box::new(Pending(completion)))
        }))
        .unwrap();
        let service = Diagnostics::new(vec![Producer {
            name: "test",
            suffix: ".fipe",
            options: "/module/fs/root/options",
            snapshots: &[],
        }]);
        let boot = service.booted();
        let module =
            host.load("diagnostics", boot.module, boot.drivers).unwrap();
        let ctx = host.own();
        let file =
            cell::resolve(&ctx, ROOT, "/module/fs/root/demo.fipe").unwrap();
        let list = cell::resolve(&ctx, ROOT, "/self/dev/buffers").unwrap();
        let draft = decode(
            &ops::call(
                &ctx,
                list,
                buffers::hash(),
                &buffers::decl().methods[0],
                encode(&file),
            )
            .unwrap(),
        )
        .unwrap();
        Self { rig, host, service, draft, module, completions }
    }

    fn tick(&self, now: u64) {
        self.service.tick(&self.host.calls(self.module), now).unwrap();
    }

    fn node(&self) -> Rd {
        cell::resolve(&self.host.own(), ROOT, "/self/diagnostics/0").unwrap()
    }

    fn snapshot(&self) -> Result<diagnostics::Snapshot, Error> {
        let ctx = self.host.own();
        let node = self.node();
        decode(&ops::call(
            &ctx,
            node,
            diagnostics::hash(),
            &diagnostics::decl().methods[0],
            encode(&()),
        )?)
    }

    fn edit(&self, text: &str) {
        let ctx = self.host.own();
        ops::put(&ctx, self.draft, text.as_bytes().to_vec()).unwrap();
    }

    fn complete(&self, index: usize, output: &analysis::Output) {
        self.completions.borrow()[index].1.replace(Some(Ok(encode(output))));
    }

    fn text(&self) -> String {
        String::from_utf8(ops::bytes(&self.host.own(), self.node()).unwrap())
            .unwrap()
    }

    fn looks(&self) -> Vec<looks::Look> {
        let ctx = self.host.own();
        let node = ops::lookup(&ctx, self.node(), "looks").unwrap();
        decode::<looks::Runs>(
            &ops::call(
                &ctx,
                node,
                looks::hash(),
                &looks::decl().methods[0],
                encode(&looks::Range {
                    window: reovim_client_api::NONE,
                    from: 0,
                    to: 100,
                }),
            )
            .unwrap(),
        )
        .unwrap()
        .items
    }
}

fn output(message: Option<&str>) -> analysis::Output {
    analysis::Output {
        records: message
            .into_iter()
            .map(|message| diagnostics::Diagnostic {
                source: "test".into(),
                from: 0,
                to: 5,
                code: vec![],
                severity: 1,
                message: message.into(),
                related: vec![],
            })
            .collect(),
        needed: vec![],
        used: vec![],
        accepted: true,
        error: String::new(),
    }
}

#[test]
fn debounce_checks_once_then_edits_reject_an_older_completion() {
    let test = Test::new("diagnostics-debounce");
    test.tick(0);
    assert_eq!(test.snapshot(), Err(Error::Busy));
    test.tick(149_000_000);
    assert!(test.completions.borrow().is_empty());
    test.tick(150_000_000);
    assert_eq!(test.completions.borrow()[0].0.text, "value = 1\n");
    test.edit("value = 2\n");
    test.tick(160_000_000);
    test.edit("value = 3\n");
    test.tick(170_000_000);
    test.complete(0, &output(Some("old result")));
    test.tick(319_000_000);
    assert_eq!(test.snapshot(), Err(Error::Busy));
    assert_eq!(test.looks(), []);
    test.tick(320_000_000);
    assert_eq!(test.completions.borrow()[1].0.text, "value = 3\n");
    test.complete(1, &output(Some("current result")));
    test.tick(321_000_000);
    let snapshot = test.snapshot().unwrap();
    assert_eq!(snapshot.records[0].message, "current result");
    assert!(test.text().contains("demo.fipe:1:1: error: current result"));
    assert_eq!(test.looks()[0].from, 0);
    test.edit("value = 4\n");
    assert_eq!(test.snapshot(), Err(Error::Busy));
    assert_eq!(test.looks(), []);
    test.tick(330_000_000);
    test.tick(480_000_000);
    test.complete(2, &output(None));
    assert_eq!(test.snapshot(), Err(Error::Busy));
    test.tick(481_000_000);
    assert_eq!(test.snapshot().unwrap().records, []);
    assert!(!test.text().contains("current result"));
}

#[test]
fn failed_current_check_keeps_previous_snapshot_and_never_draws_it() {
    let test = Test::new("diagnostics-failure");
    test.tick(0);
    test.tick(150_000_000);
    test.complete(0, &output(Some("old error")));
    test.tick(151_000_000);
    let old = test.snapshot().unwrap();
    test.edit("value = 2\n");
    test.tick(160_000_000);
    test.tick(310_000_000);
    let mut failure = output(None);
    failure.error = "input unavailable".into();
    test.complete(1, &failure);
    test.tick(311_000_000);
    assert_eq!(test.snapshot(), Err(Error::Invalid));
    assert_eq!(test.looks(), []);
    let shown = test.text();
    assert!(shown.contains("input unavailable"), "{shown}");
    assert!(
        shown.contains(&format!(
            "previous snapshot:\nversion: {}\n",
            old.version
        )),
        "{shown}"
    );
    assert!(shown.contains("old error"), "{shown}");
}

#[test]
fn dependencies_are_owned_and_reused_by_resource_identity_and_version() {
    let test = Test::new("diagnostics-dependencies");
    test.rig.file("dependency.fipe", b"pub value = 2\n");
    test.tick(0);
    test.tick(150_000_000);
    let mut needed = output(None);
    needed.needed.push("/module/fs/root/dependency.fipe".into());
    test.complete(0, &needed);
    test.tick(151_000_000);
    let dependency = test.completions.borrow()[1].0.files[0].clone();
    assert_eq!(dependency.text, "pub value = 2\n");
    assert_eq!(dependency.path, "/module/fs/root/dependency.fipe");
    let mut checked = output(None);
    checked.used.push(dependency.path.clone());
    test.complete(1, &checked);
    test.tick(152_000_000);
    test.edit("value = 2\n");
    test.tick(160_000_000);
    test.tick(310_000_000);
    assert_eq!(test.completions.borrow()[2].0.files[0], dependency);
}

#[test]
fn missing_input_is_a_current_failure_and_closing_discards_pending_work() {
    let test = Test::new("diagnostics-missing");
    test.tick(0);
    test.tick(150_000_000);
    let mut needed = output(None);
    needed.needed.push("/module/fs/root/missing.fipe".into());
    test.complete(0, &needed);
    test.tick(151_000_000);
    assert_eq!(test.snapshot(), Err(Error::Gone));
    assert!(test.text().contains("cannot read /module/fs/root/missing.fipe"));
    test.edit("value = 2\n");
    test.tick(160_000_000);
    test.tick(310_000_000);
    let own = test.host.own();
    let list = cell::resolve(&own, ROOT, "/self/dev/buffers").unwrap();
    ops::call(
        &own,
        list,
        buffers::hash(),
        &buffers::decl().methods[2],
        encode(&test.draft),
    )
    .unwrap();
    test.tick(311_000_000);
    assert!(cell::resolve(&own, ROOT, "/self/diagnostics/0").is_err());
    test.complete(1, &output(Some("late completion")));
    test.tick(312_000_000);
    assert!(cell::resolve(&own, ROOT, "/self/diagnostics/0").is_err());
}

#[test]
fn dependency_round_limit_is_a_current_error() {
    let test = Test::new("diagnostics-rounds");
    for index in 0..8 {
        test.rig.file(&format!("input{index}.fipe"), b"pub value = 2\n");
    }
    test.tick(0);
    test.tick(150_000_000);
    for index in 0..8 {
        let mut needed = output(None);
        needed.needed.push(format!("/module/fs/root/input{index}.fipe"));
        test.complete(index, &needed);
        test.tick(151_000_000 + index as u64);
    }
    assert_eq!(test.snapshot(), Err(Error::Invalid));
    assert!(test.text().contains("cycle or depth exceeds 8 rounds"));
}

#[test]
fn open_dependency_text_uses_buffer_generations_and_invalidates_older_results()
{
    let test = Test::new("diagnostics-open-input");
    test.rig.file("interface.fipi", b"saved declarations\n");
    let own = test.host.own();
    let native =
        cell::resolve(&own, ROOT, "/module/fs/root/interface.fipi").unwrap();
    let list = cell::resolve(&own, ROOT, "/self/dev/buffers").unwrap();
    let visible: Rd = decode(
        &ops::call(
            &own,
            list,
            buffers::hash(),
            &buffers::decl().methods[0],
            encode(&native),
        )
        .unwrap(),
    )
    .unwrap();
    ops::put(&own, visible, b"unsaved declarations\n".to_vec()).unwrap();
    test.tick(0);
    test.tick(150_000_000);
    let mut requested = output(None);
    requested.needed.push("/module/fs/root/interface.fipi".into());
    test.complete(0, &requested);
    test.tick(151_000_000);
    let first = test.completions.borrow()[1].0.files[0].clone();
    assert_eq!(first.source, visible);
    assert_eq!(first.text, "unsaved declarations\n");
    let mut checked = output(None);
    checked.used.push(first.path.clone());
    test.complete(1, &checked);
    test.tick(152_000_000);
    let original = test.snapshot().unwrap();
    ops::put(&own, visible, b"new declarations\n".to_vec()).unwrap();
    assert_eq!(test.snapshot(), Err(Error::Busy));
    test.tick(160_000_000);
    test.tick(310_000_000);
    let current = test.completions.borrow()[2].0.files[0].clone();
    assert_eq!(current.text, "new declarations\n");
    assert!(current.version > first.version);
    assert_eq!(current.source, visible);
    test.complete(2, &checked);
    test.tick(311_000_000);
    assert_eq!(test.snapshot().unwrap().version, original.version);
}

#[test]
fn configuration_changes_hide_the_previous_check_until_its_replacement() {
    let test = Test::new("diagnostics-config-version");
    test.tick(0);
    test.tick(150_000_000);
    test.complete(0, &output(Some("previous configuration")));
    test.tick(151_000_000);
    let version = test.snapshot().unwrap().version;
    let ctx = test.host.own();
    let options = cell::resolve(&ctx, ROOT, "/module/fs/root/options").unwrap();
    ops::put(&ctx, options, b"changed".to_vec()).unwrap();
    assert_eq!(test.snapshot(), Err(Error::Busy));
    test.tick(160_000_000);
    assert_eq!(test.snapshot(), Err(Error::Busy));
    assert_eq!(test.looks(), []);
    test.tick(310_000_000);
    assert_eq!(test.completions.borrow()[1].0.options, "changed");
    assert_eq!(test.snapshot(), Err(Error::Busy));
    test.complete(1, &output(None));
    test.tick(311_000_000);
    let current = test.snapshot().unwrap();
    assert_eq!(current.version, version);
    assert_eq!(current.records, []);
}
