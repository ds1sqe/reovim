//! Each process has one thread that starts native Git commands.
//! Run refresh tests separately so each suite gets its own queue.

mod scene;

#[path = "refresh/frames.rs"]
mod frames;

use reovim_host::process::Service;
use reovim_kernel_interface::{Rd, process};
use reovim_rig::{Rig, frame, typed};
use reovim_sdk::{cell, ops, walk::ROOT};
use scene::{
    Scene, git, pin_repositories, plan_files, plans, progress::Comparison,
};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    rc::Rc,
    time::{Duration, Instant},
};

// Hold the last index reads until every visible file needs comparison
// space at once, regardless of native Git scheduling.
#[derive(Default)]
struct Reads {
    hold: Cell<bool>,
    first: RefCell<BTreeSet<Vec<u8>>>,
    waiting: RefCell<BTreeSet<Vec<u8>>>,
}

struct Together {
    native: Service,
    reads: Rc<Reads>,
}

impl process::Processes for Together {
    fn spawn(
        &self,
        request: process::Request,
    ) -> Result<Box<dyn process::Process>, process::Error> {
        let path = request.args.last().unwrap().clone();
        let verify = self.reads.hold.get()
            && request.args.iter().any(|arg| arg == b"ls-files")
            && !self.reads.first.borrow_mut().insert(path.clone());
        let child = self.native.spawn(request)?;
        if !verify {
            return Ok(child);
        }
        Ok(Box::new(IndexRead {
            child,
            reads: self.reads.clone(),
            path,
            eof: [false; 2],
        }))
    }
}

struct IndexRead {
    child: Box<dyn process::Process>,
    reads: Rc<Reads>,
    path: Vec<u8>,
    eof: [bool; 2],
}

impl process::Process for IndexRead {
    fn write(&mut self, bytes: &[u8]) -> Result<bool, process::Error> {
        self.child.write(bytes)
    }

    fn close_stdin(&mut self) -> Result<bool, process::Error> {
        self.child.close_stdin()
    }

    fn read(
        &mut self,
        stream: process::Stream,
        len: u32,
    ) -> Result<process::Read, process::Error> {
        let item = self.child.read(stream, len)?;
        if matches!(item, process::Read::Eof) {
            self.eof[usize::from(stream == process::Stream::Err)] = true;
        }
        Ok(item)
    }

    fn wait(&mut self) -> process::Status {
        let status = self.child.wait();
        if !self.reads.hold.get() || status != process::Status::Exited(0) {
            return status;
        }
        if self.eof == [true; 2] {
            self.reads.waiting.borrow_mut().insert(self.path.clone());
        }
        process::Status::Running
    }

    fn cancel(&mut self) {
        self.child.cancel();
    }
}

fn layout(rig: Rig, last: usize) -> (Scene, Rc<Reads>, Vec<Rd>) {
    let reads = Rc::new(Reads::default());
    let mut scene = Scene::with_process(rig, "p0", |native| {
        Rc::new(Together { native, reads: reads.clone() })
    });
    scene.tui.frame(120, 100).unwrap();
    scene.command("set noautoresize");
    scene.command("set nofocuscolumns");
    let owner = used(&scene);
    let mut installed = None;
    let mut drafts = Vec::new();
    for n in 0..=last {
        if n != 0 {
            scene.command(&format!("split p{n}"));
            typed(&mut scene.tui, "<C-w>=");
        }
        signed(&scene);
        // These files have identical snapshot and patch sizes. Every
        // additional sign should retain just one more installed result.
        let reserved = used(&scene) - owner;
        let one = *installed.get_or_insert(reserved);
        assert_eq!(reserved, one * (n as u64 + 1));
        drafts.push(scene.tui.over().unwrap());
    }
    (scene, reads, drafts)
}

fn used(scene: &Scene) -> u64 {
    let ctx = scene.host.own();
    let rd = cell::resolve(&ctx, ROOT, "/module/git/memory").unwrap();
    let memory: reovim_git_api::git_memory::Memory =
        reovim_sdk::decode(&ops::bytes(&ctx, rd).unwrap()).unwrap();
    assert_eq!(memory.limit, 64 << 20);
    memory.used
}

fn signed(scene: &Scene) {
    drive(scene, &[], || !scene.signs().is_empty());
    assert_eq!(scene.signs(), [(0, "~".into())]);
}

