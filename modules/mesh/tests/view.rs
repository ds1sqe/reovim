//! Leased views over actual unsaved Client drafts through declared calls.
use reovim_client::{Host, dev, jobs::Work};
use reovim_client_api::buffers;
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_mesh_api::{mesh, mesh_open};
use reovim_plugin_vim_host::Editor;
use reovim_rig::Rig;
use reovim_sdk::{cell, decode, encode, ops, walk::ROOT};
use reovim_text_api::{history, text};
use std::{cell::RefCell, rc::Rc};

type Ready = Rc<RefCell<Option<Result<Vec<u8>, Error>>>>;
struct Task {
    input: Vec<u8>,
    ready: Ready,
}
struct Pending(Ready);
impl Work for Pending {
    fn poll(&mut self) -> Option<Result<Vec<u8>, Error>> {
        self.0.borrow_mut().take()
    }
}

struct Scene {
    rig: Rig,
    host: Rc<Host>,
    tasks: Rc<RefCell<Vec<Task>>>,
    source: Rd,
    root: Rd,
    h: Handle,
    parsed: Rd,
    editor: Rc<Editor>,
    tui: RefCell<Tui>,
}

impl Scene {
    fn new(name: &str) -> Self {
        Self::with_backend(name, true)
    }

    fn with_backend(name: &str, bound: bool) -> Self {
        let rig = Rig::new(name);
        rig.file("model.mesh", b"v 0 0 0\n");
        let host = rig.scripted();
        let editor = Editor::with_init(String::new());
        let vim = editor.clone();
        let dev = dev::boot(
            &host,
            Box::new(move |_| Some(("vim".into(), vim.booted()))),
            reovim_client::Clip::none(),
            "",
            Some("model.mesh"),
            None,
            "",
        )
        .unwrap();
        let tasks = Rc::new(RefCell::new(Vec::new()));
        backend(&host, &tasks, bound);
        let module = reovim_module_mesh::boot("");
        host.load("mesh", module.module, module.drivers).unwrap();
        let ctx = host.own();
        let path =
            cell::resolve(&ctx, ROOT, "/module/fs/root/model.mesh").unwrap();
        let list = cell::resolve(&ctx, ROOT, "/self/dev/buffers").unwrap();
        let h = ctx.open(list, Rights::WRITE).unwrap();
        let source =
            buffers::Call(&mut { &ctx as &dyn Calls }, h).open(path).unwrap();
        ops::close(&ctx, h).unwrap();
        let entry = cell::resolve(&ctx, ROOT, "/self/mesh/open").unwrap();
        let h = ctx.open(entry, Rights::WRITE).unwrap();
        let root = mesh_open::Call(&mut { &ctx as &dyn Calls }, h)
            .open(source)
            .unwrap();
        ops::close(&ctx, h).unwrap();
        let h = ctx.open(root, Rights::READ).unwrap();
        let parsed = ops::lookup(&ctx, root, "parsed").unwrap();
        Self {
            rig,
            host: host.clone(),
            tasks,
            source,
            root,
            h,
            parsed,
            editor,
            tui: RefCell::new(Tui::open(host.clone(), dev).unwrap()),
        }
    }

    fn pump(&self) -> Result<(), Error> {
        let ctx = self.host.own();
        let entry = cell::resolve(&ctx, ROOT, "/self/mesh/open")?;
        ops::call(
            &ctx,
            entry,
            mesh_open::hash(),
            &mesh_open::decl().methods[1],
            encode(&self.root),
        )?;
        Ok(())
    }

    fn value(&self) -> mesh::Snapshot {
        let ctx = self.host.own();
        let h = ctx.open(self.parsed, Rights::READ).unwrap();
        let result = decode(&ops::read(&ctx, h, 0, 65536).unwrap()).unwrap();
        ops::close(&ctx, h).unwrap();
        result
    }

    fn admitted(&self, index: usize) -> mesh_open::Capture {
        assert!((0..100).any(|_| {
            self.pump().unwrap();
            self.tasks.borrow().len() > index
        }));
        decode(&self.tasks.borrow()[index].input).unwrap()
    }