#[test]
fn an_empty_untracked_result_keeps_only_its_allowance_and_path() {
    // An empty file outside the index needs no input bytes, index entries,
    // hunks or patch. Only the result and its path survive the comparison.
    let mut scene = Scene::new("git-empty-result", b"", b"");
    git(&scene.rig, &["rm", "--cached", "file"]);
    let owner = 1 << 20;
    assert_eq!(used(&scene), owner);
    scene.tick();
    let work = Comparison::started(&scene, scene.tui.over().unwrap());
    drive(&scene, &[], || work.published());
    drop(work);
    assert_eq!(scene.signs(), []);
    assert_eq!(used(&scene), owner + (256 << 10) + "file".len() as u64);
    scene.host.unload("git").unwrap();
    assert_eq!(used(&scene), owner);
}

// Freeze the service clock so the one-second requery cannot cover up
// a failed comparison, even on a busy host.
fn drive(scene: &Scene, notices: &[String], done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let calls = scene.host.calls(scene.module);
    loop {
        scene.service.tick(&calls, scene.now).unwrap();
        assert_eq!(scene.notices(), notices);
        if done() {
            return;
        }
        assert!(Instant::now() < deadline, "Git did not publish");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn together(scene: &mut Scene, reads: &Reads, names: &[&str]) {
    scene.now += 2_000_000_000;
    reads.hold.set(true);
    drive(scene, &[], || {
        let waiting = reads.waiting.borrow();
        names.iter().all(|name| waiting.contains(name.as_bytes()))
    });
}

#[test]
fn returning_to_eight_windows_clears_every_staged_change() {
    let rig = plan_files("git-eight-shown", 9);
    let (mut scene, reads, drafts) = layout(rig, 7);
    let names = ["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7"];
    let installed = used(&scene);
    scene.command("tabnew p8");
    signed(&scene);
    git(&scene.rig, &[&["add"], names.as_slice()].concat());
    scene.command("tabprevious");
    together(&mut scene, &reads, &names);
    let jobs: Vec<_> = drafts
        .iter()
        .map(|&draft| Comparison::started(&scene, draft))
        .collect();
    let before = scene.tui.frame(120, 100).unwrap();
    assert!(before.lines.iter().any(|line| line.contains("~plan ")));
    assert_eq!(scene.tui.tick(), Ok(reovim_client_tui::Step::Same));
    reads.hold.set(false);
    drive(&scene, &[], || jobs.iter().all(Comparison::published));
    assert_eq!(scene.tui.tick(), Ok(reovim_client_tui::Step::Changed));
    let drawn = scene.tui.frame(120, 100).unwrap();
    for (n, draft) in drafts.into_iter().enumerate() {
        assert_eq!(scene.signs_for(draft), []);
        let text = format!("plan {n}");
        assert!(drawn.lines.iter().any(|row| row.trim() == text), "{text}");
    }
    assert!(used(&scene) < installed, "staged files released their patches");
}

fn large_file(changed: bool) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    for i in 0..5000 {
        let edit = if changed && i % 12 == 6 { " EDIT" } else { "" };
        writeln!(text, "line {i} {i:040}{edit}").unwrap();
    }
    text
}

#[test]
fn returning_large_file_shows_changes_beside_six_other_files() {
    let rig = plan_files("git-large-return", 8);
    rig.file("p6", large_file(false).as_bytes());
    git(&rig, &["add", "p6"]);
    let changed = large_file(true);
    rig.file("p6", changed.as_bytes());
    let (mut scene, reads, drafts) = layout(rig, 5);
    scene.command("split p6");
    scene.tick();
    scene.command("edit p7");
    signed(&scene);
    scene.command("edit p6");
    let names = ["p0", "p1", "p2", "p3", "p4", "p5", "p6"];
    together(&mut scene, &reads, &names);
    let before = scene.tui.frame(120, 100).unwrap();
    assert!(before.lines.iter().any(|row| row.trim().starts_with("line 6 ")));
    assert_eq!(scene.tui.tick(), Ok(reovim_client_tui::Step::Same));
    reads.hold.set(false);
    drive(&scene, &[], || !scene.signs().is_empty());
    assert_eq!(scene.tui.tick(), Ok(reovim_client_tui::Step::Changed));
    let drawn = scene.tui.frame(120, 100).unwrap();
    assert!(drawn.lines.iter().any(|row| row.contains("~line 6 ")));
    let draft = scene.tui.over().unwrap();
    let expected: Vec<_> =
        (6..5000).step_by(12).map(|line| (line, "~".into())).collect();
    assert_eq!(scene.signs_through(draft, changed.len() as u64), expected);
    typed(&mut scene.tui, "417]h");
    assert_eq!(scene.editor.position(), (4998, 0));
    for draft in drafts {
        assert_eq!(scene.signs_for(draft), [(0, "~".into())]);
    }
}

fn notifications(scene: &Scene) {
    let boot = reovim_plugin_notifications::boot();
    scene.host.load("notifications", boot.module, boot.drivers).unwrap();
}

fn history(scene: &mut Scene) -> String {
    let drawn = frame(&mut scene.tui);
    assert!(!drawn.lines.iter().any(|row| row.contains("NoSpace")));
    assert_eq!(scene.notices(), Vec::<String>::new());
    recorded(scene)
}

fn recorded(scene: &Scene) -> String {
    let ctx = scene.host.own();
    let path = "/self/notifications/history";
    let rd = cell::resolve(&ctx, ROOT, path).unwrap();
    String::from_utf8(ops::bytes(&ctx, rd).unwrap()).unwrap()
}

#[test]
fn discovery_records_the_waiting_file_once_without_using_the_row() {
    let mut scene = plans("git-discovery-history", 1);
    notifications(&scene);
    let host = scene.host.clone();
    let ctx = host.own();
    let held = pin_repositories(&ctx);
    scene.tick();
    scene.tick();
    assert_eq!(history(&mut scene), "git [warn] Git: NoSpace p0\n");
    ops::shut(&ctx, &held);
    signed(&scene);
}

fn refresh(scene: &mut Scene) {
    let notices = scene.notices();
    scene.now += 2_000_000_000;
    scene.tick();
    let work = Comparison::started(scene, scene.tui.over().unwrap());
    drive(scene, &notices, || work.closed() || work.published());
}

fn oversized_preview(name: &str) -> Scene {
    // The old line fits one comparison and one read, but exceeds the
    // preview limit. The next index exceeds the line table limit.
    let scene = Scene::new(name, &[b'x'; 5000], b"new\n");
    notifications(&scene);
    signed(&scene);
    scene.rig.file("file", &b"line\n".repeat(87_382));
    git(&scene.rig, &["add", "file"]);
    scene
}

#[test]
fn a_failed_preview_leaves_the_first_refresh_warning_visible() {
    let mut scene = oversized_preview("git-preview-first");
    scene.command("GitPreviewHunk");
    scene.tick();
    assert_eq!(scene.notices(), ["refresh Git file: NoSpace"]);
    for _ in 0..2 {
        refresh(&mut scene);
        assert_eq!(scene.signs(), [(0, "~".into())]);
        assert_eq!(
            recorded(&scene),
            concat!(
                "git [warn] refresh Git file: NoSpace\n",
                "git [warn] Git: NoSpace file\n",
            )
        );
    }
}

#[test]
fn every_preview_answers_between_identical_refresh_failures() {
    let mut scene = oversized_preview("git-refresh-first");
    refresh(&mut scene);
    let warning = "git [warn] Git: NoSpace file\n";
    assert_eq!(history(&mut scene), warning);
    let answer = "refresh Git file: NoSpace";
    for expected in [vec![answer], vec![answer, answer]] {
        scene.command("GitPreviewHunk");
        scene.tick();
        assert_eq!(scene.notices(), expected);
    }
    refresh(&mut scene);
    let reply = format!("git [warn] {answer}\n");
    assert_eq!(recorded(&scene), format!("{warning}{reply}{reply}"));
}

#[test]
fn a_failed_refresh_keeps_last_signs_and_records_each_refusal_once() {
    let mut scene = plans("git-refresh-history", 1);
    notifications(&scene);
    signed(&scene);
    let large = b"line\n".repeat(87_382);
    scene.rig.file("p0", &large);
    git(&scene.rig, &["add", "p0"]);
    let notice = "git [warn] Git: NoSpace p0\n";
    let installed = used(&scene);
    for _ in 0..2 {
        refresh(&mut scene);
        assert_eq!(history(&mut scene), notice);
        assert_eq!(scene.signs(), [(0, "~".into())]);
        assert_eq!(used(&scene), installed);
    }
    scene.rig.file("p0", b"plan 0\n");
    git(&scene.rig, &["add", "p0"]);
    refresh(&mut scene);
    assert_eq!(scene.signs(), []);
    scene.rig.file("p0", &large);
    git(&scene.rig, &["add", "p0"]);
    refresh(&mut scene);
    assert_eq!(history(&mut scene), notice.repeat(2));
}