    fn finish(&self, index: usize) -> mesh::Snapshot {
        let tasks = self.tasks.borrow();
        let task = &tasks[index];
        let output = reovim_module_mesh::produce(task.input.clone());
        task.ready.replace(Some(output));
        drop(tasks);
        self.pump().unwrap();
        self.value()
    }

    fn edit(&self, at: u64, len: u64, value: &str) {
        let ctx = self.host.own();
        ops::call(
            &ctx,
            self.source,
            text::hash(),
            &text::decl().methods[0],
            encode(&text::Edit { at, len, text: value.into() }),
        )
        .unwrap();
    }

    fn history(&self, method: usize) {
        let ctx = self.host.own();
        ops::call(
            &ctx,
            self.source,
            history::hash(),
            &history::decl().methods[method],
            encode(&()),
        )
        .unwrap();
    }
}

fn backend(host: &Host, tasks: &Rc<RefCell<Vec<Task>>>, bound: bool) {
    if !bound {
        return;
    }
    let output = tasks.clone();
    host.bind_jobs(Box::new(move |name, input| {
        assert_eq!(name, "mesh.parse");
        let ready = Ready::default();
        output.borrow_mut().push(Task { input, ready: ready.clone() });
        Ok(Box::new(Pending(ready)))
    }))
    .unwrap();
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = ops::close(&self.host.own(), self.h);
    }
}

#[test]
fn unsaved_edits_undo_redo_and_invalid_input_share_one_source() {
    let scene = Scene::new("mesh-draft");
    let original = scene.admitted(0);
    assert_eq!(original.source, scene.source);
    assert_eq!(original.bytes, b"v 0 0 0\n");
    let first = scene.finish(0);
    assert!(first.valid);
    scene.edit(2, 1, "2");
    let changed = scene.admitted(1);
    assert!(changed.generation > original.generation);
    let second = scene.finish(1);
    assert_eq!(second.vertices, vec![mesh::Vertex { x: 2.0, y: 0.0, z: 0.0 }]);
    assert_eq!(scene.rig.disk("model.mesh"), b"v 0 0 0\n");
    scene.history(2);
    scene.admitted(2);
    assert_eq!(scene.finish(2).vertices, first.vertices);
    scene.history(3);
    scene.admitted(3);
    let redone = scene.finish(3);
    assert_eq!(redone.vertices, second.vertices);
    scene.edit(2, 1, "NaN");
    scene.admitted(4);
    let invalid = scene.finish(4);
    assert!(!invalid.valid && !invalid.pending);
    assert_eq!(invalid.line, 1);
    assert_ne!(invalid.error, "");
    assert_eq!(invalid.accepted, redone.accepted);
    assert_eq!(invalid.vertices, second.vertices);
}

#[test]
fn stale_completion_loses_and_only_latest_pending_input_is_admitted() {
    let scene = Scene::new("mesh-stale");
    let first = scene.admitted(0);
    scene.edit(2, 1, "1");
    scene.pump().unwrap();
    scene.edit(2, 1, "3");
    scene.pump().unwrap();
    let pending = scene.finish(0);
    assert!(pending.pending && !pending.valid);
    assert_eq!(pending.accepted, 0);
    let latest = scene.admitted(1);
    assert_eq!(latest.bytes, b"v 3 0 0\n");
    assert!(latest.generation > first.generation);
    let done = scene.finish(1);
    assert_eq!(done.accepted, latest.generation);
    assert_eq!(done.vertices, vec![mesh::Vertex { x: 3.0, y: 0.0, z: 0.0 }]);
}

#[test]
fn complete_records_and_last_root_close_do_not_retain_the_source() {
    let scene = Scene::new("mesh-close");
    scene.admitted(0);
    let value = scene.finish(0);
    let host = scene.host.clone();
    let ctx = host.own();
    let second = ctx.open(scene.root, Rights::READ).unwrap();
    let child = ctx.open(scene.parsed, Rights::READ).unwrap();
    assert_eq!(ops::read(&ctx, child, 0, 1), Err(Error::Invalid));
    assert_eq!(ops::read(&ctx, child, 1, 65536).unwrap(), b"");
    assert_eq!(
        decode::<mesh::Snapshot>(&ops::read(&ctx, child, 0, 65536).unwrap())
            .unwrap(),
        value
    );
    let root = scene.root;
    let parsed = scene.parsed;
    let source = scene.source;
    drop(scene);
    assert!(ops::info(&ctx, parsed).is_ok());
    ops::close(&ctx, second).unwrap();
    assert!(ops::info(&ctx, root).is_err());
    assert_eq!(ops::read(&ctx, child, 0, 65536), Err(Error::Gone));
    assert!(ops::info(&ctx, source).is_ok());
    ops::close(&ctx, child).unwrap();
}

#[test]
fn source_retirement_closes_the_derived_tree_while_a_job_is_pending() {
    let scene = Scene::new("mesh-source-gone");
    scene.admitted(0);
    let ctx = scene.host.own();
    let list = cell::resolve(&ctx, ROOT, "/self/dev/buffers").unwrap();
    ops::call(
        &ctx,
        list,
        buffers::hash(),
        &buffers::decl().methods[2],
        encode(&scene.source),
    )
    .unwrap();
    assert_eq!(scene.pump(), Err(Error::Gone));
    assert!(ops::info(&ctx, scene.parsed).is_err());
    let task = &scene.tasks.borrow()[0];
    task.ready.replace(Some(reovim_module_mesh::produce(task.input.clone())));
    assert_eq!(scene.pump(), Err(Error::Gone));
}

#[test]
fn overflow_restarts_even_the_same_generation_and_rejects_old_work() {
    use reovim_client::SELF;
    use reovim_kernel_interface::{DriverId, Flags, Kind, Op};
    let scene = Scene::new("mesh-overflow");
    let original = scene.admitted(0);
    let ctx = scene.host.own();
    let noise = ctx.register(DriverId(0), SELF, Some("noise")).unwrap();
    ctx.report(noise, Flags::READ, &[]).unwrap();
    let h = ctx.open(noise, Rights::READ).unwrap();
    ops::ready(ctx.submit(Op::Watch { h, on: true })).unwrap();
    for _ in 0..1100 {
        ctx.changed(noise, Kind::Modify).unwrap();
    }
    let stale = scene.finish(0);
    assert_eq!(stale.observed, original.generation);
    assert!(stale.pending && !stale.valid);
    assert_eq!(stale.accepted, 0);
    let restarted = scene.admitted(1);
    assert_eq!(restarted.generation, original.generation);
    assert_eq!(
        scene.finish(1).vertices,
        vec![mesh::Vertex { x: 0.0, y: 0.0, z: 0.0 }]
    );
    ops::close(&ctx, h).unwrap();
}

#[test]
fn held_parse_never_prevents_real_tui_inputs_from_changing_the_draft() {
    let scene = Scene::new("mesh-held-input");
    let before = scene.admitted(0);
    reovim_rig::typed(&mut scene.tui.borrow_mut(), "i");
    for _ in 0..64 {
        reovim_rig::typed(&mut scene.tui.borrow_mut(), " ");
        scene.pump().unwrap();
    }
    assert!(scene.editor.text().starts_with(&" ".repeat(64)));
    assert!(scene.value().pending);
    assert_eq!(scene.tasks.borrow().len(), 1, "one active job bound");
    assert!(scene.tasks.borrow()[0].ready.borrow().is_none());
    reovim_rig::typed(&mut scene.tui.borrow_mut(), "<Esc>");
    scene.finish(0);
    let latest = scene.admitted(1);
    assert!(latest.generation > before.generation);
    assert_eq!(latest.bytes, scene.editor.text().as_bytes());
    assert!(scene.finish(1).valid);
}

#[test]
fn malformed_worker_reply_cannot_publish_geometry_or_discard_last_valid() {
    let scene = Scene::new("mesh-worker-reply");
    scene.admitted(0);
    let first = scene.finish(0);
    scene.edit(2, 1, "5");
    scene.admitted(1);
    let task = &scene.tasks.borrow()[1];
    task.ready.replace(Some(Ok(vec![255])));
    assert_eq!(scene.pump(), Err(Error::Invalid));
    let failed = scene.value();
    assert!(!failed.pending && !failed.valid);
    assert_eq!(failed.error, "Invalid");
    assert_eq!(failed.accepted, first.accepted);
    assert_eq!(failed.vertices, first.vertices);
}

#[test]
fn missing_backend_is_visible_and_never_parses_inline() {
    let scene = Scene::with_backend("mesh-unbound", false);
    assert!((0..100).any(|_| scene.pump() == Err(Error::Unsupported)));
    let value = scene.value();
    assert!(!value.pending && !value.valid);
    assert_eq!(value.error, "Unsupported");
    assert_eq!(value.accepted, 0);
    assert_eq!(scene.tasks.borrow().len(), 0, "no admitted jobs");
}

#[test]
fn capture_restarts_instead_of_mixing_two_draft_generations() {
    let scene = Scene::new("mesh-capture-fence");
    let comment = format!("#{}\n", "x".repeat(70_000));
    scene.edit(8, 0, &comment);
    scene.pump().unwrap();
    assert_eq!(scene.tasks.borrow().len(), 0, "capture is not complete");
    scene.edit(2, 1, "4");
    let input = scene.admitted(0);
    assert_eq!(input.bytes, format!("v 4 0 0\n{comment}").as_bytes());
    assert_eq!(
        scene.finish(0).vertices,
        vec![mesh::Vertex { x: 4.0, y: 0.0, z: 0.0 }]
    );
}

#[test]
fn over_bound_source_fails_before_work_admission() {
    let scene = Scene::new("mesh-source-bound");
    scene.edit(8, 0, &" ".repeat(1 << 20));
    assert!((0..100).any(|_| {
        scene.pump().unwrap();
        !scene.value().pending
    }));
    let value = scene.value();
    assert!(!value.valid);
    assert_eq!(value.error, "NoSpace: input exceeds 1 MiB");
    assert_eq!(value.accepted, 0);
    assert_eq!(scene.tasks.borrow().len(), 0, "no over-bound work");
}

struct BrokenDraft(std::cell::Cell<i64>);

impl reovim_kernel_interface::Module for BrokenDraft {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        use reovim_kernel_interface::{DriverId, Flags};
        let source = ctx.register(DriverId(0), home, Some("draft"))?;
        ctx.report(source, Flags::READ, &[reovim_client_api::draft::decl()])
    }
}

impl reovim_kernel_interface::Driver for BrokenDraft {
    fn open(
        &self,
        _: &dyn Calls,
        rd: Rd,
        _: Rights,
    ) -> reovim_kernel_interface::Reply<u64> {
        reovim_kernel_interface::Reply::ok(rd.0)
    }

    fn watch(
        &self,
        _: &dyn Calls,
        _: Rd,
        on: bool,
    ) -> reovim_kernel_interface::Reply<()> {
        self.0.set(self.0.get() + if on { 1 } else { -1 });
        reovim_kernel_interface::Reply::ok(())
    }

    fn close(
        &self,
        _: &dyn Calls,
        _: u64,
    ) -> reovim_kernel_interface::Reply<()> {
        reovim_kernel_interface::Reply::ok(())
    }

    fn call(
        &self,
        _: &dyn Calls,
        _: u64,
        _: reovim_kernel_interface::Hash,
        _: u16,
        _: &[u8],
    ) -> reovim_kernel_interface::Reply<Vec<u8>> {
        reovim_kernel_interface::Reply::err(Error::Invalid)
    }
}

#[test]
fn failed_first_lease_retires_the_view_and_releases_its_source_watch() {
    let scene = Scene::new("mesh-first-reader-fault");
    let broken = Rc::new(BrokenDraft(std::cell::Cell::new(0)));
    scene.host.load("broken", broken.clone(), vec![broken.clone()]).unwrap();
    let ctx = scene.host.own();
    let source = cell::resolve(&ctx, ROOT, "/self/broken/draft").unwrap();
    let entry = cell::resolve(&ctx, ROOT, "/self/mesh/open").unwrap();
    let h = ctx.open(entry, Rights::WRITE).unwrap();
    let root =
        mesh_open::Call(&mut { &ctx as &dyn Calls }, h).open(source).unwrap();
    let parsed = ops::lookup(&ctx, root, "parsed").unwrap();
    assert_eq!(ctx.open(root, Rights::READ), Err(Error::Invalid));
    assert_eq!(broken.0.get(), 0, "source watch has no root lease");
    assert!(ops::info(&ctx, root).is_err());
    assert!(ops::info(&ctx, parsed).is_err());
    ops::close(&ctx, h).unwrap();
}
